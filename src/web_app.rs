//! The Marie web app: a mobile voice demo riders install from Chrome to
//! their home screen. It runs entirely on this server (same origin as the
//! API), so it needs no keys of its own: it signs the rider in, opens a voice
//! session, and starts the Vapi call with the public key the server returns.
//!
//! Served at `/marie/`. The Vapi web SDK is vendored (pinned @vapi-ai/web
//! 2.7.1, MIT) rather than loaded from a CDN.
//!
//! `/marie/garage` is the Garage page: a 3D motorcycle whose parts carry the
//! rider's maintenance and repair log (see `garage.rs`).

use std::sync::LazyLock;

const PAGE: &str = include_str!("web/marie.html");
const GARAGE_PAGE: &str = include_str!("web/garage.html");
const RIDE_PAGE: &str = include_str!("web/ride.html");
// The call itself, shared by the Marie page and the hidden call page.
const CALL_CORE_JS: &str = include_str!("web/call-core.js");
// The hidden page the Ride page frames so the rider can talk to Marie while navigating.
const CALL_PAGE: &str = include_str!("web/call.html");
const PRIVACY_PAGE: &str = include_str!("web/privacy.html");
const COMMUNITY_PAGE: &str = include_str!("web/community.html");
// Shared by the pages: navigation bar, helpers, styles.
const APP_JS: &str = include_str!("web/app.js");
const APP_CSS: &str = include_str!("web/app.css");
// Turn-by-turn navigation logic for the Ride page.
const NAV_JS: &str = include_str!("web/nav.js");
const EMBEDS_JS: &str = include_str!("web/embeds.js");
// Leaflet 1.9.4 (BSD-2-Clause), vendored: the map on the Ride and Community pages.
const LEAFLET_JS: &str = include_str!("web/vendor/leaflet-1.9.4.js");
const LEAFLET_CSS: &str = include_str!("web/vendor/leaflet-1.9.4.css");
// three.js 0.169.0 (MIT), vendored like the Vapi SDK.
const THREE_JS: &str = include_str!("web/vendor/three-0.169.0.module.min.js");
const MANIFEST: &str = include_str!("web/marie.webmanifest");
const SERVICE_WORKER: &str = include_str!("web/marie-sw.js");
// Design tokens (colours, type, spacing; dark and light) and the two typefaces, both under the
// SIL Open Font License (texts beside the files). Served from here because `font-src` is 'self'.
const TOKENS_CSS: &str = include_str!("web/tokens.css");
const FONT_BODY: &[u8] = include_bytes!("web/vendor/fonts/manrope-400-700.woff2");
const FONT_HEAD_600: &[u8] = include_bytes!("web/vendor/fonts/barlowsemicondensed-600.woff2");
const FONT_HEAD_700: &[u8] = include_bytes!("web/vendor/fonts/barlowsemicondensed-700.woff2");
const VAPI_SDK: &str = include_str!("web/vendor/vapi-web-2.7.1.js");
// The Android app (a thin wrapper around these pages), for installing on a
// phone directly. The same build is what goes to Google Play.
const ANDROID_APP: &[u8] = include_bytes!("web/download/surface.apk");
const ICON_192: &[u8] = include_bytes!("web/marie-icon-192.png");
const ICON_512: &[u8] = include_bytes!("web/marie-icon-512.png");

/// The Android app's package name (`mobile/android-play`).
const ANDROID_PACKAGE: &str = "com.cloudsurf.surface";
/// SHA-256 fingerprint of the key the Android app is uploaded with. It is a
/// public value (it is printed in every signed app), not a secret.
const ANDROID_UPLOAD_KEY: &str = "95:7F:9E:A9:76:DD:75:BF:33:23:9C:D3:3B:FE:A1:CF:37:6D:44:81:52:30:24:9A:47:49:45:02:F3:23:BE:53";

/// `/.well-known/assetlinks.json`: tells Android that the Surface app may
/// show this site full screen, with no browser bar. It lists the signing
/// keys that count as "the Surface app": the upload key above, plus any in
/// `ANDROID_CERT_FINGERPRINTS` (comma-separated). Google Play re-signs apps
/// with its own key, so that key's fingerprint, shown in the Play Console
/// under App integrity, has to be added there once the app is on Play.
static ASSET_LINKS: LazyLock<String> = LazyLock::new(|| asset_links(&std::env::var("ANDROID_CERT_FINGERPRINTS").unwrap_or_default()));

