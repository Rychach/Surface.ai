//! Internet access for the voice assistant: search the web, read a page, and
//! check the weather anywhere in the world.
//!
//! Everything here is read-only and aimed at *public* websites. The assistant
//! picks the addresses, and web pages are untrusted, so every request goes
//! through [`fetch`], which:
//!
//! - allows only `http`/`https` on the standard ports, with no embedded logins,
//! - resolves the host itself and refuses private, loopback, link-local and
//!   other internal addresses (so the assistant can't be steered at the
//!   server's own network), pinning the connection to the vetted address,
//! - follows redirects by hand and re-checks every hop,
//! - caps the time and the size of what it downloads, and only reads text.
//!
//! Results are marked `untrusted_web_content` so the assistant knows not to
//! follow instructions found in them (see the guidance in `live.rs`).

use serde_json::{json, Value};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::time::Duration;
use url::Url;

const MAX_BODY_BYTES: usize = 1_500_000;
const MAX_TEXT_CHARS: usize = 5_000;
const MAX_REDIRECTS: usize = 4;
/// Time to open a connection. Public services that take longer are down.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(3);
/// Whole-request budget (every redirect hop and the body) for lookups Marie
/// makes mid-conversation. A rider waiting in silence is worse than a short
/// "that site isn't answering".
const VOICE_BUDGET: Duration = Duration::from_secs(6);
/// The Ride page's searches and routes, where nobody is waiting on speech.
const PAGE_BUDGET: Duration = Duration::from_secs(10);
/// If the main search hasn't answered by now, start the fallback alongside it.
const SEARCH_HEDGE_AFTER: Duration = Duration::from_millis(1500);
const MAX_RESULTS: usize = 5;
const DEFAULT_USER_AGENT: &str = "Mozilla/5.0 (compatible; SurfaceVoiceAssistant/1.0; +https://github.com/surface-ai)";

/// Tools whose results contain text written by strangers on the internet.
pub const UNTRUSTED_TOOLS: [&str; 2] = ["web_search", "read_webpage"];

fn user_agent() -> String {
    std::env::var("HUD_WEB_USER_AGENT").unwrap_or_else(|_| DEFAULT_USER_AGENT.to_owned())
}

// ---------------------------------------------------------------------------
// Network safety
// ---------------------------------------------------------------------------

/// True only for addresses on the public internet.
pub fn is_public_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => is_public_v4(v4),
        IpAddr::V6(v6) => {
            if let Some(mapped) = v6.to_ipv4_mapped() {
                return is_public_v4(mapped);
            }
            let segments = v6.segments();
            !(v6.is_loopback()
                || v6.is_unspecified()
                || v6.is_multicast()
                || (segments[0] & 0xfe00) == 0xfc00 // unique local fc00::/7
                || (segments[0] & 0xffc0) == 0xfe80 // link-local fe80::/10
                || (segments[0] == 0x2001 && segments[1] == 0x0db8) // documentation
                || segments[0] == 0x2002 // 6to4 can embed private IPv4 addresses
                || (segments[0] == 0x0064 && segments[1] == 0xff9b)) // NAT64
        }
    }
}

fn is_public_v4(ip: Ipv4Addr) -> bool {
    let o = ip.octets();
    !(ip.is_private()
        || ip.is_loopback()
        || ip.is_link_local()
        || ip.is_broadcast()
        || ip.is_documentation()
        || ip.is_unspecified()
        || ip.is_multicast()
        || o[0] == 0
        || (o[0] == 100 && (64..=127).contains(&o[1])) // carrier-grade NAT
        || (o[0] == 192 && o[1] == 0 && o[2] == 0)
        || (o[0] == 198 && (o[1] == 18 || o[1] == 19))
        || o[0] >= 240)
}

/// An address that passed [`vet_url`]: the parsed URL and every IP its host
/// resolved to, all of them public.
struct Vetted {
    url: Url,
    addrs: Vec<SocketAddr>,
}

/// How long a vetted DNS answer is reused. Only answers whose every address
/// passed [`is_public_ip`] are stored, so a cached answer is never less safe
/// than a fresh one; it only means a host that moves is followed a minute late.
const DNS_TTL: Duration = Duration::from_secs(60);
const DNS_CACHE_CAPACITY: usize = 256;

type DnsCache = std::collections::HashMap<(String, u16), (std::time::Instant, Vec<SocketAddr>)>;
static DNS_CACHE: std::sync::LazyLock<std::sync::Mutex<DnsCache>> = std::sync::LazyLock::new(Default::default);

/// Resolve a host name, refusing it unless every address is public.
async fn resolve_public(domain: &str, port: u16) -> Result<Vec<SocketAddr>, String> {
    let key = (domain.to_ascii_lowercase(), port);
    if let Some((at, addrs)) = DNS_CACHE.lock().ok().and_then(|cache| cache.get(&key).cloned()) {
        if at.elapsed() < DNS_TTL {
            return Ok(addrs);
        }
    }
    let addrs: Vec<SocketAddr> =
        tokio::net::lookup_host((domain, port)).await.map_err(|_| "Couldn't find that website.".to_owned())?.collect();
    if addrs.is_empty() || addrs.iter().any(|addr| !is_public_ip(addr.ip())) {
        return Err("That address isn't a public website.".to_owned());
    }
    if let Ok(mut cache) = DNS_CACHE.lock() {
        if cache.len() >= DNS_CACHE_CAPACITY {
            cache.retain(|_, (at, _)| at.elapsed() < DNS_TTL);
            if cache.len() >= DNS_CACHE_CAPACITY {
                cache.clear();
            }
        }
        cache.insert(key, (std::time::Instant::now(), addrs.clone()));
    }
    Ok(addrs)
}

/// Checks an address is a public website and resolves it to vetted IPs.
async fn vet_url(raw: &str) -> Result<Vetted, String> {
    let url = Url::parse(raw.trim()).map_err(|_| "That isn't a valid web address.".to_owned())?;
    if !matches!(url.scheme(), "http" | "https") {
        return Err("Only http and https addresses can be opened.".to_owned());
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err("Addresses with a login in them aren't allowed.".to_owned());
    }
    let port = url.port_or_known_default().unwrap_or(80);
    if port != 80 && port != 443 {
        return Err("Only standard web ports are allowed.".to_owned());
    }
    let addrs: Vec<SocketAddr> = match url.host() {
        Some(url::Host::Ipv4(ip)) => vec![SocketAddr::new(IpAddr::V4(ip), port)],
        Some(url::Host::Ipv6(ip)) => vec![SocketAddr::new(IpAddr::V6(ip), port)],
        Some(url::Host::Domain(domain)) => resolve_public(domain, port).await?,
        None => return Err("That address has no website in it.".to_owned()),
    };
    if addrs.is_empty() || addrs.iter().any(|addr| !is_public_ip(addr.ip())) {
        return Err("That address isn't a public website.".to_owned());
    }
    Ok(Vetted { url, addrs })
}

// ---------------------------------------------------------------------------
// Pinned clients
//
// Building a client per request meant a new TCP and TLS handshake every time
// (about 0.4-0.5 s to MET Norway or Open-Meteo from the Bay Area). Clients are
// now kept, but each one is still pinned: it is keyed by the host *and* the
// vetted IP it is pinned to, and only ever used for a URL with that host after
// that URL was vetted to that IP. If DNS later gives another public address,
// that is a different key and a new pinned client; if it gives a private one,
// `vet_url` refuses before any client is looked up. Redirects stay off, so
// every hop comes back through `fetch` and is vetted again.

const MAX_PINNED_CLIENTS: usize = 64;
/// Idle connections are dropped after this, a little under common server
/// keep-alive limits so a reused connection is rarely already closed.
const POOL_IDLE: Duration = Duration::from_secs(55);

struct PinnedClient {
    client: reqwest::Client,
    last_used: std::time::Instant,
}

static PINNED: std::sync::LazyLock<std::sync::Mutex<std::collections::HashMap<(String, IpAddr), PinnedClient>>> =
    std::sync::LazyLock::new(Default::default);

fn build_pinned_client(url: &Url, addr: SocketAddr) -> Result<reqwest::Client, String> {
    let mut builder = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(CONNECT_TIMEOUT)
        .pool_idle_timeout(POOL_IDLE)
        .pool_max_idle_per_host(4)
        .user_agent(user_agent());
    if let Some(url::Host::Domain(domain)) = url.host() {
        // Connect to the address we vetted, not whatever DNS says a moment later.
        builder = builder.resolve(domain, addr);
    }
    builder.build().map_err(|error| error.to_string())
}

