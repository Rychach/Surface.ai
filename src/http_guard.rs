//! Protection for the hand-rolled HTTP server in `main.rs`: bounded request
//! reading, the security headers every response carries, the caller's real
//! IP address behind Fly's proxy, and per-IP rate limits.
//!
//! Before this module a single request could take the server down (a huge
//! `Content-Length` was allocated up front) and a silent client could hold a
//! connection open forever.

use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::Mutex;
use std::time::{Duration, Instant};
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncReadExt};

/// Request line plus all headers.
pub const MAX_HEAD_BYTES: usize = 16 * 1024;
/// Bodies from apps and pages are small JSON documents.
pub const MAX_BODY_BYTES: usize = 256 * 1024;
/// Vapi sends whole conversations (model requests, end-of-call reports).
pub const MAX_VAPI_BODY_BYTES: usize = 2 * 1024 * 1024;
/// A client gets this long to send its whole request.
pub const READ_TIMEOUT: Duration = Duration::from_secs(15);
/// Requests handled at once; more wait at the door.
pub const MAX_CONNECTIONS: usize = 256;
/// Memory all request bodies being read may hold together. The per-request
/// limits alone would let 256 connections reserve 512 MB between them.
pub const BODY_BUDGET_BYTES: usize = 64 * 1024 * 1024;
/// The budget is counted in pages so it fits a semaphore's permit count.
const BUDGET_PAGE: usize = 4 * 1024;

/// Sent on every response.
///
/// - HSTS: browsers only ever use https for this host.
/// - nosniff: a JSON reply is never reinterpreted as a page.
/// - X-Frame-Options: no other site can put Surface in a frame (clickjacking).
/// - Permissions-Policy: only Surface's own pages may ask for location or
///   the microphone; the camera is never used.
pub const SECURITY_HEADERS: &str = "Strict-Transport-Security: max-age=31536000; includeSubDomains\r\n\
X-Content-Type-Options: nosniff\r\n\
X-Frame-Options: DENY\r\n\
Referrer-Policy: strict-origin-when-cross-origin\r\n\
Permissions-Policy: geolocation=(self), microphone=(self), camera=(), payment=(), usb=()\r\n\
Cross-Origin-Opener-Policy: same-origin\r\n";

/// The same headers for the one page a same-origin page may frame (`/marie/call`):
/// `X-Frame-Options: SAMEORIGIN` instead of `DENY`. Nothing else is loosened.
pub static FRAMEABLE_SECURITY_HEADERS: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| SECURITY_HEADERS.replace("X-Frame-Options: DENY", "X-Frame-Options: SAMEORIGIN"));

#[cfg(test)]
#[derive(Debug)]
pub struct Request {
    pub request_line: String,
    /// Raw header lines, `\r\n` separated.
    pub headers: String,
    pub body: Vec<u8>,
}

/// A request's first line and headers, read before its body so the caller
/// can refuse it (wrong secret, too many requests) without holding the body.
#[derive(Debug)]
pub struct Head {
    pub request_line: String,
    pub headers: String,
    /// The declared body length, already checked against the route's limit.
    pub body_length: usize,
}

/// Shared allowance for body memory across all requests in flight.
pub struct BodyBudget {
    pages: std::sync::Arc<tokio::sync::Semaphore>,
}

impl Default for BodyBudget {
    fn default() -> Self {
        Self::new(BODY_BUDGET_BYTES)
    }
}

impl BodyBudget {
    pub fn new(bytes: usize) -> Self {
        Self { pages: std::sync::Arc::new(tokio::sync::Semaphore::new(bytes.div_ceil(BUDGET_PAGE))) }
    }

    /// Reserves room for a body of `length` bytes, waiting for other
    /// requests to finish if the budget is spent. The room is given back
    /// when the returned guard is dropped.
    async fn reserve(&self, length: usize) -> Option<tokio::sync::OwnedSemaphorePermit> {
        let pages = length.div_ceil(BUDGET_PAGE).max(1) as u32;
        std::sync::Arc::clone(&self.pages).acquire_many_owned(pages).await.ok()
    }

    #[cfg(test)]
    fn free_bytes(&self) -> usize {
        self.pages.available_permits() * BUDGET_PAGE
    }
}