fn asset_links(extra: &str) -> String {
    let mut fingerprints = vec![ANDROID_UPLOAD_KEY.to_owned()];
    for fingerprint in extra.split(',').map(|text| text.trim().to_uppercase()) {
        // 32 bytes as colon-separated hex; anything else is ignored.
        let well_formed = fingerprint.len() == 95 && fingerprint.split(':').count() == 32 && fingerprint.split(':').all(|pair| pair.len() == 2 && pair.bytes().all(|byte| byte.is_ascii_hexdigit()));
        if well_formed && !fingerprints.contains(&fingerprint) {
            fingerprints.push(fingerprint);
        }
    }
    serde_json::json!([{
        "relation": ["delegate_permission/common.handle_all_urls"],
        "target": {"namespace": "android_app", "package_name": ANDROID_PACKAGE, "sha256_cert_fingerprints": fingerprints}
    }])
    .to_string()
}

/// A static response: content type, cache policy, body.
pub struct Asset {
    pub content_type: &'static str,
    pub cache_control: &'static str,
    pub body: &'static [u8],
    /// A complete `Content-Security-Policy` header line for pages; empty for
    /// scripts, styles and images.
    pub content_security_policy: &'static str,
    /// True only for `/marie/call`, which a page of this site may frame; every
    /// other response says `X-Frame-Options: DENY`.
    pub frameable: bool,
}

/// The base64 SHA-256 of a page's one inline `<script type="module">`, which
/// is the form a Content-Security-Policy uses to allow exactly that script.
fn inline_script_hash(page: &str) -> String {
    use base64::Engine;
    use sha2::{Digest, Sha256};
    let open = "<script type=\"module\">";
    let script = page.find(open).and_then(|start| {
        let rest = &page[start + open.len()..];
        rest.find("</script>").map(|end| &rest[..end])
    });
    base64::engine::general_purpose::STANDARD.encode(Sha256::digest(script.unwrap_or("").as_bytes()))
}

/// What a page may load and where it may connect. Only the page's own inline
/// script (by hash) and files from this server run; nothing may frame the
/// page; forms and plugins are off. Injected markup therefore can't run
/// script or send data to another site.
///
/// `voice` adds what a call with Marie needs (Vapi and its audio provider,
/// Daily). That page's policy is **report-only**, deliberately. It was
/// enforced once (2026-12-02) and broke every call: Daily downloads its call
/// code and runs it with `eval`, which an enforced policy refuses unless
/// `'unsafe-eval'` is allowed. The Mac app's web view had sent no violation
/// reports beforehand, so "no reports" is not evidence that a policy is safe
/// to enforce. Do not enforce this policy again without a real call, on each
/// client, with the exact policy under test.
fn page_policy(page: &str, voice: bool) -> String {
    policy(page, voice, "'none'", "")
}

/// `ancestors` is who may frame the page; `frame_src` is extra `frame-src` for pages that frame our own.
fn policy(page: &str, voice: bool, ancestors: &str, frame_src: &str) -> String {
    let hash = inline_script_hash(page);
    let (name, script_extra, connect_extra, more) = if voice {
        (
            "Content-Security-Policy-Report-Only",
            " https://c.daily.co 'wasm-unsafe-eval' 'unsafe-eval'",
            " https://api.vapi.ai https://*.vapi.ai wss://*.vapi.ai https://*.daily.co wss://*.daily.co https://*.wss.daily.co wss://*.wss.daily.co",
            " media-src 'self' blob:; worker-src 'self' blob:; frame-src https://*.daily.co; report-uri /api/csp-report;",
        )
    } else {
        // `media-src blob:` lets the Garage read frames from a video the rider picks;
        // the video never leaves the page.
        ("Content-Security-Policy", "", "", " media-src 'self' blob:; worker-src 'self';")
    };
    format!(
        "{name}: default-src 'self'; script-src 'self' 'sha256-{hash}'{script_extra}; style-src 'self' 'unsafe-inline'; \
         img-src 'self' data: blob: https://tile.openstreetmap.org; connect-src 'self'{connect_extra}; font-src 'self';{more} \
         {frame_src}object-src 'none'; base-uri 'none'; form-action 'self'; frame-ancestors {ancestors}\r\n"
    )
}

