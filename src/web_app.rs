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

const PAGE: &str = include_str!("web/marie.html");
const GARAGE_PAGE: &str = include_str!("web/garage.html");
const RIDE_PAGE: &str = include_str!("web/ride.html");
const COMMUNITY_PAGE: &str = include_str!("web/community.html");
// Shared by the pages: navigation bar, helpers, styles.
const APP_JS: &str = include_str!("web/app.js");
const APP_CSS: &str = include_str!("web/app.css");
// Leaflet 1.9.4 (BSD-2-Clause), vendored: the map on the Ride and Community pages.
const LEAFLET_JS: &str = include_str!("web/vendor/leaflet-1.9.4.js");
const LEAFLET_CSS: &str = include_str!("web/vendor/leaflet-1.9.4.css");
// three.js 0.169.0 (MIT), vendored like the Vapi SDK.
const THREE_JS: &str = include_str!("web/vendor/three-0.169.0.module.min.js");
const MANIFEST: &str = include_str!("web/marie.webmanifest");
const SERVICE_WORKER: &str = include_str!("web/marie-sw.js");
const VAPI_SDK: &str = include_str!("web/vendor/vapi-web-2.7.1.js");
const ICON_192: &[u8] = include_bytes!("web/marie-icon-192.png");
const ICON_512: &[u8] = include_bytes!("web/marie-icon-512.png");

/// A static response: content type, cache policy, body.
pub struct Asset {
    pub content_type: &'static str,
    pub cache_control: &'static str,
    pub body: &'static [u8],
}

/// The asset for a request line such as `GET /marie/ HTTP/1.1`, if it is one.
pub fn asset(request_line: &str) -> Option<Asset> {
    let mut parts = request_line.split_whitespace();
    if parts.next()? != "GET" {
        return None;
    }
    let path = parts.next()?.split(['?', '#']).next().unwrap_or("");
    let (content_type, cache_control, body): (&str, &str, &[u8]) = match path {
        "/marie" | "/marie/" | "/marie/index.html" => ("text/html; charset=utf-8", "no-cache", PAGE.as_bytes()),
        "/marie/garage" | "/marie/garage/" => ("text/html; charset=utf-8", "no-cache", GARAGE_PAGE.as_bytes()),
        "/marie/ride" | "/marie/ride/" => ("text/html; charset=utf-8", "no-cache", RIDE_PAGE.as_bytes()),
        "/marie/community" | "/marie/community/" => ("text/html; charset=utf-8", "no-cache", COMMUNITY_PAGE.as_bytes()),
        "/marie/app.js" => ("text/javascript; charset=utf-8", "no-cache", APP_JS.as_bytes()),
        "/marie/app.css" => ("text/css; charset=utf-8", "no-cache", APP_CSS.as_bytes()),
        "/marie/leaflet.js" => ("text/javascript; charset=utf-8", "public, max-age=86400", LEAFLET_JS.as_bytes()),
        "/marie/leaflet.css" => ("text/css; charset=utf-8", "public, max-age=86400", LEAFLET_CSS.as_bytes()),
        "/marie/three.js" => ("text/javascript; charset=utf-8", "public, max-age=86400", THREE_JS.as_bytes()),
        "/marie/manifest.webmanifest" => ("application/manifest+json", "no-cache", MANIFEST.as_bytes()),
        "/marie/sw.js" => ("text/javascript; charset=utf-8", "no-cache", SERVICE_WORKER.as_bytes()),
        "/marie/vapi.js" => ("text/javascript; charset=utf-8", "public, max-age=86400", VAPI_SDK.as_bytes()),
        "/marie/icon-192.png" => ("image/png", "public, max-age=86400", ICON_192),
        "/marie/icon-512.png" => ("image/png", "public, max-age=86400", ICON_512),
        _ => return None,
    };
    Some(Asset { content_type, cache_control, body })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn serves_the_app_and_its_files() {
        let page = asset("GET /marie/ HTTP/1.1").expect("page");
        assert!(page.content_type.starts_with("text/html"));
        assert!(std::str::from_utf8(page.body).unwrap().contains("import Vapi from \"/marie/vapi.js\""));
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
        assert!(asset("GET /marie/three.js HTTP/1.1").unwrap().content_type.starts_with("text/javascript"));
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