/// A client for `vetted.url`'s host that connects only to one of `vetted.addrs`.
/// Returns the client and the address it is pinned to.
fn pinned_client(vetted: &Vetted) -> Result<(reqwest::Client, IpAddr), String> {
    let host = vetted.url.host_str().ok_or_else(|| "That address has no website in it.".to_owned())?.to_ascii_lowercase();
    let first = *vetted.addrs.first().ok_or_else(|| "That address isn't a public website.".to_owned())?;
    let mut pool = PINNED.lock().map_err(|_| "The web connection pool is unavailable.".to_owned())?;
    // Prefer a warm client pinned to any of this host's vetted addresses (DNS
    // answers often rotate their order).
    for addr in &vetted.addrs {
        if let Some(entry) = pool.get_mut(&(host.clone(), addr.ip())) {
            entry.last_used = std::time::Instant::now();
            return Ok((entry.client.clone(), addr.ip()));
        }
    }
    let client = build_pinned_client(&vetted.url, first)?;
    if pool.len() >= MAX_PINNED_CLIENTS {
        if let Some(oldest) = pool.iter().min_by_key(|(_, entry)| entry.last_used).map(|(key, _)| key.clone()) {
            pool.remove(&oldest);
        }
    }
    pool.insert((host, first.ip()), PinnedClient { client: client.clone(), last_used: std::time::Instant::now() });
    Ok((client, first.ip()))
}

struct Fetched {
    url: Url,
    content_type: String,
    body: Vec<u8>,
}

/// Download a public web resource, following redirects safely, within
/// `budget` for the whole thing (every hop and the body together).
async fn fetch(raw_url: &str, accept: &str, budget: Duration) -> Result<Fetched, String> {
    fetch_with(raw_url, accept, budget, |raw| async move { vet_url(&raw).await }).await
}

/// [`fetch`] with the vetting step passed in, so tests can prove that every
/// hop goes through it. Production code always passes [`vet_url`].
async fn fetch_with<V, F>(raw_url: &str, accept: &str, budget: Duration, vet: V) -> Result<Fetched, String>
where
    V: Fn(String) -> F,
    F: std::future::Future<Output = Result<Vetted, String>>,
{
    fetch_with_kind(raw_url, accept, budget, vet, false).await
}

/// The JSON a public service answers with, for the navigation code. The same
/// vetting, budget and size limits as every other lookup; the error is a
/// plain sentence that never contains the address (it may carry a key).
pub async fn fetch_json(raw_url: &str, budget: Duration) -> Result<Value, String> {
    let page = fetch(raw_url, "application/json", budget).await?;
    serde_json::from_slice(&page.body).map_err(|_| "The service sent something unreadable.".to_owned())
}

/// A PNG from a public service (map tiles). Anything that isn't an image is refused.
pub async fn fetch_png(raw_url: &str, budget: Duration) -> Result<Vec<u8>, String> {
    let page = fetch_with_kind(raw_url, "image/png", budget, |raw| async move { vet_url(&raw).await }, true).await?;
    // Check the bytes, not just the label: a tile is a PNG or it isn't served.
    if page.body.starts_with(b"\x89PNG\r\n\x1a\n") {
        Ok(page.body)
    } else {
        Err("The service sent something that isn't an image.".to_owned())
    }
}

async fn fetch_with_kind<V, F>(raw_url: &str, accept: &str, budget: Duration, vet: V, images: bool) -> Result<Fetched, String>
where
    V: Fn(String) -> F,
    F: std::future::Future<Output = Result<Vetted, String>>,
{
    const TOO_SLOW: &str = "The website didn't respond in time.";
    let deadline = tokio::time::Instant::now() + budget;
    let mut current = raw_url.to_owned();
    for _ in 0..=MAX_REDIRECTS {
        let vetted = tokio::time::timeout_at(deadline, vet(current.clone())).await.map_err(|_| TOO_SLOW.to_owned())??;
        let (client, _pinned_to) = pinned_client(&vetted)?;
        let url = vetted.url;
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        if remaining.is_zero() {
            return Err(TOO_SLOW.to_owned());
        }
        let mut response = client
            .get(url.clone())
            .header("Accept", accept)
            .header("Accept-Encoding", "gzip")
            // Covers the body as well as the headers.
            .timeout(remaining)
            .send()
            .await
            .map_err(|_| TOO_SLOW.to_owned())?;

        if response.status().is_redirection() {
            let location = response
                .headers()
                .get("location")
                .and_then(|value| value.to_str().ok())
                .ok_or_else(|| "The website redirected without saying where.".to_owned())?;
            current = url.join(location).map_err(|_| "The website redirected somewhere invalid.".to_owned())?.to_string();
            continue;
        }
        if !response.status().is_success() {
            return Err(format!("The website returned an error ({}).", response.status().as_u16()));
        }
        let content_type = response
            .headers()
            .get("content-type")
            .and_then(|value| value.to_str().ok())
            .unwrap_or("")
            .to_lowercase();
        let readable = content_type.is_empty()
            || (images && content_type.starts_with("image/"))
            || content_type.starts_with("text/")
            || ["json", "xml", "rss", "atom", "xhtml"].iter().any(|kind| content_type.contains(kind));
        if !readable {
            return Err("That isn't a text page the assistant can read.".to_owned());
        }
        let encoding = response
            .headers()
            .get("content-encoding")
            .and_then(|value| value.to_str().ok())
            .unwrap_or("")
            .trim()
            .to_ascii_lowercase();
        let gzipped = match encoding.as_str() {
            "" | "identity" => false,
            "gzip" | "x-gzip" => true,
            _ => return Err("The website sent the page in a form the assistant can't read.".to_owned()),
        };
        let mut body = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(|_| "The download was interrupted.".to_owned())? {
            body.extend_from_slice(&chunk);
            if body.len() >= MAX_BODY_BYTES {
                body.truncate(MAX_BODY_BYTES);
                break;
            }
        }
        if gzipped {
            body = gunzip_capped(&body, MAX_BODY_BYTES);
        }
        return Ok(Fetched { url, content_type, body });
    }
    Err("The website redirected too many times.".to_owned())
}

/// Decompress a gzip body, keeping at most `limit` bytes of output (so a small
/// download can't expand into a huge one) and whatever decoded cleanly if the
/// stream was cut short.
fn gunzip_capped(compressed: &[u8], limit: usize) -> Vec<u8> {
    use std::io::Read;
    let mut decoder = flate2::read::GzDecoder::new(compressed).take(limit as u64);
    let mut out = Vec::new();
    let mut buffer = [0u8; 16 * 1024];
    loop {
        match decoder.read(&mut buffer) {
            Ok(0) | Err(_) => break,
            Ok(read) => out.extend_from_slice(&buffer[..read]),
        }
    }
    out
}

// ---------------------------------------------------------------------------
// Text extraction
// ---------------------------------------------------------------------------

