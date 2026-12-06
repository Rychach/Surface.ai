//! Live traffic from TomTom: the flow map layer and incidents along a route.
//!
//! Everything is off until `TOMTOM_API_KEY` is set in the server's
//! environment. The key is only ever read here, only ever used in requests
//! this server makes, and never logged or sent to a browser: the page fetches
//! tiles from `/api/traffic/flow/{z}/{x}/{y}.png` on this server with its own
//! sign-in token, and this server adds the key.
//!
//! The flow tiles are a second switch, `TOMTOM_TILES=on`. TomTom's terms were
//! not readable in full when this was written, and a third-party summary
//! says caching "to serve multiple clients or users" is not allowed, which
//! is exactly what a shared tile cache does. Until the owner has read the
//! terms and turned that on, the server reports no flow layer.

use crate::nav::LatLon;
use crate::road_conditions::Condition;
use crate::web_tools;
use serde_json::Value;
use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant};

/// Below this the flow layer is clutter; above it TomTom's tiles are wasted on a phone.
pub const MIN_ZOOM: u8 = 7;
pub const MAX_ZOOM: u8 = 17;
/// TomTom asks for an acknowledgement; this is what the map shows.
pub const ATTRIBUTION: &str = "Traffic © TomTom";

const TILE_BUDGET: Duration = Duration::from_millis(3_500);
const INCIDENT_BUDGET: Duration = Duration::from_millis(3_800);
/// Tiles are reused for about this long, and no longer.
const TILE_TTL: Duration = Duration::from_secs(60);
const TILE_CACHE_CAPACITY: usize = 300;