/// A request body together with its share of the body budget.
pub struct Body {
    pub bytes: Vec<u8>,
    _reserved: Option<tokio::sync::OwnedSemaphorePermit>,
}

/// Why a request was not read. Each maps to a status line, or to silence
/// when the client simply went away.
#[derive(Debug, PartialEq, Eq)]
pub enum Reject {
    HeadTooLarge,
    BodyTooLarge,
    BadLength,
    TimedOut,
    Closed,
    /// The server is holding as many request bodies as it allows.
    Busy,
}

impl Reject {
    /// The status and message to send back, if the client is still worth answering.
    pub fn response(&self) -> Option<(&'static str, &'static str)> {
        match self {
            Reject::HeadTooLarge => Some(("431 Request Header Fields Too Large", "request headers are too large")),
            Reject::BodyTooLarge => Some(("413 Payload Too Large", "request body is too large")),
            Reject::BadLength => Some(("400 Bad Request", "invalid Content-Length")),
            Reject::TimedOut => Some(("408 Request Timeout", "request took too long")),
            Reject::Busy => Some(("503 Service Unavailable", "the server is busy; try again in a moment")),
            Reject::Closed => None,
        }
    }
}

/// The value of a header, matched without regard to case.
pub fn header(headers: &str, name: &str) -> Option<String> {
    headers.lines().find_map(|line| {
        let (key, value) = line.split_once(':')?;
        key.trim().eq_ignore_ascii_case(name).then(|| value.trim().to_owned())
    })
}

fn body_limit(request_line: &str) -> usize {
    if request_line.starts_with("POST /vapi/") { MAX_VAPI_BODY_BYTES } else { MAX_BODY_BYTES }
}

/// Reads one line, charging it to what is left of the head budget.
async fn read_head_line<R: AsyncBufRead + Unpin>(reader: &mut R, budget: &mut usize) -> Result<String, Reject> {
    let mut line = Vec::new();
    // One extra byte so "exactly at the limit" and "over it" can be told apart.
    let read = (&mut *reader).take(*budget as u64 + 1).read_until(b'\n', &mut line).await.map_err(|_| Reject::Closed)?;
    if read > *budget {
        return Err(Reject::HeadTooLarge);
    }
    *budget -= read;
    if read == 0 || line.last() != Some(&b'\n') {
        return Err(Reject::Closed);
    }
    String::from_utf8(line).map_err(|_| Reject::Closed)
}

async fn read_head_unbounded_time<R: AsyncBufRead + Unpin>(reader: &mut R) -> Result<Head, Reject> {
    let mut budget = MAX_HEAD_BYTES;
    let request_line = read_head_line(reader, &mut budget).await?;
    let mut headers = String::new();
    loop {
        let line = read_head_line(reader, &mut budget).await?;
        if line == "\r\n" || line == "\n" {
            break;
        }
        headers.push_str(&line);
    }
    let length = match header(&headers, "Content-Length") {
        None => 0,
        Some(value) => value.parse::<usize>().map_err(|_| Reject::BadLength)?,
    };
    // Checked before anything is allocated.
    if length > body_limit(&request_line) {
        return Err(Reject::BodyTooLarge);
    }
    Ok(Head { request_line, headers, body_length: length })
}

/// Reads the request line and headers within the size limit and `READ_TIMEOUT`.
/// Nothing is allocated for the body yet.
pub async fn read_head<R: AsyncBufRead + Unpin>(reader: &mut R) -> Result<Head, Reject> {
    read_head_within(reader, READ_TIMEOUT).await
}

async fn read_head_within<R: AsyncBufRead + Unpin>(reader: &mut R, limit: Duration) -> Result<Head, Reject> {
    tokio::time::timeout(limit, read_head_unbounded_time(reader)).await.unwrap_or(Err(Reject::TimedOut))
}

/// Reads the body announced by `head`, within `READ_TIMEOUT`, after
/// reserving its size from the shared budget. Waiting for budget counts
/// towards the time limit, so a flood ends in `Busy` rather than a pile-up.
pub async fn read_body<R: AsyncBufRead + Unpin>(reader: &mut R, head: &Head, budget: &BodyBudget) -> Result<Body, Reject> {
    read_body_within(reader, head, budget, READ_TIMEOUT).await
}