static MARIE_POLICY: LazyLock<String> = LazyLock::new(|| page_policy(PAGE, true));
static GARAGE_POLICY: LazyLock<String> = LazyLock::new(|| page_policy(GARAGE_PAGE, false));
// The Ride page frames `/marie/call` (its own origin) when the rider asks for Marie; no other frames.
static RIDE_POLICY: LazyLock<String> = LazyLock::new(|| policy(RIDE_PAGE, false, "'none'", "frame-src 'self'; "));
// The call page keeps Marie's report-only voice policy (Daily needs `eval`; see `page_policy`) and adds
// an ENFORCED header that lets pages of this origin, and nothing else, frame it.
static CALL_POLICY: LazyLock<String> = LazyLock::new(|| {
    format!("Content-Security-Policy: frame-ancestors 'self'\r\n{}", policy(CALL_PAGE, true, "'self'", ""))
});
// Community may show a shared video or post in a frame from that platform's own embed address, and
// nowhere else. The list matches `EMBED_HOSTS` in `web/embeds.js` (a test checks it). A frame only
// appears after the rider taps, and outside script never runs in the page itself.
const COMMUNITY_FRAMES: &str = "frame-src https://www.youtube-nocookie.com https://www.tiktok.com https://platform.twitter.com; ";
static COMMUNITY_POLICY: LazyLock<String> = LazyLock::new(|| policy(COMMUNITY_PAGE, false, "'none'", COMMUNITY_FRAMES));

/// Changes whenever a page, its script or its policy changes. An open page compares it with the
/// one it started with and reloads itself after a deploy (`reloadIfStale` in `app.js`): a window
/// left open keeps its old code AND its old policy header, which is how a call broke on 2026-12-07
/// in a page loaded on 2026-12-02.
static BUILD_ID: LazyLock<String> = LazyLock::new(|| {
    use base64::Engine;
    use sha2::{Digest, Sha256};
    let mut hash = Sha256::new();
    for part in [PAGE, GARAGE_PAGE, RIDE_PAGE, CALL_PAGE, COMMUNITY_PAGE, APP_JS, CALL_CORE_JS, NAV_JS, EMBEDS_JS, SERVICE_WORKER, TOKENS_CSS, APP_CSS] {
        hash.update(part.as_bytes());
    }
    for policy in [&MARIE_POLICY, &GARAGE_POLICY, &RIDE_POLICY, &CALL_POLICY, &COMMUNITY_POLICY] {
        hash.update(policy.as_bytes());
    }
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(&hash.finalize()[..12])
});

