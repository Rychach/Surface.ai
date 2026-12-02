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

#[derive(Debug)]
pub struct Request {
    pub request_line: String,
    /// Raw header lines, `\r\n` separated.
    pub headers: String,
    pub body: Vec<u8>,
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
}

impl Reject {
    /// The status and message to send back, if the client is still worth answering.
    pub fn response(&self) -> Option<(&'static str, &'static str)> {
        match self {
            Reject::HeadTooLarge => Some(("431 Request Header Fields Too Large", "request headers are too large")),
            Reject::BodyTooLarge => Some(("413 Payload Too Large", "request body is too large")),
            Reject::BadLength => Some(("400 Bad Request", "invalid Content-Length")),
            Reject::TimedOut => Some(("408 Request Timeout", "request took too long")),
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

async fn read_request_unbounded_time<R: AsyncBufRead + Unpin>(reader: &mut R) -> Result<Request, Reject> {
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
    let mut body = vec![0; length];
    reader.read_exact(&mut body).await.map_err(|_| Reject::Closed)?;
    Ok(Request { request_line, headers, body })
}

/// Reads a whole request within the size limits and `READ_TIMEOUT`.
pub async fn read_request<R: AsyncBufRead + Unpin>(reader: &mut R) -> Result<Request, Reject> {
    read_request_within(reader, READ_TIMEOUT).await
}

async fn read_request_within<R: AsyncBufRead + Unpin>(reader: &mut R, limit: Duration) -> Result<Request, Reject> {
    tokio::time::timeout(limit, read_request_unbounded_time(reader)).await.unwrap_or(Err(Reject::TimedOut))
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
    } else if path.starts_with("/api/bikes/") || path.starts_with("/api/road/") {
        Class::Upstream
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
            // Idle for ten minutes means every bucket has refilled or nearly so.
            buckets.retain(|_, bucket| now.duration_since(bucket.updated) < Duration::from_secs(600));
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
        assert_eq!(classify("GET /marie/ HTTP/1.1"), Class::General);
        assert_eq!(classify("GET /health HTTP/1.1"), Class::Exempt);
        assert_eq!(classify("POST /vapi/llm/chat/completions HTTP/1.1"), Class::Exempt);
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