async fn read_body_within<R: AsyncBufRead + Unpin>(reader: &mut R, head: &Head, budget: &BodyBudget, limit: Duration) -> Result<Body, Reject> {
    if head.body_length == 0 {
        return Ok(Body { bytes: Vec::new(), _reserved: None });
    }
    let reserved = match tokio::time::timeout(limit, budget.reserve(head.body_length)).await {
        Ok(Some(reserved)) => reserved,
        _ => return Err(Reject::Busy),
    };
    let mut bytes = vec![0; head.body_length];
    match tokio::time::timeout(limit, reader.read_exact(&mut bytes)).await {
        Ok(Ok(_)) => Ok(Body { bytes, _reserved: Some(reserved) }),
        Ok(Err(_)) => Err(Reject::Closed),
        Err(_) => Err(Reject::TimedOut),
    }
}

/// Head and body in one step, for tests and callers with nothing to check in between.
#[cfg(test)]
pub async fn read_request<R: AsyncBufRead + Unpin>(reader: &mut R) -> Result<Request, Reject> {
    read_request_within(reader, READ_TIMEOUT).await
}

#[cfg(test)]
async fn read_request_within<R: AsyncBufRead + Unpin>(reader: &mut R, limit: Duration) -> Result<Request, Reject> {
    let head = read_head_within(reader, limit).await?;
    let body = read_body_within(reader, &head, &BodyBudget::default(), limit).await?;
    Ok(Request { request_line: head.request_line, headers: head.headers, body: body.bytes })
}

/// What is worth logging from a browser's policy-violation report: which
/// rule was broken and the origin (scheme and host) of what was blocked.
/// Paths and query strings are dropped, since they can carry personal data.
pub fn policy_violation(body: &[u8]) -> Option<(String, String)> {
    let report: serde_json::Value = serde_json::from_slice(body).ok()?;
    // Browsers send {"csp-report": {...}} or a list of {"type":"csp-violation","body":{...}}.
    let details = report.get("csp-report").or_else(|| report.get(0).and_then(|first| first.get("body"))).or_else(|| report.get("body"))?;
    let field = |names: [&str; 2]| names.iter().find_map(|name| details.get(name).and_then(|value| value.as_str())).unwrap_or("");
    let directive: String = field(["effective-directive", "effectiveDirective"]).chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-').take(40).collect();
    let blocked = field(["blocked-uri", "blockedURL"]);
    let origin = match url::Url::parse(blocked) {
        Ok(parsed) if parsed.host_str().is_some() => format!("{}://{}", parsed.scheme(), parsed.host_str().unwrap_or("")),
        // Keywords such as "inline", "eval", "data", "blob".
        _ => blocked.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-').take(20).collect(),
    };
    (!directive.is_empty()).then_some((directive, origin))
}

/// The caller's address. Behind Fly, the TCP peer is Fly's proxy and the
/// real address is in `Fly-Client-IP`, which the proxy always overwrites.
pub fn client_ip(headers: &str, peer: Option<IpAddr>) -> Option<IpAddr> {
    header(headers, "Fly-Client-IP").and_then(|value| value.parse().ok()).or(peer)
}

/// How strictly a route is limited.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Class {
    /// Sign-in, 2FA and password reset: guessing must be slow.
    Auth,
    /// New accounts.
    Register,
    /// Routes that make the server fetch from other services.
    Upstream,
    /// Place-search type-ahead: a rider typing makes several calls a second in
    /// bursts. The answers are cached and shared, so this is cheap upstream.
    Suggest,
    /// Hazard-sensor reports, which arrive a few times a second while riding.
    Sensor,
    /// Asking for a route: a few a minute, more when a rider is rerouted.
    NavRoute,
    /// Road updates along a route, every couple of minutes.
    NavUpdates,
    /// Map traffic tiles: a map view asks for 20-40 at once, then more as it pans.
    Tiles,
    /// Everything else.
    General,
    /// Health checks and Vapi's own (secret-protected) calls.
    Exempt,
}