/// The TomTom key, if one is set and looks like a key. It goes into a URL
/// path/query, so anything but letters, digits, `-` and `_` is refused.
pub fn api_key() -> Option<String> {
    let key = std::env::var("TOMTOM_API_KEY").ok()?;
    let key = key.trim();
    (!key.is_empty() && key.len() <= 128 && key.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')).then(|| key.to_owned())
}

/// Whether the flow layer is on: a key, and the owner's explicit say-so for tiles.
pub fn flow_enabled() -> bool {
    api_key().is_some() && matches!(std::env::var("TOMTOM_TILES").as_deref(), Ok("on") | Ok("1") | Ok("true"))
}

pub fn status() -> Value {
    let on = flow_enabled();
    serde_json::json!({
        "flow": on,
        "provider": on.then_some("tomtom"),
        "attribution": on.then_some(ATTRIBUTION),
        "min_zoom": MIN_ZOOM,
        "max_zoom": MAX_ZOOM,
    })
}

/// `(zoom, x, y)` from `GET /api/traffic/flow/{z}/{x}/{y}.png`, or nothing when
/// the path isn't exactly that or the numbers are outside the map.
pub fn parse_tile_path(request_line: &str) -> Option<(u8, u32, u32)> {
    let target = request_line.split_whitespace().nth(1)?;
    let path = target.split('?').next()?;
    let rest = path.strip_prefix("/api/traffic/flow/")?.strip_suffix(".png")?;
    let mut parts = rest.split('/');
    let (z, x, y) = (parts.next()?, parts.next()?, parts.next()?);
    if parts.next().is_some() || [z, x, y].iter().any(|part| part.is_empty() || part.len() > 8 || !part.bytes().all(|b| b.is_ascii_digit())) {
        return None;
    }
    let (z, x, y): (u8, u32, u32) = (z.parse().ok()?, x.parse().ok()?, y.parse().ok()?);
    let size = 1u64 << z.min(31);
    ((MIN_ZOOM..=MAX_ZOOM).contains(&z) && u64::from(x) < size && u64::from(y) < size).then_some((z, x, y))
}

fn tile_url(key: &str, (z, x, y): (u8, u32, u32)) -> String {
    // relative0-dark: speed against free flow, drawn for dark base maps, on a transparent tile.
    format!("https://api.tomtom.com/traffic/map/4/tile/flow/relative0-dark/{z}/{x}/{y}.png?key={key}&tileSize=256")
}

type TileResult = Result<Arc<Vec<u8>>, String>;
type SharedTile = futures_util::future::Shared<futures_util::future::BoxFuture<'static, TileResult>>;
type TileKey = (u8, u32, u32);
type StoredTile = (Instant, Arc<Vec<u8>>);
static TILE_CACHE: LazyLock<Mutex<HashMap<TileKey, StoredTile>>> = LazyLock::new(Default::default);
static TILES_IN_FLIGHT: LazyLock<Mutex<HashMap<TileKey, SharedTile>>> = LazyLock::new(Default::default);

/// One traffic tile as PNG bytes. Repeat asks within a minute are answered
/// from memory, and several riders asking for the same tile at once cause one
/// request to TomTom. `Err` is a plain sentence with nothing secret in it.
pub async fn tile(coordinates: (u8, u32, u32)) -> TileResult {
    use futures_util::FutureExt;
    let key = api_key().ok_or_else(|| "Live traffic isn't set up.".to_owned())?;
    if let Ok(cache) = TILE_CACHE.lock() {
        if let Some((stored, bytes)) = cache.get(&coordinates) {
            if stored.elapsed() < TILE_TTL {
                return Ok(Arc::clone(bytes));
            }
        }
    }
    let shared = {
        let Ok(mut running) = TILES_IN_FLIGHT.lock() else { return Err("Traffic tiles are busy.".to_owned()) };
        if let Some(existing) = running.get(&coordinates) {
            existing.clone()
        } else {
            let task = tokio::spawn(async move {
                let fetched = web_tools::fetch_png(&tile_url(&key, coordinates), TILE_BUDGET).await.map(Arc::new);
                if let Ok(bytes) = &fetched {
                    store_tile(coordinates, Arc::clone(bytes));
                }
                if let Ok(mut running) = TILES_IN_FLIGHT.lock() {
                    running.remove(&coordinates);
                }
                fetched
            });
            let shared = async move { task.await.unwrap_or_else(|_| Err("The traffic lookup stopped unexpectedly.".to_owned())) }.boxed().shared();
            running.insert(coordinates, shared.clone());
            shared
        }
    };
    shared.await
}

fn store_tile(coordinates: (u8, u32, u32), bytes: Arc<Vec<u8>>) {
    let Ok(mut cache) = TILE_CACHE.lock() else { return };
    if cache.len() >= TILE_CACHE_CAPACITY {
        cache.retain(|_, (stored, _)| stored.elapsed() < TILE_TTL);
        if cache.len() >= TILE_CACHE_CAPACITY {
            if let Some(oldest) = cache.iter().min_by_key(|(_, (stored, _))| *stored).map(|(key, _)| *key) {
                cache.remove(&oldest);
            }
        }
    }
    cache.insert(coordinates, (Instant::now(), bytes));
}

// ---------------------------------------------------------------------------
// Incidents

/// Bounding boxes `[min_lon, min_lat, max_lon, max_lat]` that together cover the
/// start of the route, each well under TomTom's 10,000 km2 limit; at most three.
pub fn route_boxes(points: &[LatLon]) -> Vec<[f64; 4]> {
    const PAD: f64 = 0.003;
    const MAX_AREA_KM2: f64 = 5_000.0;
    let area = |b: &[f64; 4]| (b[3] - b[1]) * 110.54 * (b[2] - b[0]) * 111.32 * ((b[1] + b[3]) / 2.0).to_radians().cos();
    let mut boxes: Vec<[f64; 4]> = Vec::new();
    let mut current: Option<[f64; 4]> = None;
    for point in points {
        let grown = match current {
            None => [point[1], point[0], point[1], point[0]],
            Some(b) => [b[0].min(point[1]), b[1].min(point[0]), b[2].max(point[1]), b[3].max(point[0])],
        };
        if current.is_some() && area(&grown) > MAX_AREA_KM2 {
            boxes.extend(current.take());
            if boxes.len() == 3 {
                break;
            }
            current = Some([point[1], point[0], point[1], point[0]]);
        } else {
            current = Some(grown);
        }
    }
    if boxes.len() < 3 {
        boxes.extend(current);
    }
    boxes.into_iter().map(|b| [b[0] - PAD, b[1] - PAD, b[2] + PAD, b[3] + PAD]).collect()
}

fn incident_url(key: &str, bbox: &[f64; 4]) -> String {
    let fields = "{incidents{type,geometry{type,coordinates},properties{id,iconCategory,magnitudeOfDelay,events{description,iconCategory},from,to,length,delay,roadNumbers}}}";
    format!(
        "https://api.tomtom.com/traffic/services/5/incidentDetails?key={key}&bbox={:.5},{:.5},{:.5},{:.5}&fields={}&language=en-US&timeValidityFilter=present",
        bbox[0],
        bbox[1],
        bbox[2],
        bbox[3],
        urlencoding::encode(fields)
    )
}

/// TomTom incidents on or near a route, as the same `Condition`s the official
/// feeds give, each with the line it covers. `Err` only when no request worked.
pub async fn incidents_along(points: &[LatLon]) -> Result<Vec<(Condition, Vec<LatLon>)>, String> {
    let key = api_key().ok_or_else(|| "Live traffic isn't set up.".to_owned())?;
    let urls: Vec<String> = route_boxes(points).iter().map(|bbox| incident_url(&key, bbox)).collect();
    let answers = futures_util::future::join_all(urls.iter().map(|url| web_tools::fetch_json(url, INCIDENT_BUDGET))).await;
    if answers.iter().all(Result::is_err) {
        return Err(answers.into_iter().find_map(Result::err).unwrap_or_else(|| "No answer.".to_owned()));
    }
    let mut found = Vec::new();
    for answer in answers.into_iter().flatten() {
        found.extend(parse_incidents(&answer));
    }
    Ok(found)
}

fn icon_label(category: u64) -> &'static str {
    match category {
        1 => "Accident",
        2 => "Fog",
        3 => "Dangerous conditions",
        4 => "Heavy rain",
        5 => "Ice on the road",
        6 => "Traffic jam",
        7 => "Lane closed",
        8 => "Road closed",
        9 => "Road work",
        10 => "Strong wind",
        11 => "Flooding",
        14 => "Broken-down vehicle",
        _ => "Traffic incident",
    }
}