/// The asset for a request line such as `GET /marie/ HTTP/1.1`, if it is one.
pub fn asset(request_line: &str) -> Option<Asset> {
    let mut parts = request_line.split_whitespace();
    if parts.next()? != "GET" {
        return None;
    }
    let path = parts.next()?.split(['?', '#']).next().unwrap_or("");
    let content_security_policy: &'static str = match path {
        "/marie" | "/marie/" | "/marie/index.html" => MARIE_POLICY.as_str(),
        "/marie/garage" | "/marie/garage/" => GARAGE_POLICY.as_str(),
        "/marie/ride" | "/marie/ride/" => RIDE_POLICY.as_str(),
        "/marie/community" | "/marie/community/" => COMMUNITY_POLICY.as_str(),
        "/marie/call" | "/marie/call/" => CALL_POLICY.as_str(),
        _ => "",
    };
    let (content_type, cache_control, body): (&str, &str, &[u8]) = match path {
        "/marie" | "/marie/" | "/marie/index.html" => ("text/html; charset=utf-8", "no-cache", PAGE.as_bytes()),
        "/marie/garage" | "/marie/garage/" => ("text/html; charset=utf-8", "no-cache", GARAGE_PAGE.as_bytes()),
        "/marie/ride" | "/marie/ride/" => ("text/html; charset=utf-8", "no-cache", RIDE_PAGE.as_bytes()),
        "/marie/call" | "/marie/call/" => ("text/html; charset=utf-8", "no-cache", CALL_PAGE.as_bytes()),
        "/marie/privacy" | "/marie/privacy/" => ("text/html; charset=utf-8", "no-cache", PRIVACY_PAGE.as_bytes()),
        "/.well-known/assetlinks.json" => ("application/json", "public, max-age=3600", ASSET_LINKS.as_bytes()),
        "/marie/community" | "/marie/community/" => ("text/html; charset=utf-8", "no-cache", COMMUNITY_PAGE.as_bytes()),
        "/marie/app.js" => ("text/javascript; charset=utf-8", "no-cache", APP_JS.as_bytes()),
        "/marie/call-core.js" => ("text/javascript; charset=utf-8", "no-cache", CALL_CORE_JS.as_bytes()),
        "/marie/nav.js" => ("text/javascript; charset=utf-8", "no-cache", NAV_JS.as_bytes()),
        "/marie/embeds.js" => ("text/javascript; charset=utf-8", "no-cache", EMBEDS_JS.as_bytes()),
        "/marie/app.css" => ("text/css; charset=utf-8", "no-cache", APP_CSS.as_bytes()),
        "/marie/leaflet.js" => ("text/javascript; charset=utf-8", "public, max-age=86400", LEAFLET_JS.as_bytes()),
        "/marie/leaflet.css" => ("text/css; charset=utf-8", "public, max-age=86400", LEAFLET_CSS.as_bytes()),
        "/marie/three.js" => ("text/javascript; charset=utf-8", "public, max-age=86400", THREE_JS.as_bytes()),
        "/marie/manifest.webmanifest" => ("application/manifest+json", "no-cache", MANIFEST.as_bytes()),
        "/marie/version" => ("text/plain; charset=utf-8", "no-store", BUILD_ID.as_bytes()),
        "/marie/tokens.css" => ("text/css; charset=utf-8", "no-cache", TOKENS_CSS.as_bytes()),
        "/marie/fonts/manrope.woff2" => ("font/woff2", "public, max-age=604800", FONT_BODY),
        "/marie/fonts/barlow-semi-condensed-600.woff2" => ("font/woff2", "public, max-age=604800", FONT_HEAD_600),
        "/marie/fonts/barlow-semi-condensed-700.woff2" => ("font/woff2", "public, max-age=604800", FONT_HEAD_700),
        "/marie/sw.js" => ("text/javascript; charset=utf-8", "no-cache", SERVICE_WORKER.as_bytes()),
        "/marie/vapi.js" => ("text/javascript; charset=utf-8", "public, max-age=86400", VAPI_SDK.as_bytes()),
        "/download/surface.apk" => ("application/vnd.android.package-archive", "no-cache", ANDROID_APP),
        "/marie/icon-192.png" => ("image/png", "public, max-age=86400", ICON_192),
        "/marie/icon-512.png" => ("image/png", "public, max-age=86400", ICON_512),
        _ => return None,
    };
    let frameable = matches!(path, "/marie/call" | "/marie/call/");
    Some(Asset { content_type, cache_control, body, content_security_policy, frameable })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn serves_the_app_and_its_files() {
        let page = asset("GET /marie/ HTTP/1.1").expect("page");
        assert!(page.content_type.starts_with("text/html"));
        assert!(std::str::from_utf8(page.body).unwrap().contains("from \"/marie/call-core.js\""));
        assert_eq!(asset("GET /marie HTTP/1.1").unwrap().content_type, "text/html; charset=utf-8");
        assert_eq!(asset("GET /marie/icon-512.png HTTP/1.1").unwrap().body[..4], [0x89, b'P', b'N', b'G']);
        assert!(asset("GET /marie/manifest.webmanifest?v=2 HTTP/1.1").is_some());
        for (path, marker) in [("/marie/ride", "Ride · Surface"), ("/marie/community", "Community · Surface")] {
            let page = asset(&format!("GET {path} HTTP/1.1")).expect(path);
            let html = std::str::from_utf8(page.body).unwrap();
            assert!(html.contains(marker) && html.contains("from \"/marie/app.js\""), "{path}");
        }
        assert!(asset("GET /marie/app.css HTTP/1.1").unwrap().content_type.starts_with("text/css"));
        assert!(std::str::from_utf8(asset("GET /marie/leaflet.js HTTP/1.1").unwrap().body).unwrap().contains("Leaflet 1.9.4"));
        let garage = asset("GET /marie/garage HTTP/1.1").expect("garage page");
        assert!(std::str::from_utf8(garage.body).unwrap().contains("import(\"/marie/three.js\")"));
        // The rider's own 360° view is made from a video they pick, not photos.
        assert!(std::str::from_utf8(garage.body).unwrap().contains("id=\"videoFile\" accept=\"video/*\""));
        assert!(asset("GET /marie/three.js HTTP/1.1").unwrap().content_type.starts_with("text/javascript"));
    }

    #[test]
    fn pages_carry_a_policy_that_allows_only_their_own_script() {
        use base64::Engine;
        use sha2::{Digest, Sha256};
        for path in ["/marie/ride", "/marie/garage", "/marie/community"] {
            let page = asset(&format!("GET {path} HTTP/1.1")).unwrap();
            let policy = page.content_security_policy;
            assert!(policy.starts_with("Content-Security-Policy: ") && policy.ends_with("\r\n"), "{path}");
            for needed in ["default-src 'self'", "object-src 'none'", "frame-ancestors 'none'", "base-uri 'none'"] {
                assert!(policy.contains(needed), "{path} policy lacks {needed}");
            }
            // The Garage reads frames from a video the rider picks, as a blob.
            assert!(policy.contains("media-src 'self' blob:"), "{path}");
            assert!(!policy.contains("'unsafe-inline'; img") || policy.contains("style-src 'self' 'unsafe-inline'"));
            assert!(!policy.split("script-src").nth(1).unwrap().split(';').next().unwrap().contains("unsafe"), "{path}: scripts must not allow unsafe sources");
            // The hash in the policy is the hash of the script actually in the page.
            let html = std::str::from_utf8(page.body).unwrap();
            let script = html.split("<script type=\"module\">").nth(1).unwrap().split("</script>").next().unwrap();
            let hash = base64::engine::general_purpose::STANDARD.encode(Sha256::digest(script.as_bytes()));
            assert!(policy.contains(&format!("'sha256-{hash}'")), "{path}");
            assert_eq!(html.matches("<script").count(), 1, "{path} must have exactly one script block for the hash to cover it");
        }
        let marie = asset("GET /marie/ HTTP/1.1").unwrap().content_security_policy;
        // Report-only on purpose: enforcing it stops Marie's calls (see `page_policy`).
        assert!(marie.starts_with("Content-Security-Policy-Report-Only: ") && marie.contains("https://api.vapi.ai") && marie.contains("report-uri /api/csp-report"));
        assert_eq!(asset("GET /marie/app.js HTTP/1.1").unwrap().content_security_policy, "");
    }

    /// The hash of a page's one inline module script, as a policy names it.
    fn script_hash(html: &str) -> String {
        use base64::Engine;
        use sha2::{Digest, Sha256};
        let script = html.split("<script type=\"module\">").nth(1).unwrap().split("</script>").next().unwrap();
        base64::engine::general_purpose::STANDARD.encode(Sha256::digest(script.as_bytes()))
    }

    #[test]
    fn only_the_call_page_may_be_framed_and_only_by_this_site() {
        let call = asset("GET /marie/call HTTP/1.1").expect("call page");
        assert!(call.frameable);
        // Enforced framing rule, plus Marie's report-only voice policy (Daily needs eval, so it can't be enforced).
        assert!(call.content_security_policy.starts_with("Content-Security-Policy: frame-ancestors 'self'\r\n"));
        assert!(call.content_security_policy.contains("Content-Security-Policy-Report-Only: ") && call.content_security_policy.contains("https://api.vapi.ai"));
        assert!(!call.content_security_policy.contains("frame-ancestors 'none'"));
        let html = std::str::from_utf8(call.body).unwrap();
        assert!(call.content_security_policy.contains(&format!("'sha256-{}'", script_hash(html))));
        assert_eq!(html.matches("<script").count(), 1);
        // Only Community may frame another site, and only the embed hosts `embeds.js` can produce.
        let community = asset("GET /marie/community HTTP/1.1").unwrap().content_security_policy;
        assert!(community.starts_with("Content-Security-Policy: ") && community.contains(COMMUNITY_FRAMES));
        for host in ["www.youtube-nocookie.com", "www.tiktok.com", "platform.twitter.com"] {
            assert!(EMBEDS_JS.contains(&format!("\"{host}\"")) && COMMUNITY_FRAMES.contains(&format!("https://{host}")), "{host}");
        }
        assert_eq!(COMMUNITY_FRAMES.matches("https://").count(), 3);
        for path in ["/marie/garage", "/marie/"] {
            assert!(!asset(&format!("GET {path} HTTP/1.1")).unwrap().content_security_policy.contains("youtube"), "{path}");
        }
        assert!(asset("GET /marie/embeds.js HTTP/1.1").is_some());
        // Open pages ask for the build id to notice a deploy; it must never be cached.
        let version = asset("GET /marie/version HTTP/1.1").unwrap();
        assert_eq!(version.cache_control, "no-store");
        assert!(version.body.len() >= 16 && version.content_security_policy.is_empty());
        // The service worker keeps no copy of a page: a cached page would come back with its old policy header.
        assert!(!SERVICE_WORKER.contains("\"/marie/\","));
        assert!(SERVICE_WORKER.contains("event.request.mode === \"navigate\""));
        assert!(APP_JS.contains("/marie/version"));
        // Every other asset, page or file, stays unframeable.
        for path in ["/marie/", "/marie/ride", "/marie/garage", "/marie/community", "/marie/privacy", "/marie/app.js", "/marie/call-core.js", "/marie/nav.js", "/marie/vapi.js", "/marie/app.css", "/marie/tokens.css", "/marie/fonts/manrope.woff2", "/marie/fonts/barlow-semi-condensed-600.woff2", "/marie/fonts/barlow-semi-condensed-700.woff2", "/marie/sw.js", "/marie/icon-192.png", "/.well-known/assetlinks.json"] {
            let other = asset(&format!("GET {path} HTTP/1.1")).expect(path);
            assert!(!other.frameable, "{path}");
            assert!(!other.content_security_policy.contains("frame-ancestors 'self'"), "{path}");
        }
        assert!(crate::http_guard::SECURITY_HEADERS.contains("X-Frame-Options: DENY"));
        assert!(crate::http_guard::FRAMEABLE_SECURITY_HEADERS.contains("X-Frame-Options: SAMEORIGIN") && !crate::http_guard::FRAMEABLE_SECURITY_HEADERS.contains("DENY"));
        assert_eq!(crate::http_guard::SECURITY_HEADERS.replace("DENY", "SAMEORIGIN"), crate::http_guard::FRAMEABLE_SECURITY_HEADERS.as_str());
    }

    #[test]
    fn the_ride_page_may_frame_only_its_own_site_and_still_allows_no_unsafe_script() {
        let ride = asset("GET /marie/ride HTTP/1.1").unwrap().content_security_policy;
        assert!(ride.starts_with("Content-Security-Policy: ") && ride.contains("frame-src 'self';") && ride.contains("frame-ancestors 'none'"));
        assert!(!ride.split("script-src").nth(1).unwrap().split(';').next().unwrap().contains("unsafe"));
        // The Garage frames nothing. Community frames only the platforms' embed hosts (checked in
        // `serves_the_app_and_its_files`), may itself be framed by no one, and still runs no unsafe script.
        assert!(!asset("GET /marie/garage HTTP/1.1").unwrap().content_security_policy.contains("frame-src"));
        let community = asset("GET /marie/community HTTP/1.1").unwrap().content_security_policy;
        assert_eq!(community.matches("frame-src").count(), 1);
        assert!(community.contains("frame-ancestors 'none'") && !community.contains("frame-src 'self'") && !community.contains("frame-src *"));
        assert!(!community.split("script-src").nth(1).unwrap().split(';').next().unwrap().contains("unsafe"));
    }

    #[test]
    fn the_call_core_is_served_to_the_pages_that_share_it() {
        let core = asset("GET /marie/call-core.js HTTP/1.1").expect("call core");
        assert!(core.content_type.starts_with("text/javascript"));
        assert!(std::str::from_utf8(core.body).unwrap().contains("export function createCall"));
        for path in ["/marie/", "/marie/call"] {
            let html = std::str::from_utf8(asset(&format!("GET {path} HTTP/1.1")).unwrap().body).unwrap();
            assert!(html.contains("from \"/marie/call-core.js\""), "{path}");
        }
        // The Ride page loads no voice code until the rider asks for Marie.
        let ride = std::str::from_utf8(asset("GET /marie/ride HTTP/1.1").unwrap().body).unwrap();
        assert!(!ride.contains("/marie/vapi.js") && !ride.contains("from \"/marie/call-core.js\"") && ride.contains("/marie/call\""));
    }

    #[test]
    fn the_ride_page_builds_its_markup_safely_and_loads_the_engine_on_demand() {
        let html = std::str::from_utf8(asset("GET /marie/ride HTTP/1.1").unwrap().body).unwrap();
        // DOM is built with textContent, never innerHTML (see CLAUDE.md), and a missing or broken
        // navigation module must not stop the page: it is imported dynamically, not statically.
        assert!(!html.contains("innerHTML"));
        assert!(html.contains("import(\"/marie/nav.js\")") && !html.contains("from \"/marie/nav.js\""));
        for endpoint in ["/api/places/suggest", "/api/places/search", "/api/places/nearby", "/api/nav/route", "/api/nav/updates", "/api/traffic/status", "/api/traffic/flow/"] {
            assert!(html.contains(endpoint), "{endpoint}");
        }
        // Recent destinations and a navigation in progress are wiped with the rest of a rider's data on sign-out.
        let app = std::str::from_utf8(asset("GET /marie/app.js HTTP/1.1").unwrap().body).unwrap();
        assert!(app.contains("\"marie.ride.recents\"") && app.contains("\"marie.nav.session\""));
    }

    #[test]
    fn android_is_told_which_app_may_show_the_site_full_screen() {
        let served = asset("GET /.well-known/assetlinks.json HTTP/1.1").expect("asset links");
        assert_eq!(served.content_type, "application/json");
        let links: serde_json::Value = serde_json::from_slice(served.body).unwrap();
        assert_eq!(links[0]["target"]["package_name"], "com.cloudsurf.surface");
        assert_eq!(links[0]["relation"][0], "delegate_permission/common.handle_all_urls");
        assert_eq!(links[0]["target"]["sha256_cert_fingerprints"][0], ANDROID_UPLOAD_KEY);
        // Extra keys (Google Play's) come from the environment; junk is ignored.
        let play = "AA:".repeat(31) + "AA";
        let with_play: serde_json::Value = serde_json::from_str(&asset_links(&format!(" {} , not-a-fingerprint, {}", play.to_lowercase(), ANDROID_UPLOAD_KEY))).unwrap();
        assert_eq!(with_play[0]["target"]["sha256_cert_fingerprints"], serde_json::json!([ANDROID_UPLOAD_KEY, play]));
    }

    #[test]
    fn the_privacy_page_is_served_and_runs_no_script() {
        let page = asset("GET /marie/privacy HTTP/1.1").expect("privacy page");
        let html = std::str::from_utf8(page.body).unwrap();
        assert!(html.contains("Privacy") && !html.contains("<script"));
    }

    #[test]
    fn the_android_app_can_be_downloaded() {
        let app = asset("GET /download/surface.apk HTTP/1.1").expect("apk");
        assert_eq!(app.content_type, "application/vnd.android.package-archive");
        assert_eq!(&app.body[..2], b"PK", "an APK is a zip archive");
        assert!(app.body.len() > 100_000);
    }

    #[test]
    fn ignores_everything_else() {
        assert!(asset("GET /api/frame HTTP/1.1").is_none());
        assert!(asset("POST /marie/ HTTP/1.1").is_none());
        assert!(asset("GET /marie/../secrets HTTP/1.1").is_none());
    }

    #[test]
    fn the_manifest_is_installable() {
        let manifest: serde_json::Value = serde_json::from_str(MANIFEST).unwrap();
        assert_eq!(manifest["display"], "standalone");
        assert_eq!(manifest["start_url"], "/marie/");
        assert!(manifest["icons"].as_array().unwrap().iter().any(|icon| icon["sizes"] == "512x512"));
    }
}