impl Class {
    /// (burst, seconds to earn one more request).
    fn allowance(self) -> (f64, f64) {
        match self {
            Class::Auth => (10.0, 6.0),       // 10 a minute
            Class::Register => (5.0, 720.0),  // 5 an hour
            Class::Upstream => (30.0, 2.0),   // 30 a minute
            Class::Suggest => (30.0, 0.5),    // a burst of 30, then 2 a second
            Class::Sensor => (60.0, 0.2),     // 5 a second
            Class::NavRoute => (8.0, 12.0),   // 8 at once, then 5 a minute
            Class::NavUpdates => (6.0, 20.0), // 6 at once, then 3 a minute
            Class::Tiles => (80.0, 0.25),     // a full screen twice over, then 4 a second
            Class::General => (120.0, 0.5),   // 120 a minute
            Class::Exempt => (f64::INFINITY, 0.0),
        }
    }
}

pub fn classify(request_line: &str) -> Class {
    let path = request_line.split_whitespace().nth(1).unwrap_or("");
    if path.starts_with("/health") || path.starts_with("/vapi/") {
        Class::Exempt
    } else if path.starts_with("/api/auth/register") {
        Class::Register
    } else if path.starts_with("/api/auth/") || path.starts_with("/api/account/") {
        Class::Auth
    } else if path.starts_with("/api/bikes/") || path.starts_with("/api/road/") || path.starts_with("/api/csp-report") || path.starts_with("/api/music/") {
        Class::Upstream
    } else if path.starts_with("/api/places/suggest") {
        Class::Suggest
    } else if path.starts_with("/api/places/search") || path.starts_with("/api/places/nearby") {
        // Button presses and submits, each of which can reach a public map service.
        Class::Upstream
    } else if path.starts_with("/api/sensors/") {
        Class::Sensor
    } else if path.starts_with("/api/nav/route") {
        Class::NavRoute
    } else if path.starts_with("/api/nav/updates") {
        Class::NavUpdates
    } else if path.starts_with("/api/nav/") {
        Class::Upstream
    } else if path.starts_with("/api/traffic/flow/") {
        Class::Tiles
    } else {
        Class::General
    }
}

struct Bucket {
    tokens: f64,
    updated: Instant,
}

/// Token buckets per caller address and route class, in memory.
#[derive(Default)]
pub struct RateLimiter {
    buckets: Mutex<HashMap<(IpAddr, Class), Bucket>>,
}

/// Buckets are swept once the table grows past this.
const SWEEP_AT: usize = 20_000;

impl RateLimiter {
    pub fn new() -> Self {
        Self::default()
    }

    /// Whether this caller may make one more request of this class now.
    pub fn allow(&self, ip: IpAddr, class: Class) -> bool {
        self.allow_at(ip, class, Instant::now())
    }