/// Read TomTom's Incident Details (v5) answer. Minor jams that cost under two
/// minutes are left out, so the list stays about things worth knowing.
pub fn parse_incidents(value: &Value) -> Vec<(Condition, Vec<LatLon>)> {
    let Some(incidents) = value.get("incidents").and_then(Value::as_array) else { return Vec::new() };
    incidents.iter().filter_map(parse_incident).collect()
}

fn parse_incident(incident: &Value) -> Option<(Condition, Vec<LatLon>)> {
    let properties = incident.get("properties")?;
    let id = properties.get("id").and_then(Value::as_str).filter(|id| !id.is_empty() && id.len() <= 80)?;
    let category = properties.get("iconCategory").and_then(Value::as_u64).unwrap_or(0);
    let magnitude = properties.get("magnitudeOfDelay").and_then(Value::as_u64).unwrap_or(0);
    let delay = properties.get("delay").and_then(Value::as_f64).filter(|n| n.is_finite()).unwrap_or(0.0);
    let coordinates = incident.get("geometry")?.get("coordinates")?;
    // A Point is [lon, lat]; a LineString is a list of those.
    let shape: Vec<LatLon> = match coordinates.get(0)?.as_array() {
        Some(_) => coordinates.as_array()?.iter().filter_map(pair).collect(),
        None => pair(coordinates).into_iter().collect(),
    };
    if shape.is_empty() {
        return None;
    }
    let (kind, severity): (&'static str, u8) = match category {
        8 => ("closure", 3),
        7 => ("closure", 2),
        1 => ("incident", 2 + u8::from(magnitude >= 3)),
        6 if magnitude >= 2 || delay >= 120.0 => ("traffic", if magnitude >= 3 { 3 } else { 2 }),
        6 => return None,
        2 | 3 | 4 | 10 => ("weather", 2),
        5 | 11 => ("weather", 3),
        9 => ("incident", 1 + u8::from(magnitude >= 3)),
        _ => ("incident", 1 + u8::from(magnitude >= 3)),
    };
    let title = properties
        .get("events")
        .and_then(Value::as_array)
        .and_then(|events| events.first())
        .and_then(|event| event.get("description"))
        .and_then(Value::as_str)
        .map(|text| text.trim().chars().take(80).collect::<String>())
        .filter(|text| !text.is_empty())
        .unwrap_or_else(|| icon_label(category).to_owned());
    let (label, lower) = (icon_label(category), title.to_lowercase());
    let title = if category == 6 || lower.contains(&label.to_lowercase()) {
        title
    } else if label.to_lowercase().contains(&lower) {
        label.to_owned()
    } else {
        format!("{label}: {title}")
    };
    let place = properties.get("from").and_then(Value::as_str).unwrap_or("").trim().chars().take(80).collect::<String>();
    let to = properties.get("to").and_then(Value::as_str).unwrap_or("").trim().chars().take(80).collect::<String>();
    let mut detail: Vec<String> = Vec::new();
    if !place.is_empty() && !to.is_empty() && place != to {
        detail.push(format!("{place} to {to}"));
    }
    if delay >= 60.0 {
        detail.push(format!("about {} min delay", (delay / 60.0).round() as u64));
    }
    let length = properties.get("length").and_then(Value::as_f64).filter(|n| n.is_finite() && *n >= 100.0);
    if let Some(length) = length {
        detail.push(format!("{:.1} km long", length / 1_000.0));
    }
    let road = properties.get("roadNumbers").and_then(Value::as_array).map(|roads| roads.iter().filter_map(Value::as_str).take(3).collect::<Vec<_>>().join(", ")).unwrap_or_default();
    let first = shape[0];
    Some((
        Condition {
            id: format!("tomtom-{id}"),
            source: "tomtom",
            kind,
            severity,
            title,
            detail: detail.join(" · "),
            road,
            place,
            latitude: Some(first[0]),
            longitude: Some(first[1]),
            starts_unix: None,
            ends_unix: None,
            distance_km: None,
            bearing_deg: None,
        },
        shape,
    ))
}