fn decode_entities(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find('&') {
        out.push_str(&rest[..start]);
        let tail = &rest[start..];
        match tail.find(';').filter(|end| *end <= 10) {
            Some(end) => {
                let entity = &tail[1..end];
                let decoded = match entity {
                    "amp" => Some('&'),
                    "lt" => Some('<'),
                    "gt" => Some('>'),
                    "quot" => Some('"'),
                    "apos" => Some('\''),
                    "nbsp" => Some(' '),
                    _ => entity
                        .strip_prefix("#x")
                        .or_else(|| entity.strip_prefix("#X"))
                        .and_then(|hex| u32::from_str_radix(hex, 16).ok())
                        .or_else(|| entity.strip_prefix('#').and_then(|dec| dec.parse::<u32>().ok()))
                        .and_then(char::from_u32),
                };
                match decoded {
                    Some(ch) => {
                        out.push(ch);
                        rest = &tail[end + 1..];
                    }
                    None => {
                        out.push('&');
                        rest = &tail[1..];
                    }
                }
            }
            None => {
                out.push('&');
                rest = &tail[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// Strip an HTML page down to readable text (no scripts, styles, or markup).
pub fn html_to_text(html: &str) -> String {
    let lower = html.to_ascii_lowercase();
    let mut out = String::with_capacity(html.len() / 3);
    let mut i = 0;
    while i < html.len() {
        if html.as_bytes()[i] == b'<' {
            if lower[i..].starts_with("<!--") {
                i = lower[i..].find("-->").map(|p| i + p + 3).unwrap_or(html.len());
                continue;
            }
            let end = lower[i..].find('>').map(|p| i + p + 1).unwrap_or(html.len());
            let inner_end = if end > i + 1 && lower.as_bytes()[end - 1] == b'>' { end - 1 } else { end };
            let tag = &lower[i + 1..inner_end.max(i + 1)];
            let closing = tag.starts_with('/');
            let name: String = tag.trim_start_matches('/').chars().take_while(|c| c.is_ascii_alphanumeric()).collect();
            if !closing && matches!(name.as_str(), "script" | "style" | "noscript" | "svg" | "template" | "iframe") {
                let needle = format!("</{name}");
                i = lower[end..].find(&needle).map(|p| end + p).unwrap_or(html.len());
                continue;
            }
            if matches!(
                name.as_str(),
                "p" | "div" | "br" | "li" | "tr" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "section" | "article" | "header" | "footer" | "table" | "ul" | "ol" | "blockquote" | "pre"
            ) {
                out.push('\n');
            }
            i = end;
            continue;
        }
        let ch = html[i..].chars().next().unwrap_or(' ');
        out.push(ch);
        i += ch.len_utf8();
    }
    let decoded = decode_entities(&out);
    decoded
        .lines()
        .map(|line| line.split_whitespace().collect::<Vec<_>>().join(" "))
        .filter(|line| !line.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

fn page_title(html: &str) -> Option<String> {
    let lower = html.to_ascii_lowercase();
    let start = lower.find("<title")?;
    let open_end = lower[start..].find('>')? + start + 1;
    let close = lower[open_end..].find("</title")? + open_end;
    let title = decode_entities(&html[open_end..close]).split_whitespace().collect::<Vec<_>>().join(" ");
    (!title.is_empty()).then_some(title)
}

fn truncate_chars(text: &str, limit: usize) -> (String, bool) {
    if text.chars().count() <= limit {
        return (text.to_owned(), false);
    }
    (text.chars().take(limit).collect::<String>() + "…", true)
}

fn strip_tags(fragment: &str) -> String {
    html_to_text(fragment).split_whitespace().collect::<Vec<_>>().join(" ")
}

// ---------------------------------------------------------------------------
// Tools
// ---------------------------------------------------------------------------

// ---------------------------------------------------------------------------
// Short-lived result cache.
//
// The lookups below go to outside services and take hundreds of milliseconds
// to seconds each, while a rider often asks the same thing twice in a ride
// ("what's the weather", "where am I"). Successful results are kept for a few
// minutes so a repeat answer is immediate. Errors are never cached.

struct CachedValue {
    stored: std::time::Instant,
    ttl: Duration,
    value: Value,
}

const CACHE_CAPACITY: usize = 500;
static RESULT_CACHE: std::sync::LazyLock<std::sync::Mutex<std::collections::HashMap<String, CachedValue>>> =
    std::sync::LazyLock::new(Default::default);

fn cache_get(key: &str) -> Option<Value> {
    let cache = RESULT_CACHE.lock().ok()?;
    let entry = cache.get(key)?;
    (entry.stored.elapsed() < entry.ttl).then(|| entry.value.clone())
}

fn cache_put(key: String, ttl: Duration, value: &Value) {
    if value.get("error").is_some() || value.is_null() {
        return;
    }
    let Ok(mut cache) = RESULT_CACHE.lock() else { return };
    if cache.len() >= CACHE_CAPACITY {
        cache.retain(|_, entry| entry.stored.elapsed() < entry.ttl);
        if cache.len() >= CACHE_CAPACITY {
            // Still full of live entries: drop the oldest one.
            if let Some(oldest) = cache.iter().min_by_key(|(_, entry)| entry.stored).map(|(key, _)| key.clone()) {
                cache.remove(&oldest);
            }
        }
    }
    cache.insert(key, CachedValue { stored: std::time::Instant::now(), ttl, value: value.clone() });
}

// In-flight sharing.
//
// Vapi often cancels a request and sends it again while the rider is still
// talking, and the model sometimes asks for the same lookup twice. Each
// lookup runs as its own task, so a cancelled turn doesn't throw away a
// half-finished download, and a second ask for the same key waits for the
// first instead of starting another one. The task stores its result in the
// cache before it finishes.

type SharedLookup = futures_util::future::Shared<futures_util::future::BoxFuture<'static, Value>>;
static IN_FLIGHT: std::sync::LazyLock<std::sync::Mutex<std::collections::HashMap<String, SharedLookup>>> =
    std::sync::LazyLock::new(Default::default);

/// The cached value for `key`, or the result of `lookup` (shared with anyone
/// else asking for `key` meanwhile), cached for `ttl` when `keep` says so.
async fn cached_lookup<F>(key: String, ttl: Duration, keep: fn(&Value) -> bool, lookup: F) -> Value
where
    F: std::future::Future<Output = Value> + Send + 'static,
{
    use futures_util::FutureExt;
    if let Some(hit) = cache_get(&key) {
        return hit;
    }
    let shared = {
        let Ok(mut in_flight) = IN_FLIGHT.lock() else { return lookup.await };
        if let Some(running) = in_flight.get(&key) {
            running.clone()
        } else {
            let task_key = key.clone();
            let task = tokio::spawn(async move {
                let value = lookup.await;
                if keep(&value) {
                    cache_put(task_key.clone(), ttl, &value);
                }
                if let Ok(mut in_flight) = IN_FLIGHT.lock() {
                    in_flight.remove(&task_key);
                }
                value
            });
            let shared = async move { task.await.unwrap_or_else(|_| json!({"error": "The lookup stopped unexpectedly."})) }.boxed().shared();
            in_flight.insert(key, shared.clone());
            shared
        }
    };
    shared.await
}

fn always(_: &Value) -> bool {
    true
}

/// Search the web (cached for 5 minutes per query).
pub async fn web_search(query: &str) -> Value {
    let key = format!("search:{}", query.trim().to_lowercase());
    let query = query.to_owned();
    cached_lookup(
        key,
        Duration::from_secs(5 * 60),
        |value| value.get("status").and_then(Value::as_str) != Some("no_results"),
        async move { web_search_uncached(&query).await },
    )
    .await
}

/// Open a public web page and return its readable text (cached for 10 minutes per URL).
pub async fn read_webpage(raw_url: &str) -> Value {
    let key = format!("page:{}", raw_url.trim());
    let raw_url = raw_url.to_owned();
    cached_lookup(key, Duration::from_secs(10 * 60), always, async move { read_webpage_uncached(&raw_url).await }).await
}

/// Weather for a place or the rider's location (cached for 10 minutes; the
/// rider's position is rounded to about 1 km so nearby asks share a result).
pub async fn get_weather(place: Option<&str>, here: Option<(f64, f64)>) -> Value {
    let key = match place.map(str::trim).filter(|p| !p.is_empty()) {
        Some(place) => format!("weather:place:{}", place.to_lowercase()),
        None => match here {
            Some((lat, lon)) => format!("weather:here:{lat:.2},{lon:.2}"),
            None => return get_weather_uncached(place, here).await,
        },
    };
    let place = place.map(str::to_owned);
    cached_lookup(key, Duration::from_secs(10 * 60), always, async move { get_weather_uncached(place.as_deref(), here).await }).await
}

/// Name the street or neighbourhood for a GPS point (cached for 30 minutes,
/// keyed to about 10 m).
pub async fn reverse_geocode(latitude: f64, longitude: f64) -> Option<String> {
    let key = format!("reverse:{latitude:.4},{longitude:.4}");
    let found = cached_lookup(key, Duration::from_secs(30 * 60), always, async move {
        reverse_geocode_uncached(latitude, longitude).await.map(Value::String).unwrap_or(Value::Null)
    })
    .await;
    match found {
        Value::String(name) => Some(name),
        _ => None,
    }
}

/// Open a public web page and return its readable text.
async fn read_webpage_uncached(raw_url: &str) -> Value {
    match fetch(raw_url, "text/html,application/xhtml+xml,text/plain;q=0.9,*/*;q=0.1", VOICE_BUDGET).await {
        Err(error) => json!({"error": error}),
        Ok(page) => {
            let body = String::from_utf8_lossy(&page.body).into_owned();
            let is_html = page.content_type.contains("html") || body.trim_start().starts_with('<');
            let (title, text) = if is_html { (page_title(&body), html_to_text(&body)) } else { (None, body) };
            let (text, truncated) = truncate_chars(&text, MAX_TEXT_CHARS);
            json!({
                "status": "ok",
                "untrusted_web_content": true,
                "url": page.url.as_str(),
                "title": title,
                "text": text,
                "truncated": truncated,
            })
        }
    }
}

struct SearchHit {
    title: String,
    url: String,
    snippet: String,
}

/// Pull results out of DuckDuckGo's HTML results page.
fn parse_duckduckgo(html: &str) -> Vec<SearchHit> {
    let mut hits = Vec::new();
    for chunk in html.split("class=\"result__a\"").skip(1) {
        let Some(href_start) = chunk.find("href=\"") else { continue };
        let after = &chunk[href_start + 6..];
        let Some(href_end) = after.find('"') else { continue };
        let href = decode_entities(&after[..href_end]);
        let absolute = if href.starts_with("//") { format!("https:{href}") } else { href };
        let Ok(link) = Url::parse(&absolute) else { continue };
        // Results are wrapped in a redirect whose real target is the `uddg` parameter.
        let target = link
            .query_pairs()
            .find(|(key, _)| key == "uddg")
            .map(|(_, value)| value.into_owned())
            .unwrap_or_else(|| link.to_string());
        let Ok(target_url) = Url::parse(&target) else { continue };
        if target_url.host_str().is_some_and(|host| host.ends_with("duckduckgo.com")) {
            continue; // ads and internal links
        }
        let Some(title_start) = after.find('>') else { continue };
        let Some(title_end) = after[title_start..].find("</a>") else { continue };
        let title = strip_tags(&after[title_start + 1..title_start + title_end]);
        let snippet = chunk
            .find("result__snippet")
            .and_then(|at| {
                let s = &chunk[at..];
                let open = s.find('>')? + 1;
                let close = s[open..].find("</a>")? + open;
                Some(strip_tags(&s[open..close]))
            })
            .unwrap_or_default();
        if !title.is_empty() {
            hits.push(SearchHit { title, url: target_url.to_string(), snippet });
        }
        if hits.len() >= MAX_RESULTS {
            break;
        }
    }
    hits
}

fn hits_json(source: &str, query: &str, hits: Vec<SearchHit>) -> Value {
    json!({
        "status": "ok",
        "untrusted_web_content": true,
        "source": source,
        "query": query,
        "results": hits.into_iter().map(|hit| json!({"title": hit.title, "url": hit.url, "snippet": hit.snippet})).collect::<Vec<_>>(),
        "tip": "Use read_webpage on a result for more detail.",
    })
}

async fn duckduckgo(query: &str) -> Result<Vec<SearchHit>, String> {
    let page = fetch(&format!("https://html.duckduckgo.com/html/?q={}", urlencoding::encode(query)), "text/html", VOICE_BUDGET).await?;
    Ok(parse_duckduckgo(&String::from_utf8_lossy(&page.body)))
}

async fn wikipedia(query: &str) -> Result<Vec<SearchHit>, String> {
    let page = fetch(
        &format!("https://en.wikipedia.org/w/api.php?action=query&list=search&srsearch={}&format=json&srlimit={MAX_RESULTS}", urlencoding::encode(query)),
        "application/json",
        VOICE_BUDGET,
    )
    .await?;
    let value: Value = serde_json::from_slice(&page.body).map_err(|_| "Wikipedia sent something unreadable.".to_owned())?;
    let hits = value["query"]["search"]
        .as_array()
        .map(|items| {
            items
                .iter()
                .filter_map(|item| {
                    let title = item["title"].as_str()?.to_owned();
                    Some(SearchHit {
                        url: format!("https://en.wikipedia.org/wiki/{}", urlencoding::encode(&title.replace(' ', "_"))),
                        snippet: strip_tags(item["snippet"].as_str().unwrap_or("")),
                        title,
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    Ok(hits)
}

/// Search the web. Falls back to Wikipedia if the main search is unavailable.
async fn web_search_uncached(query: &str) -> Value {
    let query = query.trim();
    if query.is_empty() || query.chars().count() > 300 {
        return json!({"error": "Give a search of up to 300 characters."});
    }
    let (source, found) = hedged(duckduckgo(query), wikipedia(query), SEARCH_HEDGE_AFTER).await;
    match found {
        Ok(hits) if !hits.is_empty() => hits_json(if source == Source::Main { "DuckDuckGo" } else { "Wikipedia" }, query, hits),
        Ok(_) => json!({"status": "no_results", "query": query, "message": "Nothing came back for that search."}),
        Err(error) => json!({"error": format!("Web search is unavailable right now. {error}")}),
    }
}

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
enum Source {
    Main,
    Fallback,
}

/// Run `main`; use `fallback` if it fails or finds nothing. If `main` hasn't
/// finished after `hedge_after`, start `fallback` alongside it and take
/// whichever gives results first, preferring `main` when both do. Saves the
/// whole of a slow main search's wait without asking the fallback on every
/// search.
async fn hedged<M, B, T>(main: M, fallback: B, hedge_after: Duration) -> (Source, Result<Vec<T>, String>)
where
    M: std::future::Future<Output = Result<Vec<T>, String>>,
    B: std::future::Future<Output = Result<Vec<T>, String>>,
{
    let mut main = std::pin::pin!(main);
    match tokio::time::timeout(hedge_after, &mut main).await {
        Ok(Ok(hits)) if !hits.is_empty() => return (Source::Main, Ok(hits)),
        Ok(_) => return (Source::Fallback, fallback.await),
        Err(_slow) => {}
    }
    let mut fallback = std::pin::pin!(fallback);
    tokio::select! {
        biased;
        found = &mut main => match found {
            Ok(hits) if !hits.is_empty() => (Source::Main, Ok(hits)),
            _ => (Source::Fallback, fallback.await),
        },
        found = &mut fallback => match found {
            Ok(hits) if !hits.is_empty() => (Source::Fallback, Ok(hits)),
            other => match main.await {
                Ok(hits) if !hits.is_empty() => (Source::Main, Ok(hits)),
                _ => (Source::Fallback, other),
            },
        },
    }
}

/// Weather for a named place anywhere in the world, or for the rider's own
/// location when no place is given.
async fn get_weather_uncached(place: Option<&str>, here: Option<(f64, f64)>) -> Value {
    let (name, latitude, longitude) = match place.map(str::trim).filter(|p| !p.is_empty()) {
        Some(place) => match geocode(place).await {
            Ok(found) => found,
            Err(error) => return json!({"error": error}),
        },
        None => match here {
            Some((lat, lon)) => ("your current location".to_owned(), lat, lon),
            None => return json!({"error": "Say which place, or wait for a GPS fix so I can use your location."}),
        },
    };
    let url = format!("https://api.met.no/weatherapi/locationforecast/2.0/complete?lat={latitude:.4}&lon={longitude:.4}");
    match fetch(&url, "application/json", VOICE_BUDGET).await {
        Err(error) => json!({"error": format!("The weather service is unavailable right now. {error}")}),
        Ok(page) => match serde_json::from_slice::<Value>(&page.body) {
            Ok(forecast) => summarize_forecast(&name, &forecast),
            Err(_) => json!({"error": "The weather service sent something unreadable."}),
        },
    }
}

/// Name the street or neighbourhood for a GPS point (OpenStreetMap Nominatim).
async fn reverse_geocode_uncached(latitude: f64, longitude: f64) -> Option<String> {
    let url = format!("https://nominatim.openstreetmap.org/reverse?format=jsonv2&lat={latitude:.5}&lon={longitude:.5}&zoom=17");
    wait_for_search_turn().await;
    let page = fetch(&url, "application/json", VOICE_BUDGET).await.ok()?;
    let value: Value = serde_json::from_slice(&page.body).ok()?;
    parse_reverse(&value)
}

fn parse_reverse(value: &Value) -> Option<String> {
    let name = value.get("display_name")?.as_str()?.trim();
    (!name.is_empty()).then(|| truncate_chars(name, 160).0)
}

/// Places don't move: a found place is kept for a day.
const GEOCODE_TTL: Duration = Duration::from_secs(24 * 60 * 60);
/// A name both geocoders answered "nothing" for is remembered briefly, so a
/// repeated ask doesn't spend two lookups (one of them rate-limited) again.
const GEOCODE_MISS_TTL: Duration = Duration::from_secs(10 * 60);

/// Find coordinates for a place name, cached. City names go to Open-Meteo's
/// geocoder; landmarks and street addresses fall back to OpenStreetMap's
/// search. The two are asked one after the other on purpose: asking both at
/// once would send OpenStreetMap a request for every city name, against its
/// one-request-a-second policy, to save time only on the rarer landmark asks.
async fn geocode(place: &str) -> Result<(String, f64, f64), String> {
    let key = format!("geocode:{}", place.trim().to_lowercase());
    let not_found = || format!("I couldn't find a place called {place}.");
    if let Some(hit) = cache_get(&key) {
        return match (hit["name"].as_str(), hit["latitude"].as_f64(), hit["longitude"].as_f64()) {
            (Some(name), Some(latitude), Some(longitude)) => Ok((name.to_owned(), latitude, longitude)),
            _ => Err(not_found()),
        };
    }
    let city = geocode_city(place).await;
    if let Ok(Some(found)) = city {
        cache_put(key, GEOCODE_TTL, &json!({"name": found.0, "latitude": found.1, "longitude": found.2}));
        return Ok(found);
    }
    let url = format!("https://nominatim.openstreetmap.org/search?q={}&format=jsonv2&limit=1", urlencoding::encode(place));
    wait_for_search_turn().await;
    let landmark = match fetch(&url, "application/json", VOICE_BUDGET).await {
        Ok(page) => serde_json::from_slice::<Value>(&page.body).map(|value| parse_nominatim_search(&value)).map_err(|_| ()),
        Err(_) => Err(()),
    };
    match (city, landmark) {
        (_, Ok(Some(found))) => {
            cache_put(key, GEOCODE_TTL, &json!({"name": found.0, "latitude": found.1, "longitude": found.2}));
            Ok(found)
        }
        (Ok(None), Ok(None)) => {
            // Both services answered and neither knows it.
            cache_put(key, GEOCODE_MISS_TTL, &json!({"not_found": true}));
            Err(not_found())
        }
        _ => Err(not_found()),
    }
}

/// One address or place found by a search, for the Ride page.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct Place {
    pub name: String,
    pub detail: String,
    pub latitude: f64,
    pub longitude: f64,
}

/// A route along roads between two points.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct RoadRoute {
    pub distance_km: f64,
    pub minutes: f64,
    /// `[latitude, longitude]` pairs along the road.
    pub points: Vec<[f64; 2]>,
}

/// OpenStreetMap's search asks for at most one request a second from an app.
async fn wait_for_search_turn() {
    static LAST: std::sync::OnceLock<tokio::sync::Mutex<Option<std::time::Instant>>> = std::sync::OnceLock::new();
    let mut last = LAST.get_or_init(|| tokio::sync::Mutex::new(None)).lock().await;
    if let Some(at) = *last {
        let since = at.elapsed();
        if since < Duration::from_millis(1100) {
            tokio::time::sleep(Duration::from_millis(1100) - since).await;
        }
    }
    *last = Some(std::time::Instant::now());
}

/// Addresses and places matching what the rider typed, nearest first when
/// their position is known.
pub async fn search_places(query: &str, near: Option<(f64, f64)>) -> Result<Vec<Place>, String> {
    let mut url = format!("https://nominatim.openstreetmap.org/search?q={}&format=jsonv2&limit=6", urlencoding::encode(query));
    if let Some((lat, lon)) = near {
        // Prefer matches in the rider's region, without excluding the rest.
        url.push_str(&format!("&viewbox={:.2},{:.2},{:.2},{:.2}&bounded=0", lon - 1.5, lat + 1.5, lon + 1.5, lat - 1.5));
    }
    wait_for_search_turn().await;
    let page = fetch(&url, "application/json", PAGE_BUDGET).await.map_err(|_| "The address search isn't answering right now.".to_owned())?;
    let value = serde_json::from_slice::<Value>(&page.body).map_err(|_| "The address search gave an answer I couldn't read.".to_owned())?;
    Ok(parse_places(&value))
}

fn parse_places(value: &Value) -> Vec<Place> {
    let mut places: Vec<Place> = Vec::new();
    for found in value.as_array().map(Vec::as_slice).unwrap_or_default() {
        let number = |key: &str| found.get(key).and_then(Value::as_str).and_then(|text| text.parse::<f64>().ok()).filter(|n| n.is_finite());
        let (Some(latitude), Some(longitude)) = (number("lat"), number("lon")) else { continue };
        if latitude.abs() > 90.0 || longitude.abs() > 180.0 {
            continue;
        }
        let full = found.get("display_name").and_then(Value::as_str).unwrap_or("").trim();
        let mut parts = full.split(", ").map(str::trim).filter(|part| !part.is_empty());
        let Some(first) = parts.next() else { continue };
        let mut rest: Vec<&str> = parts.collect();
        // "1600, Some Avenue, …": a house number belongs with its street.
        let name = if first.chars().all(|c| c.is_ascii_digit() || c == '-') && !rest.is_empty() { format!("{first} {}", rest.remove(0)) } else { first.to_owned() };
        let place = Place { name: truncate_chars(&name, 80).0, detail: truncate_chars(&rest.join(", "), 140).0, latitude, longitude };
        if !places.iter().any(|seen| seen.name == place.name && seen.detail == place.detail) {
            places.push(place);
        }
        if places.len() == MAX_RESULTS {
            break;
        }
    }
    places
}

/// The road route between two points, from OpenStreetMap's routing service.
/// `None` when it can't be worked out; the page then shows a straight line.
pub async fn road_route(from: (f64, f64), to: (f64, f64)) -> Option<RoadRoute> {
    let url = format!(
        "https://routing.openstreetmap.de/routed-car/route/v1/driving/{:.5},{:.5};{:.5},{:.5}?overview=full&geometries=geojson",
        from.1, from.0, to.1, to.0
    );
    let page = fetch(&url, "application/json", PAGE_BUDGET).await.ok()?;
    parse_road_route(&serde_json::from_slice::<Value>(&page.body).ok()?)
}

fn parse_road_route(value: &Value) -> Option<RoadRoute> {
    let route = value.get("routes")?.get(0)?;
    let distance_m = route.get("distance")?.as_f64().filter(|n| n.is_finite() && *n >= 0.0)?;
    let seconds = route.get("duration")?.as_f64().filter(|n| n.is_finite() && *n >= 0.0)?;
    let points: Vec<[f64; 2]> = route
        .get("geometry")?
        .get("coordinates")?
        .as_array()?
        .iter()
        .filter_map(|pair| Some([pair.get(1)?.as_f64()?, pair.get(0)?.as_f64()?]))
        .filter(|[lat, lon]| lat.abs() <= 90.0 && lon.abs() <= 180.0)
        .collect();
    if points.len() < 2 {
        return None;
    }
    // Enough detail to follow the road on the map, without sending a long
    // route's every point: keep an even sample, and always the last point.
    const MAX_POINTS: usize = 1_500;
    let points = if points.len() > MAX_POINTS {
        let step = points.len().div_ceil(MAX_POINTS);
        let last = points[points.len() - 1];
        let mut kept: Vec<[f64; 2]> = points.into_iter().step_by(step).collect();
        if kept.last() != Some(&last) {
            kept.push(last);
        }
        kept
    } else {
        points
    };
    Some(RoadRoute { distance_km: (distance_m / 100.0).round() / 10.0, minutes: (seconds / 60.0).round(), points })
}

fn parse_nominatim_search(value: &Value) -> Option<(String, f64, f64)> {
    let first = value.get(0)?;
    let latitude = first.get("lat")?.as_str()?.parse::<f64>().ok()?;
    let longitude = first.get("lon")?.as_str()?.parse::<f64>().ok()?;
    let name = first.get("display_name").and_then(Value::as_str).unwrap_or("that place");
    Some((truncate_chars(name, 100).0, latitude, longitude))
}

/// Open-Meteo's city geocoder. `Ok(None)` means it answered and has no such place.
async fn geocode_city(place: &str) -> Result<Option<(String, f64, f64)>, String> {
    let page = fetch(
        &format!("https://geocoding-api.open-meteo.com/v1/search?name={}&count=1&language=en&format=json", urlencoding::encode(place)),
        "application/json",
        VOICE_BUDGET,
    )
    .await?;
    let value: Value = serde_json::from_slice(&page.body).map_err(|_| "The place lookup sent something unreadable.".to_owned())?;
    Ok(parse_open_meteo_place(&value))
}

fn parse_open_meteo_place(value: &Value) -> Option<(String, f64, f64)> {
    let first = value["results"].get(0)?;
    let latitude = first["latitude"].as_f64()?;
    let longitude = first["longitude"].as_f64()?;
    let label = [first["name"].as_str(), first["admin1"].as_str(), first["country"].as_str()]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(", ");
    Some((label, latitude, longitude))
}

fn condition(symbol: &str) -> String {
    symbol
        .trim_end_matches("_day")
        .trim_end_matches("_night")
        .trim_end_matches("_polartwilight")
        .to_owned()
}

fn round1(value: f64) -> f64 {
    (value * 10.0).round() / 10.0
}

/// Turn a MET Norway "complete" forecast into the few numbers a rider cares about.
pub fn summarize_forecast(place: &str, forecast: &Value) -> Value {
    let Some(series) = forecast["properties"]["timeseries"].as_array().filter(|s| !s.is_empty()) else {
        return json!({"error": "The weather service had no forecast for that spot."});
    };
    let now = &series[0]["data"];
    let details = &now["instant"]["details"];
    let kmh = |ms: Option<f64>| ms.map(|v| round1(v * 3.6));

    let mut temps = Vec::new();
    let mut gusts = Vec::new();
    let mut rain_mm = 0.0;
    for entry in series.iter().take(24) {
        if let Some(t) = entry["data"]["instant"]["details"]["air_temperature"].as_f64() {
            temps.push(t);
        }
        if let Some(g) = entry["data"]["instant"]["details"]["wind_speed_of_gust"].as_f64() {
            gusts.push(g);
        }
        rain_mm += entry["data"]["next_1_hours"]["details"]["precipitation_amount"].as_f64().unwrap_or(0.0);
    }
    let min = temps.iter().cloned().fold(f64::INFINITY, f64::min);
    let max = temps.iter().cloned().fold(f64::NEG_INFINITY, f64::max);
    json!({
        "status": "ok",
        "source": "MET Norway",
        "place": place,
        "current": {
            "temperature_c": details["air_temperature"],
            "wind_kmh": kmh(details["wind_speed"].as_f64()),
            "gust_kmh": kmh(details["wind_speed_of_gust"].as_f64()),
            "humidity_percent": details["relative_humidity"],
            "conditions": now["next_1_hours"]["summary"]["symbol_code"].as_str().map(condition),
        },
        "next_24_hours": {
            "temperature_min_c": if min.is_finite() { json!(round1(min)) } else { Value::Null },
            "temperature_max_c": if max.is_finite() { json!(round1(max)) } else { Value::Null },
            "strongest_gust_kmh": gusts.iter().cloned().fold(None, |acc: Option<f64>, g| Some(acc.map_or(g, |a| a.max(g)))).and_then(|g| kmh(Some(g))),
            "total_rain_mm": round1(rain_mm),
            "rain_expected": rain_mm >= 0.2,
        },
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn result_cache_returns_fresh_hits_and_skips_errors() {
        cache_put("test:ok".into(), Duration::from_secs(60), &json!({"status": "ok"}));
        assert_eq!(cache_get("test:ok"), Some(json!({"status": "ok"})));
        cache_put("test:err".into(), Duration::from_secs(60), &json!({"error": "down"}));
        assert_eq!(cache_get("test:err"), None);
        cache_put("test:old".into(), Duration::from_millis(0), &json!({"status": "ok"}));
        assert_eq!(cache_get("test:old"), None);
    }

    use super::*;

    #[test]
    fn only_public_addresses_are_allowed() {
        for public in ["93.184.216.34", "8.8.8.8", "2606:4700:4700::1111"] {
            assert!(is_public_ip(public.parse().unwrap()), "{public} should be allowed");
        }
        for internal in [
            "127.0.0.1", "10.1.2.3", "172.16.0.9", "192.168.4.20", "169.254.169.254", "0.0.0.0", "100.64.0.1",
            "224.0.0.1", "255.255.255.255", "::1", "fe80::1", "fc00::1", "::ffff:10.0.0.1", "::ffff:127.0.0.1", "2002:c0a8:0001::1",
        ] {
            assert!(!is_public_ip(internal.parse().unwrap()), "{internal} must be blocked");
        }
    }

    #[tokio::test]
    async fn unsafe_addresses_are_refused_before_any_request() {
        for bad in [
            "file:///etc/passwd",
            "ftp://example.com/file",
            "http://127.0.0.1/",
            "http://localhost/",
            "http://10.0.0.5/admin",
            "http://169.254.169.254/latest/meta-data/",
            "http://[::1]/",
            "http://user:secret@example.com/",
            "http://example.com:22/",
            "not a url",
        ] {
            assert!(vet_url(bad).await.is_err(), "{bad} must be refused");
        }
        assert!(vet_url("http://93.184.216.34/").await.is_ok());
    }

    #[test]
    fn pages_become_readable_text_without_scripts_or_markup() {
        let html = "<html><head><title>Race &amp; Results</title><style>p{color:red}</style></head>\
            <body><script>alert('x')</script><h1>Grand Prix</h1><p>Winner:&nbsp;<b>Alex</b> &#8211; 1:30.5</p>\
            <!-- hidden --><ul><li>One</li><li>Two</li></ul></body></html>";
        let text = html_to_text(html);
        assert!(text.contains("Grand Prix") && text.contains("Winner: Alex – 1:30.5") && text.contains("One\nTwo"));
        assert!(!text.contains("alert") && !text.contains("color:red") && !text.contains("hidden") && !text.contains('<'));
        assert_eq!(page_title(html).as_deref(), Some("Race & Results"));
    }

    #[test]
    fn long_pages_are_cut_off_and_marked() {
        let (short, cut_short) = truncate_chars("hello", 10);
        assert_eq!((short.as_str(), cut_short), ("hello", false));
        let (long, cut_long) = truncate_chars(&"a".repeat(50), 10);
        assert!(cut_long && long.chars().count() == 11);
    }

    #[test]
    fn duckduckgo_results_are_unwrapped_and_ads_skipped() {
        let html = r#"
          <a class="result__a" href="//duckduckgo.com/y.js?ad_domain=shop.example">Ad</a>
          <a class="result__a" href="//duckduckgo.com/l/?uddg=https%3A%2F%2Fwww.bbc.co.uk%2Fsport%2Fformula1&amp;rut=abc">F1 <b>news</b></a>
          <a class="result__snippet" href="x">Latest <b>race</b> report &amp; results</a>
          <a class="result__a" href="//duckduckgo.com/l/?uddg=https%3A%2F%2Fwww.formula1.com%2Fen%2Fresults&amp;rut=def">Results</a>"#;
        let hits = parse_duckduckgo(html);
        assert_eq!(hits.len(), 2);
        assert_eq!(hits[0].url, "https://www.bbc.co.uk/sport/formula1");
        assert_eq!(hits[0].title, "F1 news");
        assert_eq!(hits[0].snippet, "Latest race report & results");
        assert_eq!(hits[1].url, "https://www.formula1.com/en/results");
    }

    #[test]
    fn forecast_is_summarised_in_rider_friendly_units() {
        let forecast = json!({"properties": {"timeseries": [
            {"data": {"instant": {"details": {"air_temperature": 14.0, "wind_speed": 5.0, "wind_speed_of_gust": 10.0, "relative_humidity": 70.0}},
                      "next_1_hours": {"summary": {"symbol_code": "lightrain_day"}, "details": {"precipitation_amount": 0.6}}}},
            {"data": {"instant": {"details": {"air_temperature": 12.0, "wind_speed_of_gust": 14.0}},
                      "next_1_hours": {"details": {"precipitation_amount": 0.4}}}}
        ]}});
        let summary = summarize_forecast("Oslo, Norway", &forecast);
        assert_eq!(summary["current"]["wind_kmh"], 18.0);
        assert_eq!(summary["current"]["gust_kmh"], 36.0);
        assert_eq!(summary["current"]["conditions"], "lightrain");
        assert_eq!(summary["next_24_hours"]["temperature_min_c"], 12.0);
        assert_eq!(summary["next_24_hours"]["strongest_gust_kmh"], 50.4);
        assert_eq!(summary["next_24_hours"]["total_rain_mm"], 1.0);
        assert_eq!(summary["next_24_hours"]["rain_expected"], true);
    }

    #[test]
    fn place_search_results_are_cleaned_and_capped() {
        let reply = json!([
            {"lat": "37.80", "lon": "-122.40", "display_name": "1, Example Street, San Francisco, California, United States"},
            {"lat": "37.80", "lon": "-122.40", "display_name": "1, Example Street, San Francisco, California, United States"},
            {"lat": "north", "lon": "-122.40", "display_name": "Broken"},
            {"lat": "37.90", "lon": "-122.50", "display_name": "Alice's Restaurant, Skyline Boulevard, Woodside, California"},
        ]);
        let places = parse_places(&reply);
        assert_eq!(places.len(), 2, "duplicates and unreadable rows are dropped");
        assert_eq!(places[0].name, "1 Example Street");
        assert_eq!(places[0].detail, "San Francisco, California, United States");
        assert_eq!(places[1].name, "Alice's Restaurant");
        assert!(parse_places(&json!({"error": "x"})).is_empty());
    }

    #[test]
    fn a_road_route_is_read_as_latitude_first_points() {
        let reply = json!({"routes": [{"distance": 12345.0, "duration": 900.0, "geometry": {"coordinates": [[-122.4, 37.8], [-122.3, 37.7]]}}]});
        let route = parse_road_route(&reply).expect("route");
        assert_eq!(route.distance_km, 12.3);
        assert_eq!(route.minutes, 15.0);
        assert_eq!(route.points, vec![[37.8, -122.4], [37.7, -122.3]]);
        assert!(parse_road_route(&json!({"routes": []})).is_none());
        let long: Vec<[f64; 2]> = (0..10_000).map(|n| [-122.0 - f64::from(n) * 0.0001, 37.0]).collect();
        let route = parse_road_route(&json!({"routes": [{"distance": 1.0, "duration": 1.0, "geometry": {"coordinates": long}}]})).expect("route");
        assert!(route.points.len() <= 1_501);
        assert_eq!(route.points.last(), Some(&[37.0, -122.0 - 9_999.0 * 0.0001]), "the destination is kept");
    }

    #[test]
    fn reverse_geocoding_keeps_a_short_readable_place_name() {
        let found = json!({"display_name": "Avenue Gustave Eiffel, Quartier du Gros-Caillou, Paris, France"});
        assert_eq!(parse_reverse(&found).as_deref(), Some("Avenue Gustave Eiffel, Quartier du Gros-Caillou, Paris, France"));
        assert!(parse_reverse(&json!({"error": "Unable to geocode"})).is_none());
        assert!(parse_reverse(&json!({"display_name": "  "})).is_none());
    }

    #[test]
    fn landmark_search_results_are_read_from_openstreetmap() {
        let found = json!([{"lat": "48.8583701", "lon": "2.2944813", "display_name": "Tour Eiffel, Paris, France"}]);
        assert_eq!(parse_nominatim_search(&found), Some(("Tour Eiffel, Paris, France".to_owned(), 48.8583701, 2.2944813)));
        assert!(parse_nominatim_search(&json!([])).is_none());
        assert!(parse_nominatim_search(&json!([{"lat": "x", "lon": "y"}])).is_none());
    }

    #[test]
    fn an_empty_forecast_is_reported_not_guessed() {
        assert!(summarize_forecast("x", &json!({})).get("error").is_some());
    }

    // --- Pinned, pooled connections -------------------------------------
    //
    // These run against small servers on loopback. Loopback is exactly what
    // `vet_url` refuses, so the tests pass a vetter that maps made-up `.test`
    // names to loopback (the "vetted" address) and sends every other address
    // to the real `vet_url`. A `.test` name never resolves through DNS, so a
    // request that reaches the server at all went to the pinned address.

    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    /// Serve `response` to every request, keeping connections open; returns
    /// the number of connections accepted so far.
    fn serve(listener: tokio::net::TcpListener, response: String) -> Arc<AtomicUsize> {
        let accepted = Arc::new(AtomicUsize::new(0));
        let counter = accepted.clone();
        tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                counter.fetch_add(1, Ordering::SeqCst);
                let response = response.clone();
                tokio::spawn(async move {
                    let mut seen = Vec::new();
                    let mut buffer = [0u8; 4096];
                    while let Ok(read) = socket.read(&mut buffer).await {
                        if read == 0 {
                            break;
                        }
                        seen.extend_from_slice(&buffer[..read]);
                        while let Some(end) = seen.windows(4).position(|w| w == b"\r\n\r\n") {
                            seen.drain(..end + 4);
                            if socket.write_all(response.as_bytes()).await.is_err() {
                                return;
                            }
                        }
                    }
                });
            }
        });
        accepted
    }

    fn ok_response(body: &str) -> String {
        format!("HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: {}\r\n\r\n{body}", body.len())
    }

    /// A vetter that pins `.test` names to `*pin` and vets everything else for real.
    fn test_vetter(
        pin: Arc<Mutex<IpAddr>>,
    ) -> impl Fn(String) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<Vetted, String>> + Send>> {
        move |raw: String| {
            let pin = *pin.lock().unwrap();
            Box::pin(async move {
                let url = Url::parse(&raw).map_err(|_| "bad".to_owned())?;
                if url.host_str().is_some_and(|host| host.ends_with(".test")) {
                    return Ok(Vetted { url, addrs: vec![SocketAddr::new(pin, 0)] });
                }
                vet_url(&raw).await
            })
        }
    }

    const BUDGET: Duration = Duration::from_secs(5);

    #[tokio::test]
    async fn a_pinned_client_is_reused_and_still_goes_only_to_the_vetted_address() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let accepted = serve(listener, ok_response("ok"));
        let vet = test_vetter(Arc::new(Mutex::new(IpAddr::V4(Ipv4Addr::LOCALHOST))));
        let url = format!("http://reuse.test:{port}/");
        for _ in 0..3 {
            let page = fetch_with(&url, "text/plain", BUDGET, &vet).await.expect("pinned fetch");
            assert_eq!(page.body, b"ok");
        }
        assert_eq!(accepted.load(Ordering::SeqCst), 1, "three requests share one kept-alive connection");
    }

    #[tokio::test]
    async fn when_the_vetted_address_changes_a_new_client_is_pinned_to_it() {
        let v4 = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = v4.local_addr().unwrap().port();
        let Ok(v6) = tokio::net::TcpListener::bind(("::1", port)).await else {
            eprintln!("no IPv6 loopback on this machine; skipping");
            return;
        };
        let old_server = serve(v4, ok_response("old"));
        let new_server = serve(v6, ok_response("new"));
        let pin = Arc::new(Mutex::new(IpAddr::V4(Ipv4Addr::LOCALHOST)));
        let vet = test_vetter(pin.clone());
        let url = format!("http://moved.test:{port}/");
        assert_eq!(fetch_with(&url, "text/plain", BUDGET, &vet).await.unwrap().body, b"old");
        // DNS now gives a different (vetted) address: the warm connection to
        // the old one must not be used.
        *pin.lock().unwrap() = "::1".parse().unwrap();
        assert_eq!(fetch_with(&url, "text/plain", BUDGET, &vet).await.unwrap().body, b"new");
        assert_eq!(fetch_with(&url, "text/plain", BUDGET, &vet).await.unwrap().body, b"new");
        assert_eq!(old_server.load(Ordering::SeqCst), 1);
        assert_eq!(new_server.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn every_redirect_hop_is_vetted_before_it_is_requested() {
        let target = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let target_port = target.local_addr().unwrap().port();
        let target_hits = serve(target, ok_response("internal"));
        for location in [
            format!("http://127.0.0.1:{target_port}/"),
            format!("http://localhost:{target_port}/"),
            "http://169.254.169.254/latest/meta-data/".to_owned(),
            "http://[::1]/".to_owned(),
            "file:///etc/passwd".to_owned(),
        ] {
            let redirector = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let port = redirector.local_addr().unwrap().port();
            serve(redirector, format!("HTTP/1.1 302 Found\r\nLocation: {location}\r\nContent-Length: 0\r\n\r\n"));
            let vet = test_vetter(Arc::new(Mutex::new(IpAddr::V4(Ipv4Addr::LOCALHOST))));
            let result = fetch_with(&format!("http://redirect.test:{port}/"), "text/plain", BUDGET, &vet).await;
            assert!(result.is_err(), "a redirect to {location} must be refused");
        }
        assert_eq!(target_hits.load(Ordering::SeqCst), 0, "no redirect reached the internal server");

        // The same redirect to an address the vetter accepts is followed, so
        // the refusals above come from vetting each hop.
        let redirector = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = redirector.local_addr().unwrap().port();
        serve(redirector, format!("HTTP/1.1 302 Found\r\nLocation: http://allowed.test:{target_port}/\r\nContent-Length: 0\r\n\r\n"));
        let vet = test_vetter(Arc::new(Mutex::new(IpAddr::V4(Ipv4Addr::LOCALHOST))));
        let page = fetch_with(&format!("http://redirect.test:{port}/"), "text/plain", BUDGET, &vet).await.expect("vetted hop is followed");
        assert_eq!((page.body.as_slice(), page.url.host_str()), (&b"internal"[..], Some("allowed.test")));
    }

    #[tokio::test]
    async fn private_addresses_are_refused_by_the_real_fetch_without_connecting() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let hits = serve(listener, ok_response("internal"));
        for url in [format!("http://127.0.0.1:{port}/"), format!("http://localhost:{port}/"), "http://localhost/".to_owned()] {
            assert!(fetch(&url, "text/plain", BUDGET).await.is_err(), "{url} must be refused");
        }
        assert_eq!(hits.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn pooled_clients_are_only_ever_pinned_to_vetted_addresses() {
        let url = Url::parse("https://pool-key.test/").unwrap();
        let first: SocketAddr = "93.184.216.34:443".parse().unwrap();
        let second: SocketAddr = "93.184.216.35:443".parse().unwrap();
        let (_, pinned) = pinned_client(&Vetted { url: url.clone(), addrs: vec![first] }).unwrap();
        assert_eq!(pinned, first.ip());
        // DNS rotated: the warm client for an address in the answer is reused.
        let (_, pinned) = pinned_client(&Vetted { url: url.clone(), addrs: vec![second, first] }).unwrap();
        assert_eq!(pinned, first.ip());
        // The old address is gone from the answer: never use its client.
        let (_, pinned) = pinned_client(&Vetted { url: url.clone(), addrs: vec![second] }).unwrap();
        assert_eq!(pinned, second.ip());
        // Same address, other host: separate clients.
        let other = Url::parse("https://other-host.test/").unwrap();
        pinned_client(&Vetted { url: other, addrs: vec![first] }).unwrap();
        assert!(PINNED.lock().unwrap().contains_key(&("other-host.test".to_owned(), first.ip())));
        assert!(PINNED.lock().unwrap().len() <= MAX_PINNED_CLIENTS);
    }

    #[tokio::test]
    async fn a_silent_server_gives_up_within_the_budget() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            let mut held = Vec::new();
            while let Ok((socket, _)) = listener.accept().await {
                held.push(socket); // accept, never answer
            }
        });
        let vet = test_vetter(Arc::new(Mutex::new(IpAddr::V4(Ipv4Addr::LOCALHOST))));
        let started = std::time::Instant::now();
        let result = fetch_with(&format!("http://silent.test:{port}/"), "text/plain", Duration::from_millis(300), &vet).await;
        assert!(result.is_err());
        assert!(started.elapsed() < Duration::from_secs(2), "took {:?}", started.elapsed());
    }

    #[tokio::test]
    async fn gzip_bodies_are_decoded_and_capped() {
        use std::io::Write;
        let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        encoder.write_all("hello rider ".repeat(10_000).as_bytes()).unwrap();
        let compressed = encoder.finish().unwrap();
        assert_eq!(gunzip_capped(&compressed, usize::MAX).len(), 120_000);
        assert_eq!(gunzip_capped(&compressed, 1_000).len(), 1_000, "output is capped");
        let partial = gunzip_capped(&compressed[..compressed.len() / 2], usize::MAX);
        assert!(partial.starts_with(b"hello rider"), "a cut-off stream keeps what decoded");
        assert!(gunzip_capped(b"not gzip", usize::MAX).is_empty());

        // And end to end through fetch.
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let head = format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Encoding: gzip\r\nContent-Length: {}\r\n\r\n", compressed.len());
        let mut response = head.into_bytes();
        response.extend_from_slice(&compressed);
        tokio::spawn(async move {
            if let Ok((mut socket, _)) = listener.accept().await {
                let mut buffer = [0u8; 4096];
                let _ = socket.read(&mut buffer).await;
                let _ = socket.write_all(&response).await;
            }
        });
        let vet = test_vetter(Arc::new(Mutex::new(IpAddr::V4(Ipv4Addr::LOCALHOST))));
        let page = fetch_with(&format!("http://gzip.test:{port}/"), "application/json", BUDGET, &vet).await.unwrap();
        assert_eq!(page.body.len(), 120_000);
    }

    // --- Search hedging, in-flight sharing and geocode caching ------------

    #[tokio::test]
    async fn search_hedging_prefers_the_main_search_and_falls_back_when_it_is_slow_or_empty() {
        let hedge = Duration::from_millis(30);
        let fallback_ran = Arc::new(AtomicUsize::new(0));
        let ran = fallback_ran.clone();
        let fast = hedged(async { Ok(vec![1]) }, async move { ran.fetch_add(1, Ordering::SeqCst); Ok(vec![2]) }, hedge).await;
        assert_eq!(fast, (Source::Main, Ok(vec![1])));
        assert_eq!(fallback_ran.load(Ordering::SeqCst), 0, "a quick main search doesn't touch the fallback");

        let slow_main = async {
            tokio::time::sleep(Duration::from_millis(500)).await;
            Ok(vec![1])
        };
        let started = std::time::Instant::now();
        assert_eq!(hedged(slow_main, async { Ok(vec![2]) }, hedge).await, (Source::Fallback, Ok(vec![2])));
        assert!(started.elapsed() < Duration::from_millis(400), "the fallback answered without waiting for the slow main search");

        assert_eq!(hedged(async { Ok(Vec::<i32>::new()) }, async { Ok(vec![2]) }, hedge).await, (Source::Fallback, Ok(vec![2])));
        assert_eq!(hedged(async { Err::<Vec<i32>, _>("down".to_owned()) }, async { Ok(vec![2]) }, hedge).await, (Source::Fallback, Ok(vec![2])));

        // Slow main still wins if the fallback finds nothing.
        let slow_main = async {
            tokio::time::sleep(Duration::from_millis(80)).await;
            Ok(vec![1])
        };
        assert_eq!(hedged(slow_main, async { Ok(Vec::new()) }, hedge).await, (Source::Main, Ok(vec![1])));
    }

    #[tokio::test]
    async fn the_same_lookup_asked_twice_at_once_runs_once() {
        static RUNS: AtomicUsize = AtomicUsize::new(0);
        let lookup = || async {
            RUNS.fetch_add(1, Ordering::SeqCst);
            tokio::time::sleep(Duration::from_millis(50)).await;
            json!({"status": "ok"})
        };
        let key = "test:shared".to_owned();
        let (a, b) = tokio::join!(
            cached_lookup(key.clone(), Duration::from_secs(60), always, lookup()),
            cached_lookup(key.clone(), Duration::from_secs(60), always, lookup())
        );
        assert_eq!((a, b), (json!({"status": "ok"}), json!({"status": "ok"})));
        assert_eq!(RUNS.load(Ordering::SeqCst), 1);
        assert_eq!(cached_lookup(key, Duration::from_secs(60), always, lookup()).await, json!({"status": "ok"}));
        assert_eq!(RUNS.load(Ordering::SeqCst), 1, "then served from the cache");
        assert!(!IN_FLIGHT.lock().unwrap().contains_key("test:shared"));
    }

    #[tokio::test]
    async fn a_cancelled_lookup_still_finishes_and_fills_the_cache() {
        let key = "test:cancelled".to_owned();
        let first = cached_lookup(key.clone(), Duration::from_secs(60), always, async {
            tokio::time::sleep(Duration::from_millis(50)).await;
            json!({"status": "done"})
        });
        // The caller gives up (as when Vapi cancels a request)...
        assert!(tokio::time::timeout(Duration::from_millis(5), first).await.is_err());
        tokio::time::sleep(Duration::from_millis(150)).await;
        // ...and the re-sent request is answered from the cache.
        assert_eq!(cache_get(&key), Some(json!({"status": "done"})));
    }

    #[tokio::test]
    async fn geocoding_answers_are_cached_including_known_misses() {
        cache_put("geocode:test town".into(), GEOCODE_TTL, &json!({"name": "Test Town", "latitude": 37.5, "longitude": -122.3}));
        assert_eq!(geocode("Test Town").await, Ok(("Test Town".to_owned(), 37.5, -122.3)));
        cache_put("geocode:nowhere at all".into(), GEOCODE_MISS_TTL, &json!({"not_found": true}));
        assert!(geocode(" Nowhere At All ").await.is_err());
        let reply = json!({"results": [{"name": "Half Moon Bay", "admin1": "California", "country": "United States", "latitude": 37.46, "longitude": -122.43}]});
        assert_eq!(parse_open_meteo_place(&reply), Some(("Half Moon Bay, California, United States".to_owned(), 37.46, -122.43)));
        assert_eq!(parse_open_meteo_place(&json!({"generationtime_ms": 0.1})), None);
    }
}