    fn allow_at(&self, ip: IpAddr, class: Class, now: Instant) -> bool {
        if class == Class::Exempt {
            return true;
        }
        let (burst, seconds_per_token) = class.allowance();
        let mut buckets = self.buckets.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        if buckets.len() > SWEEP_AT {
            // A bucket may only be forgotten once it would be full again;
            // dropping it sooner would hand a spent caller a fresh allowance.
            buckets.retain(|(_, class), bucket| {
                let (burst, seconds_per_token) = class.allowance();
                now.duration_since(bucket.updated).as_secs_f64() < burst * seconds_per_token
            });
        }
        let bucket = buckets.entry((ip, class)).or_insert(Bucket { tokens: burst, updated: now });
        let earned = now.duration_since(bucket.updated).as_secs_f64() / seconds_per_token;
        bucket.tokens = (bucket.tokens + earned).min(burst);
        bucket.updated = now;
        if bucket.tokens >= 1.0 {
            bucket.tokens -= 1.0;
            true
        } else {
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::BufReader;

    async fn read(raw: &[u8]) -> Result<Request, Reject> {
        read_request(&mut BufReader::new(raw)).await
    }

    #[tokio::test]
    async fn an_ordinary_request_is_read_whole() {
        let request = read(b"POST /api/rides HTTP/1.1\r\nHost: x\r\ncontent-LENGTH: 4\r\nAuthorization: Bearer abc\r\n\r\n{}  ").await.unwrap();
        assert_eq!(request.request_line, "POST /api/rides HTTP/1.1\r\n");
        assert_eq!(request.body, b"{}  ");
        assert_eq!(header(&request.headers, "authorization").as_deref(), Some("Bearer abc"));
        assert_eq!(header(&request.headers, "X-Missing"), None);
        assert!(read(b"GET /health HTTP/1.1\r\n\r\n").await.unwrap().body.is_empty());
    }

    #[tokio::test]
    async fn a_huge_declared_body_is_refused_before_any_allocation() {
        let huge = b"POST /frame HTTP/1.1\r\nContent-Length: 10000000000\r\n\r\n";
        assert_eq!(read(huge).await.unwrap_err(), Reject::BodyTooLarge);
        let over = format!("POST /api/garage/save HTTP/1.1\r\nContent-Length: {}\r\n\r\n", MAX_BODY_BYTES + 1);
        assert_eq!(read(over.as_bytes()).await.unwrap_err(), Reject::BodyTooLarge);
        assert_eq!(read(b"POST /x HTTP/1.1\r\nContent-Length: -5\r\n\r\n").await.unwrap_err(), Reject::BadLength);
    }

    #[tokio::test]
    async fn vapi_may_send_larger_bodies_than_apps() {
        let size = MAX_BODY_BYTES + 10;
        let mut raw = format!("POST /vapi/llm/chat/completions HTTP/1.1\r\nContent-Length: {size}\r\n\r\n").into_bytes();
        raw.extend(std::iter::repeat_n(b'x', size));
        assert_eq!(read(&raw).await.unwrap().body.len(), size);
    }

    #[tokio::test]
    async fn oversized_headers_are_refused() {
        let mut raw = b"GET / HTTP/1.1\r\n".to_vec();
        raw.extend(format!("X-Pad: {}\r\n\r\n", "a".repeat(MAX_HEAD_BYTES)).into_bytes());
        assert_eq!(read(&raw).await.unwrap_err(), Reject::HeadTooLarge);
        // A request line with no end is cut off at the same limit.
        assert_eq!(read(&vec![b'G'; MAX_HEAD_BYTES * 2]).await.unwrap_err(), Reject::HeadTooLarge);
        // Many small headers add up.
        let mut many = b"GET / HTTP/1.1\r\n".to_vec();
        for n in 0..2_000 {
            many.extend(format!("X-{n}: value\r\n").into_bytes());
        }
        many.extend(b"\r\n");
        assert_eq!(read(&many).await.unwrap_err(), Reject::HeadTooLarge);
    }

    #[tokio::test]
    async fn a_client_that_hangs_up_or_stalls_is_dropped() {
        assert_eq!(read(b"").await.unwrap_err(), Reject::Closed);
        assert_eq!(read(b"GET / HTTP/1.1\r\nHost: x").await.unwrap_err(), Reject::Closed);
        assert_eq!(read(b"POST /x HTTP/1.1\r\nContent-Length: 10\r\n\r\nabc").await.unwrap_err(), Reject::Closed);
        // A connection that sends half a request and then nothing.
        let (mut client, server) = tokio::io::duplex(64);
        tokio::io::AsyncWriteExt::write_all(&mut client, b"GET / HTTP/1.1\r\n").await.unwrap();
        let result = read_request_within(&mut BufReader::new(server), Duration::from_millis(50)).await;
        assert_eq!(result.unwrap_err(), Reject::TimedOut);
        drop(client);
    }

    #[tokio::test]
    async fn the_head_is_available_before_any_body_memory_is_taken() {
        let size = MAX_VAPI_BODY_BYTES;
        let raw = format!("POST /vapi/llm/chat/completions HTTP/1.1\r\nX-Vapi-Secret: wrong\r\nContent-Length: {size}\r\n\r\n");
        let budget = BodyBudget::default();
        let head = read_head(&mut BufReader::new(raw.as_bytes())).await.unwrap();
        assert_eq!(head.body_length, size);
        assert_eq!(header(&head.headers, "X-Vapi-Secret").as_deref(), Some("wrong"));
        assert_eq!(budget.free_bytes(), BODY_BUDGET_BYTES, "a caller refused on its headers never touches the budget");
    }

    #[tokio::test]
    async fn bodies_in_flight_share_one_budget() {
        // Room for one 8 KB body at a time.
        let budget = BodyBudget::new(8 * 1024);
        let head = Head { request_line: "POST /api/rides HTTP/1.1\r\n".to_owned(), headers: String::new(), body_length: 8 * 1024 };
        let first = read_body(&mut BufReader::new(vec![b'a'; 8 * 1024].as_slice()), &head, &budget).await.unwrap();
        assert_eq!(budget.free_bytes(), 0);
        // A second body can't be reserved while the first is held: it is refused as busy, not allocated.
        let second = read_body_within(&mut BufReader::new(vec![b'b'; 8 * 1024].as_slice()), &head, &budget, Duration::from_millis(50)).await;
        assert!(matches!(second, Err(Reject::Busy)));
        drop(first);
        assert_eq!(budget.free_bytes(), 8 * 1024, "finishing a request gives its room back");
        assert!(read_body(&mut BufReader::new(vec![b'c'; 8 * 1024].as_slice()), &head, &budget).await.is_ok());
        assert!(Reject::Busy.response().unwrap().0.starts_with("503"));
    }

    #[test]
    fn a_spent_registration_allowance_survives_the_sweep() {
        let limiter = RateLimiter::new();
        let start = Instant::now();
        let spender: IpAddr = "203.0.113.50".parse().unwrap();
        assert_eq!((0..9).filter(|_| limiter.allow_at(spender, Class::Register, start)).count(), 5);
        // Enough other callers to trigger a sweep, eleven minutes later.
        let later = start + Duration::from_secs(660);
        for n in 0..(SWEEP_AT as u32 + 10) {
            limiter.allow_at(IpAddr::V4(std::net::Ipv4Addr::from(0x0A00_0000 + n)), Class::General, later);
        }
        let again = (0..5).filter(|_| limiter.allow_at(spender, Class::Register, later)).count();
        assert!(again <= 1, "eleven minutes earns less than one registration, not a fresh five (got {again})");
    }

    #[test]
    fn policy_reports_are_reduced_to_the_rule_and_the_blocked_origin() {
        let classic = br#"{"csp-report":{"effective-directive":"connect-src","blocked-uri":"https://c.daily.co/call-machine/x.js?room=secret&token=abc","document-uri":"https://example.org/marie/?t=1"}}"#;
        assert_eq!(policy_violation(classic), Some(("connect-src".to_owned(), "https://c.daily.co".to_owned())));
        let modern = br#"[{"type":"csp-violation","body":{"effectiveDirective":"script-src-elem","blockedURL":"inline"}}]"#;
        assert_eq!(policy_violation(modern), Some(("script-src-elem".to_owned(), "inline".to_owned())));
        assert_eq!(policy_violation(b"not json"), None);
        assert_eq!(policy_violation(br#"{"csp-report":{"blocked-uri":"https://x.example/"}}"#), None, "no rule named, nothing to log");
        assert_eq!(classify("POST /api/csp-report HTTP/1.1"), Class::Upstream);
    }

    #[test]
    fn rejections_have_a_status_except_a_vanished_client() {
        assert!(Reject::BodyTooLarge.response().unwrap().0.starts_with("413"));
        assert!(Reject::HeadTooLarge.response().unwrap().0.starts_with("431"));
        assert!(Reject::TimedOut.response().unwrap().0.starts_with("408"));
        assert!(Reject::Closed.response().is_none());
    }

    #[test]
    fn the_real_caller_is_taken_from_flys_header() {
        let peer: IpAddr = "172.16.0.2".parse().unwrap();
        assert_eq!(client_ip("Host: x\r\nfly-client-ip: 203.0.113.9\r\n", Some(peer)), Some("203.0.113.9".parse().unwrap()));
        assert_eq!(client_ip("Host: x\r\n", Some(peer)), Some(peer));
        assert_eq!(client_ip("Fly-Client-IP: not-an-address\r\n", Some(peer)), Some(peer));
    }

    #[test]
    fn routes_fall_into_the_right_class() {
        assert_eq!(classify("POST /api/auth/login HTTP/1.1"), Class::Auth);
        assert_eq!(classify("POST /api/auth/password/reset HTTP/1.1"), Class::Auth);
        assert_eq!(classify("POST /api/auth/register HTTP/1.1"), Class::Register);
        assert_eq!(classify("POST /api/account/export HTTP/1.1"), Class::Auth);
        assert_eq!(classify("GET /api/bikes/makes?year=2025 HTTP/1.1"), Class::Upstream);
        assert_eq!(classify("POST /api/road/conditions HTTP/1.1"), Class::Upstream);
        assert_eq!(classify("POST /api/places/suggest HTTP/1.1"), Class::Suggest);
        assert_eq!(classify("POST /api/places/nearby HTTP/1.1"), Class::Upstream);
        assert_eq!(classify("POST /api/places/search HTTP/1.1"), Class::Upstream);
        assert_eq!(classify("POST /api/places/route HTTP/1.1"), Class::General);
        assert_eq!(classify("POST /api/nav/route HTTP/1.1"), Class::NavRoute);
        assert_eq!(classify("POST /api/nav/updates HTTP/1.1"), Class::NavUpdates);
        assert_eq!(classify("POST /api/nav/other HTTP/1.1"), Class::Upstream);
        assert_eq!(classify("GET /api/traffic/flow/12/655/1583.png HTTP/1.1"), Class::Tiles);
        assert_eq!(classify("POST /api/traffic/status HTTP/1.1"), Class::General);
        assert_eq!(classify("GET /marie/ HTTP/1.1"), Class::General);
        assert_eq!(classify("GET /health HTTP/1.1"), Class::Exempt);
        assert_eq!(classify("POST /vapi/llm/chat/completions HTTP/1.1"), Class::Exempt);
    }

    #[test]
    fn type_ahead_allows_a_burst_of_typing_but_not_a_flood() {
        let limiter = RateLimiter::new();
        let (rider, other): (IpAddr, IpAddr) = ("203.0.113.9".parse().unwrap(), "203.0.113.10".parse().unwrap());
        let start = Instant::now();
        assert_eq!((0..100).filter(|_| limiter.allow_at(rider, Class::Suggest, start)).count(), 30, "a burst of 30, then refused");
        assert!(limiter.allow_at(other, Class::Suggest, start), "another address is unaffected");
        let later = start + Duration::from_secs(2);
        assert_eq!((0..10).filter(|_| limiter.allow_at(rider, Class::Suggest, later)).count(), 4, "two a second are earned back");
        assert!(limiter.allow_at(rider, Class::General, start), "other routes are counted separately");
    }

    #[test]
    fn map_tiles_allow_a_screenful_at_once_but_routes_are_paced() {
        let limiter = RateLimiter::new();
        let (ip, start): (IpAddr, Instant) = ("203.0.113.20".parse().unwrap(), Instant::now());
        // A map view pulls 20-40 tiles in one go; panning twice in a row still works.
        assert_eq!((0..60).filter(|_| limiter.allow_at(ip, Class::Tiles, start)).count(), 60);
        assert!((0..40).all(|_| limiter.allow_at(ip, Class::Tiles, start + Duration::from_secs(10))), "four a second are earned back");
        // Routes: a burst for rerouting, then a few a minute. Updates are slower again.
        assert_eq!((0..20).filter(|_| limiter.allow_at(ip, Class::NavRoute, start)).count(), 8);
        assert!(limiter.allow_at(ip, Class::NavRoute, start + Duration::from_secs(13)));
        assert!(!limiter.allow_at(ip, Class::NavRoute, start + Duration::from_secs(14)));
        assert_eq!((0..20).filter(|_| limiter.allow_at(ip, Class::NavUpdates, start)).count(), 6);
        assert!(limiter.allow_at(ip, Class::NavUpdates, start + Duration::from_secs(21)));
    }

    #[test]
    fn sign_in_attempts_are_limited_per_address_and_refill_over_time() {
        let limiter = RateLimiter::new();
        let (attacker, other): (IpAddr, IpAddr) = ("203.0.113.9".parse().unwrap(), "203.0.113.10".parse().unwrap());
        let start = Instant::now();
        let allowed = (0..25).filter(|_| limiter.allow_at(attacker, Class::Auth, start)).count();
        assert_eq!(allowed, 10, "ten quick attempts, then refused");
        assert!(limiter.allow_at(other, Class::Auth, start), "another address is unaffected");
        assert!(limiter.allow_at(attacker, Class::General, start), "other routes are counted separately");
        assert!(!limiter.allow_at(attacker, Class::Auth, start + Duration::from_secs(3)));
        assert!(limiter.allow_at(attacker, Class::Auth, start + Duration::from_secs(7)), "one more is earned every six seconds");
        assert!((0..10_000).all(|_| limiter.allow_at(attacker, Class::Exempt, start)));
    }
}