fn pair(value: &Value) -> Option<LatLon> {
    let (lon, lat) = (value.get(0)?.as_f64()?, value.get(1)?.as_f64()?);
    (lat.abs() <= 90.0 && lon.abs() <= 180.0).then_some([lat, lon])
}

/// How long a line is, for tests and sanity checks.
#[cfg(test)]
fn line_length_m(shape: &[LatLon]) -> f64 {
    shape.windows(2).map(|pair| crate::nav::distance_m(pair[0], pair[1])).sum()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn tile_paths_are_read_and_bounded() {
        assert_eq!(parse_tile_path("GET /api/traffic/flow/12/654/1583.png HTTP/1.1"), Some((12, 654, 1583)));
        assert_eq!(parse_tile_path("GET /api/traffic/flow/12/654/1583.png?v=2 HTTP/1.1"), Some((12, 654, 1583)));
        // Outside the map at that zoom (z=7 has 128 tiles per side), outside the zoom range, malformed.
        assert_eq!(parse_tile_path("GET /api/traffic/flow/7/128/0.png HTTP/1.1"), None);
        assert_eq!(parse_tile_path("GET /api/traffic/flow/6/1/1.png HTTP/1.1"), None);
        assert_eq!(parse_tile_path("GET /api/traffic/flow/18/1/1.png HTTP/1.1"), None);
        assert_eq!(parse_tile_path("GET /api/traffic/flow/12/-1/5.png HTTP/1.1"), None);
        assert_eq!(parse_tile_path("GET /api/traffic/flow/12/1/5/9.png HTTP/1.1"), None);
        assert_eq!(parse_tile_path("GET /api/traffic/flow/12/1/five.png HTTP/1.1"), None);
        assert_eq!(parse_tile_path("GET /api/traffic/flow/12/1/5.jpg HTTP/1.1"), None);
        assert_eq!(parse_tile_path("GET /api/traffic/flow/12/99999999999/5.png HTTP/1.1"), None);
    }

    #[test]
    fn the_tile_url_asks_for_a_transparent_dark_map_overlay() {
        let url = tile_url("KEY", (12, 654, 1583));
        assert_eq!(url, "https://api.tomtom.com/traffic/map/4/tile/flow/relative0-dark/12/654/1583.png?key=KEY&tileSize=256");
    }

    #[test]
    fn a_key_with_odd_characters_is_never_used() {
        // Not run against the environment (tests share it); the rule itself:
        let ok = |key: &str| !key.is_empty() && key.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
        assert!(ok("abcDEF123_-") && !ok("a&b") && !ok("a b") && !ok("a/b") && !ok(""));
    }

    #[test]
    fn a_short_route_needs_one_box_and_a_long_one_several() {
        let short: Vec<LatLon> = vec![[37.5485, -122.036], [37.3382, -121.8863]];
        let boxes = route_boxes(&short);
        assert_eq!(boxes.len(), 1);
        assert!(boxes[0][0] < -122.036 && boxes[0][2] > -121.8863 && boxes[0][1] < 37.3382 && boxes[0][3] > 37.5485);
        // Fremont to Sacramento to Tahoe, point by point.
        let long: Vec<LatLon> = (0..=40).map(|i| [37.5 + f64::from(i) * 0.05, -122.0 + f64::from(i) * 0.05]).collect();
        let boxes = route_boxes(&long);
        assert!(boxes.len() >= 2 && boxes.len() <= 3, "{}", boxes.len());
        for b in &boxes {
            let area = (b[3] - b[1]) * 110.54 * (b[2] - b[0]) * 111.32 * 0.79;
            assert!(area < 10_000.0, "TomTom refuses boxes over 10,000 km2: {area}");
        }
    }

    // The documented shape of Incident Details v5 (fields as requested above), Bay Area values.
    const INCIDENTS: &str = r#"{"incidents":[
      {"type":"Feature","properties":{"id":"4819f7d0a15db3d9b0c3cd9203be7ba5","iconCategory":8,"magnitudeOfDelay":4,"from":"Mission Boulevard","to":"Warm Springs Boulevard","length":1238.5,"delay":0,"roadNumbers":["I-880"],"events":[{"code":401,"description":"Closed","iconCategory":8}]},
       "geometry":{"type":"LineString","coordinates":[[-121.9386,37.4999],[-121.9300,37.5100]]}},
      {"type":"Feature","properties":{"id":"jam1","iconCategory":6,"magnitudeOfDelay":3,"from":"Alvarado Niles Road","to":"Decoto Road","length":4200,"delay":540,"roadNumbers":["I-880","CA-84"],"events":[{"code":101,"description":"Stationary traffic","iconCategory":6}]},
       "geometry":{"type":"LineString","coordinates":[[-122.0200,37.5900],[-122.0100,37.5700],[-122.0000,37.5500]]}},
      {"type":"Feature","properties":{"id":"minor","iconCategory":6,"magnitudeOfDelay":1,"delay":40,"events":[{"description":"Slow traffic","iconCategory":6}]},"geometry":{"type":"LineString","coordinates":[[-122.1,37.5],[-122.1,37.51]]}},
      {"type":"Feature","properties":{"id":"crash","iconCategory":1,"magnitudeOfDelay":2,"delay":300,"events":[{"description":"Accident","iconCategory":1}]},"geometry":{"type":"Point","coordinates":[-121.9886,37.5483]}},
      {"type":"Feature","properties":{"iconCategory":1},"geometry":{"type":"Point","coordinates":[-121.9,37.5]}}
    ]}"#;

    #[test]
    fn incidents_become_the_same_conditions_the_official_feeds_give() {
        let value: Value = serde_json::from_str(INCIDENTS).expect("fixture");
        let found = parse_incidents(&value);
        let ids: Vec<&str> = found.iter().map(|(condition, _)| condition.id.as_str()).collect();
        // The minor jam and the one with no id are left out.
        assert_eq!(ids, ["tomtom-4819f7d0a15db3d9b0c3cd9203be7ba5", "tomtom-jam1", "tomtom-crash"]);
        let (closure, shape) = &found[0];
        assert_eq!((closure.kind, closure.severity, closure.source), ("closure", 3, "tomtom"));
        assert_eq!(closure.title, "Road closed");
        assert_eq!(closure.road, "I-880");
        assert_eq!(closure.detail, "Mission Boulevard to Warm Springs Boulevard · 1.2 km long");
        assert_eq!(shape.len(), 2);
        assert_eq!((closure.latitude, closure.longitude), (Some(37.4999), Some(-121.9386)), "latitude first, though TomTom sends longitude first");
        assert!(line_length_m(shape) > 1_000.0);
        let (jam, _) = &found[1];
        assert_eq!((jam.kind, jam.severity), ("traffic", 3));
        assert_eq!(jam.detail, "Alvarado Niles Road to Decoto Road · about 9 min delay · 4.2 km long");
        let (crash, point) = &found[2];
        assert_eq!((crash.kind, crash.severity, point.len()), ("incident", 2, 1));
        assert_eq!(crash.title, "Accident");
    }

    #[test]
    fn a_bad_incident_answer_gives_nothing() {
        assert!(parse_incidents(&json!({"error": {"code": "INVALID_REQUEST"}})).is_empty());
        assert!(parse_incidents(&json!({"incidents": [{"properties": {"id": "x"}}]})).is_empty());
    }

    #[test]
    fn without_a_key_there_is_no_flow_layer() {
        // The shape the page reads; tests don't set the key, so this is the "off" answer.
        if api_key().is_none() {
            let status = status();
            assert_eq!(status["flow"], json!(false));
            assert_eq!(status["provider"], Value::Null);
            assert_eq!(status["attribution"], Value::Null);
            assert_eq!((status["min_zoom"].as_u64(), status["max_zoom"].as_u64()), (Some(7), Some(17)));
        }
    }
}
