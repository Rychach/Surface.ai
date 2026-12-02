//! Official road conditions near the rider, from public feeds:
//!
//! - **Caltrans** (cwwp2.dot.ca.gov): lane closures, chain controls and the
//!   messages on highway signs, published per district.
//! - **CHP** (media.chp.ca.gov): live traffic incidents statewide.
//! - **National Weather Service** (api.weather.gov): active weather alerts
//!   for the rider's position.
//!
//! None need a key. Feeds are fetched by the server, cached for a few
//! minutes, and reduced to one list of `Condition`s sorted by distance. The
//! Ride page shows that list; Marie reads it through `get_road_conditions`.
//!
//! CHP dispatcher notes are deliberately dropped: they can describe people
//! and vehicles. Only the incident type, place and time are kept.

use serde::Serialize;
use serde_json::Value;
use std::collections::HashMap;
use std::sync::{Arc, LazyLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tokio::sync::RwLock;

const CALTRANS_TTL: Duration = Duration::from_secs(180);
const CHP_TTL: Duration = Duration::from_secs(90);
const WEATHER_TTL: Duration = Duration::from_secs(300);
/// How long to wait before retrying a feed that failed.
const RETRY_AFTER: Duration = Duration::from_secs(60);
/// The largest radius a caller may ask for.
pub const MAX_RADIUS_KM: f64 = 80.0;
/// Caltrans and CHP only cover California: skip them when the rider is
/// farther than this from every district office.
const CALIFORNIA_REACH_KM: f64 = 450.0;
/// Closures that start within this long are listed as upcoming.
const UPCOMING_SECONDS: i64 = 3_600;

/// Caltrans districts with the city of each district office, used only to
/// pick which district feeds to load for a position.
const DISTRICTS: [(u8, f64, f64); 12] = [
    (1, 40.80, -124.16),  // Eureka
    (2, 40.59, -122.39),  // Redding
    (3, 39.15, -121.59),  // Marysville
    (4, 37.80, -122.27),  // Oakland
    (5, 35.28, -120.66),  // San Luis Obispo
    (6, 36.74, -119.79),  // Fresno
    (7, 34.05, -118.24),  // Los Angeles
    (8, 34.11, -117.29),  // San Bernardino
    (9, 37.36, -118.40),  // Bishop
    (10, 37.96, -121.29), // Stockton
    (11, 32.72, -117.16), // San Diego
    (12, 33.68, -117.83), // Irvine
];

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Condition {
    pub id: String,
    /// `caltrans`, `chp` or `nws`.
    pub source: &'static str,
    /// `closure`, `chain_control`, `sign`, `incident` or `weather`.
    pub kind: &'static str,
    /// 1 = worth knowing, 2 = take care, 3 = serious (road closed, severe weather).
    pub severity: u8,
    pub title: String,
    pub detail: String,
    /// Route such as `US-101`, when the feed gives one.
    pub road: String,
    pub place: String,
    /// Absent for weather alerts, which cover an area.
    pub latitude: Option<f64>,
    pub longitude: Option<f64>,
    pub starts_unix: Option<i64>,
    pub ends_unix: Option<i64>,
    /// Filled in per request.
    pub distance_km: Option<f64>,
    pub bearing_deg: Option<f64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct SourceStatus {
    pub name: &'static str,
    pub ok: bool,
    pub note: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct Report {
    pub conditions: Vec<Condition>,
    pub sources: Vec<SourceStatus>,
    pub fetched_at_unix: i64,
}

fn now_unix() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|elapsed| elapsed.as_secs() as i64).unwrap_or(0)
}

pub fn distance_km(lat1: f64, lon1: f64, lat2: f64, lon2: f64) -> f64 {
    let (phi1, phi2) = (lat1.to_radians(), lat2.to_radians());
    let a = ((lat2 - lat1).to_radians() / 2.0).sin().powi(2) + phi1.cos() * phi2.cos() * ((lon2 - lon1).to_radians() / 2.0).sin().powi(2);
    6_371.0 * 2.0 * a.sqrt().atan2((1.0 - a).sqrt())
}

pub fn bearing_deg(lat1: f64, lon1: f64, lat2: f64, lon2: f64) -> f64 {
    let (phi1, phi2, dl) = (lat1.to_radians(), lat2.to_radians(), (lon2 - lon1).to_radians());
    (dl.sin() * phi2.cos()).atan2(phi1.cos() * phi2.sin() - phi1.sin() * phi2.cos() * dl.cos()).to_degrees().rem_euclid(360.0)
}

/// The district feeds to load for a position: the three nearest offices, or
/// none when the rider is nowhere near California.
fn districts_near(latitude: f64, longitude: f64) -> Vec<u8> {
    let mut ranked: Vec<(f64, u8)> = DISTRICTS.iter().map(|(number, lat, lon)| (distance_km(latitude, longitude, *lat, *lon), *number)).collect();
    ranked.sort_by(|a, b| a.0.total_cmp(&b.0));
    if ranked[0].0 > CALIFORNIA_REACH_KM {
        return Vec::new();
    }
    ranked.into_iter().take(3).map(|(_, number)| number).collect()
}

fn text<'a>(value: &'a Value, path: &[&str]) -> &'a str {
    path.iter().try_fold(value, |node, key| node.get(key)).and_then(Value::as_str).unwrap_or("").trim()
}

fn coordinate(value: &Value, path: &[&str]) -> Option<f64> {
    text(value, path).parse::<f64>().ok().filter(|number| number.is_finite() && *number != 0.0)
}

fn title_case(words: &str) -> String {
    words
        .split_whitespace()
        .map(|word| {
            let mut letters = word.chars();
            match letters.next() {
                Some(first) => first.to_uppercase().chain(letters.flat_map(char::to_lowercase)).collect::<String>(),
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// Caltrans lane closures that are in effect now or start within the hour.
fn parse_lane_closures(feed: &Value, now: i64) -> Vec<Condition> {
    let Some(rows) = feed.get("data").and_then(Value::as_array) else { return Vec::new() };
    rows.iter()
        .filter_map(|row| {
            let lcs = row.get("lcs")?;
            let closure = lcs.get("closure")?;
            // Cancelled (10-22) or already picked up (10-98) closures are over.
            if text(closure, &["code1022", "isCode1022"]) == "true" || text(closure, &["code1098", "isCode1098"]) == "true" {
                return None;
            }
            let starts = text(closure, &["closureTimestamp", "closureStartEpoch"]).parse::<i64>().ok()?;
            let indefinite = text(closure, &["closureTimestamp", "isClosureEndIndefinite"]) == "true";
            let ends = text(closure, &["closureTimestamp", "closureEndEpoch"]).parse::<i64>().ok().filter(|_| !indefinite);
            if starts > now + UPCOMING_SECONDS || ends.is_some_and(|end| end < now) {
                return None;
            }
            let begin = lcs.get("location")?.get("begin")?;
            let (latitude, longitude) = (coordinate(begin, &["beginLatitude"])?, coordinate(begin, &["beginLongitude"])?);
            let kind = text(closure, &["typeOfClosure"]);
            let (title, severity) = match kind {
                "Full" => ("Road closed".to_owned(), 3),
                "One-Way Traffic" => ("One-way traffic control".to_owned(), 2),
                "Alternating Lanes" => ("Alternating lane closures".to_owned(), 2),
                "Moving" => ("Moving lane closure".to_owned(), 2),
                "Lane" => ("Lane closed".to_owned(), 1),
                other => (if other.is_empty() { "Closure".to_owned() } else { format!("{other} closure") }, 1),
            };
            let mut detail = Vec::new();
            let work = text(closure, &["typeOfWork"]);
            if !work.is_empty() {
                detail.push(work.to_owned());
            }
            let (closed, total) = (text(closure, &["lanesClosed"]), text(closure, &["totalExistingLanes"]));
            // `lanesClosed` lists lane numbers ("19, 20"), counted from the left.
            if !closed.is_empty() && !total.is_empty() && kind != "Full" {
                let word = if closed.contains(',') { "lanes" } else { "lane" };
                detail.push(format!("{word} {closed} of {total} closed"));
            }
            let delay = text(closure, &["estimatedDelay"]);
            if !delay.is_empty() && delay != "0" && delay.chars().all(|c| c.is_ascii_digit()) {
                detail.push(format!("about {delay} min delay"));
            }
            let direction = text(lcs, &["location", "travelFlowDirection"]);
            if !direction.is_empty() {
                detail.push(direction.to_lowercase().replace(" / ", " and ") + "bound");
            }
            let near = [text(begin, &["beginLocationName"]), text(begin, &["beginNearbyPlace"])].iter().filter(|part| !part.is_empty()).copied().collect::<Vec<_>>().join(", ");
            Some(Condition {
                id: format!("lcs-{}", text(lcs, &["index"])),
                source: "caltrans",
                kind: "closure",
                severity,
                title: if starts > now { format!("{title} soon") } else { title },
                detail: detail.join(" · "),
                road: text(begin, &["beginRoute"]).to_owned(),
                place: near,
                latitude: Some(latitude),
                longitude: Some(longitude),
                starts_unix: Some(starts),
                ends_unix: ends,
                distance_km: None,
                bearing_deg: None,
            })
        })
        .collect()
}

/// Caltrans chain-control points where a restriction is in effect.
fn parse_chain_controls(feed: &Value) -> Vec<Condition> {
    let Some(rows) = feed.get("data").and_then(Value::as_array) else { return Vec::new() };
    rows.iter()
        .filter_map(|row| {
            let cc = row.get("cc")?;
            let status = text(cc, &["statusData", "status"]);
            if status.is_empty() || status == "R-0" || text(cc, &["inService"]) != "true" {
                return None;
            }
            let location = cc.get("location")?;
            Some(Condition {
                id: format!("cc-{}", text(cc, &["index"])),
                source: "caltrans",
                kind: "chain_control",
                severity: if status == "R-1" { 2 } else { 3 },
                title: format!("Chain control {status}"),
                detail: text(cc, &["statusData", "statusDescription"]).to_owned(),
                road: text(location, &["route"]).to_owned(),
                place: [text(location, &["locationName"]), text(location, &["nearbyPlace"])].iter().filter(|part| !part.is_empty()).copied().collect::<Vec<_>>().join(", "),
                latitude: Some(coordinate(location, &["latitude"])?),
                longitude: Some(coordinate(location, &["longitude"])?),
                starts_unix: None,
                ends_unix: None,
                distance_km: None,
                bearing_deg: None,
            })
        })
        .collect()
}

/// Caltrans highway signs showing a real message. Signs that only list
/// travel times ("PETALUMA 16 MIN") are left out.
fn parse_signs(feed: &Value) -> Vec<Condition> {
    let Some(rows) = feed.get("data").and_then(Value::as_array) else { return Vec::new() };
    rows.iter()
        .filter_map(|row| {
            let cms = row.get("cms")?;
            let message = cms.get("message")?;
            let display = text(message, &["display"]);
            if display.is_empty() || display == "Blank" || display == "Not Reported" || text(cms, &["inService"]) != "true" {
                return None;
            }
            let mut pages = Vec::new();
            for (phase, lines) in [("phase1", ["phase1Line1", "phase1Line2", "phase1Line3"]), ("phase2", ["phase2Line1", "phase2Line2", "phase2Line3"])] {
                let page = lines.iter().map(|line| text(message, &[phase, line])).filter(|line| !line.is_empty()).collect::<Vec<_>>().join(" ");
                if !page.is_empty() {
                    pages.push(page.split_whitespace().collect::<Vec<_>>().join(" "));
                }
            }
            let shown = pages.join(" / ");
            let travel_times = shown.split(" / ").all(|page| page.contains(" MIN"));
            if shown.is_empty() || travel_times {
                return None;
            }
            let location = cms.get("location")?;
            Some(Condition {
                id: format!("cms-{}-{}", text(location, &["district"]), text(cms, &["index"])),
                source: "caltrans",
                kind: "sign",
                severity: 1,
                title: "Highway sign".to_owned(),
                detail: shown,
                road: text(location, &["route"]).to_owned(),
                place: text(location, &["nearbyPlace"]).to_owned(),
                latitude: Some(coordinate(location, &["latitude"])?),
                longitude: Some(coordinate(location, &["longitude"])?),
                starts_unix: None,
                ends_unix: None,
                distance_km: None,
                bearing_deg: None,
            })
        })
        .collect()
}

/// The quoted text of `<tag>"..."</tag>` inside one CHP log block.
fn xml_tag<'a>(block: &'a str, tag: &str) -> &'a str {
    let open = format!("<{tag}>");
    block
        .find(&open)
        .and_then(|start| {
            let rest = &block[start + open.len()..];
            rest.find(&format!("</{tag}>")).map(|end| rest[..end].trim().trim_matches('"').trim())
        })
        .unwrap_or("")
}

/// A plain name and severity for a CHP log type, or `None` for entries that
/// aren't road conditions (missing-person alerts, maintenance requests).
fn chp_kind(log_type: &str) -> Option<(String, u8)> {
    let upper = log_type.to_uppercase();
    let has = |needle: &str| upper.contains(needle);
    if has("SILVER") || has("AMBER") || has("MZP") || has("DOT-") || has("ESCORT") || has("FEATHER") || has("EBONY") || has("BLUE ALERT") {
        return None;
    }
    Some(match () {
        _ if has("SIG ALERT") => ("SigAlert".to_owned(), 3),
        _ if has("CLOSURE") => ("Road closure".to_owned(), 3),
        _ if has("COLLISION") && has("FATAL") => ("Collision, fatal".to_owned(), 3),
        _ if has("COLLISION") && has("NO INJ") => ("Collision, no injuries".to_owned(), 2),
        _ if has("COLLISION") => ("Collision".to_owned(), 2),
        _ if has("HIT AND RUN") => ("Hit and run".to_owned(), 2),
        _ if has("TRAFFIC HAZARD") => ("Traffic hazard".to_owned(), 2),
        _ if has("FLOOD") => ("Roadway flooding".to_owned(), 3),
        _ if has("SLIDE") => ("Mud, dirt or rock slide".to_owned(), 3),
        _ if has("SPINOUT") => ("Spinout".to_owned(), 2),
        _ if has("ROAD/WEATHER") => ("Road or weather conditions".to_owned(), 2),
        _ if has("SNOW") => ("Snow".to_owned(), 2),
        _ if has("FOG") => ("Fog".to_owned(), 2),
        _ if has("WIND") => ("Wind advisory".to_owned(), 2),
        _ if has("CHAINS") => ("Chain control".to_owned(), 2),
        _ if has("FIRE") => ("Fire reported".to_owned(), 2),
        _ if has("ANIMAL") => ("Animal on the road".to_owned(), 2),
        _ if has("TRAFFIC BREAK") || has("BREAK-") => ("Traffic break".to_owned(), 1),
        _ if has("TADV") => ("Traffic advisory".to_owned(), 1),
        _ if has("SIGNALS") => ("Traffic signals out".to_owned(), 1),
        // Anything else: the words after the code, e.g. "1144-Fatality" -> "Fatality".
        _ => (log_type.split_once('-').map(|(_, words)| words).unwrap_or(log_type).trim().to_owned(), 1),
    })
}

/// CHP incidents from the statewide XML feed. Dispatcher notes are skipped.
fn parse_chp(xml: &str) -> Vec<Condition> {
    xml.split("<Log ID").skip(1).filter_map(|block| {
        let id = block.split('"').nth(1)?.trim();
        let (title, severity) = chp_kind(xml_tag(block, "LogType"))?;
        // "38575224:121557214" is latitude and (west) longitude in millionths of a degree.
        let (lat, lon) = xml_tag(block, "LATLON").split_once(':')?;
        let latitude = lat.trim().parse::<f64>().ok()? / 1_000_000.0;
        let longitude = -(lon.trim().parse::<f64>().ok()? / 1_000_000.0);
        if !(32.0..=42.5).contains(&latitude) || !(-125.0..=-114.0).contains(&longitude) {
            return None;
        }
        let reported = xml_tag(block, "LogTime").split_whitespace().collect::<Vec<_>>().join(" ");
        Some(Condition {
            id: format!("chp-{id}"),
            source: "chp",
            kind: "incident",
            severity,
            title,
            detail: if reported.is_empty() { String::new() } else { format!("Reported {reported}") },
            road: String::new(),
            place: [title_case(xml_tag(block, "Location")), xml_tag(block, "Area").to_owned()].into_iter().filter(|part| !part.is_empty()).collect::<Vec<_>>().join(", "),
            latitude: Some(latitude),
            longitude: Some(longitude),
            starts_unix: None,
            ends_unix: None,
            distance_km: None,
            bearing_deg: None,
        })
    }).collect()
}

/// National Weather Service alerts for a point.
fn parse_weather(feed: &Value) -> Vec<Condition> {
    let Some(features) = feed.get("features").and_then(Value::as_array) else { return Vec::new() };
    features
        .iter()
        .filter_map(|feature| {
            let alert = feature.get("properties")?;
            if text(alert, &["status"]) != "Actual" || text(alert, &["messageType"]) == "Cancel" {
                return None;
            }
            let event = text(alert, &["event"]);
            if event.is_empty() {
                return None;
            }
            let headline = text(alert, &["headline"]);
            Some(Condition {
                id: format!("nws-{}", text(alert, &["id"])),
                source: "nws",
                kind: "weather",
                severity: match text(alert, &["severity"]) {
                    "Extreme" | "Severe" => 3,
                    "Moderate" => 2,
                    _ => 1,
                },
                title: event.to_owned(),
                detail: if headline.is_empty() { text(alert, &["areaDesc"]).to_owned() } else { headline.to_owned() },
                road: String::new(),
                place: text(alert, &["areaDesc"]).chars().take(120).collect(),
                latitude: None,
                longitude: None,
                starts_unix: None,
                ends_unix: None,
                distance_km: None,
                bearing_deg: None,
            })
        })
        .collect()
}

static CLIENT: LazyLock<reqwest::Client> = LazyLock::new(|| {
    reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(5))
        .timeout(Duration::from_secs(20))
        // api.weather.gov asks every client to identify itself.
        .user_agent("surface-app (road conditions for riders)")
        .build()
        .unwrap_or_default()
});
type Cached = (Instant, Arc<Vec<Condition>>);
static CACHE: LazyLock<RwLock<HashMap<String, Cached>>> = LazyLock::new(|| RwLock::new(HashMap::new()));

async fn fetch_text(url: &str) -> Result<String, String> {
    let response = CLIENT.get(url).send().await.map_err(|error| error.to_string())?;
    if !response.status().is_success() {
        return Err(format!("answered {}", response.status()));
    }
    response.text().await.map_err(|error| error.to_string())
}

/// One feed, from the cache when fresh. When a refresh fails the last good
/// copy is used and `ok` is false.
async fn feed(key: String, url: String, ttl: Duration, parse: impl FnOnce(&str) -> Vec<Condition>) -> (Arc<Vec<Condition>>, bool) {
    let cached = CACHE.read().await.get(&key).cloned();
    if let Some((at, conditions)) = &cached {
        if at.elapsed() < ttl {
            return (Arc::clone(conditions), true);
        }
    }
    match fetch_text(&url).await {
        Ok(body) => {
            let conditions = Arc::new(parse(&body));
            CACHE.write().await.insert(key, (Instant::now(), Arc::clone(&conditions)));
            (conditions, true)
        }
        Err(error) => {
            tracing::warn!(feed = %key, error = %error, "road_feed_failed");
            // Keep the last good copy and don't ask again for a minute, so a
            // feed that is down isn't hit on every request.
            let conditions = cached.map(|(_, conditions)| conditions).unwrap_or_default();
            let retry_at = Instant::now().checked_sub(ttl.saturating_sub(RETRY_AFTER)).unwrap_or_else(Instant::now);
            CACHE.write().await.insert(key, (retry_at, Arc::clone(&conditions)));
            (conditions, false)
        }
    }
}

fn json_feed(body: &str, parse: impl FnOnce(&Value) -> Vec<Condition>) -> Vec<Condition> {
    serde_json::from_str::<Value>(body).map(|value| parse(&value)).unwrap_or_default()
}

/// Everything official within `radius_km` of the rider, nearest first, with
/// weather alerts (which cover the rider's area) at the top.
pub async fn nearby(latitude: f64, longitude: f64, radius_km: f64) -> Report {
    let radius_km = radius_km.clamp(1.0, MAX_RADIUS_KM);
    let now = now_unix();
    let districts = districts_near(latitude, longitude);
    let in_california = !districts.is_empty();

    let caltrans = async {
        let mut all = Vec::new();
        let mut ok = true;
        for district in &districts {
            let base = format!("https://cwwp2.dot.ca.gov/data/d{district}");
            let (closures, a) = feed(format!("lcs{district}"), format!("{base}/lcs/lcsStatusD{district:02}.json"), CALTRANS_TTL, |body| json_feed(body, |value| parse_lane_closures(value, now))).await;
            // Districts without mountain passes publish no chain-control feed,
            // so a failure there says nothing about Caltrans being reachable.
            let (chains, _) = feed(format!("cc{district}"), format!("{base}/cc/ccStatusD{district:02}.json"), CALTRANS_TTL, |body| json_feed(body, parse_chain_controls)).await;
            let (signs, c) = feed(format!("cms{district}"), format!("{base}/cms/cmsStatusD{district:02}.json"), CALTRANS_TTL, |body| json_feed(body, parse_signs)).await;
            ok &= a && c;
            all.extend(closures.iter().chain(chains.iter()).chain(signs.iter()).cloned());
        }
        (all, ok)
    };
    let chp = async {
        if !in_california {
            return (Arc::new(Vec::new()), true);
        }
        feed("chp".to_owned(), "https://media.chp.ca.gov/sa_xml/sa.xml".to_owned(), CHP_TTL, parse_chp).await
    };
    // Weather is cached per ~1 km cell so nearby riders share an answer.
    let (cell_lat, cell_lon) = ((latitude * 100.0).round() / 100.0, (longitude * 100.0).round() / 100.0);
    let weather = feed(format!("nws{cell_lat:.2},{cell_lon:.2}"), format!("https://api.weather.gov/alerts/active?point={cell_lat:.2},{cell_lon:.2}"), WEATHER_TTL, |body| json_feed(body, parse_weather));
    let ((caltrans, caltrans_ok), (chp, chp_ok), (weather, weather_ok)) = tokio::join!(caltrans, chp, weather);

    let mut located: Vec<Condition> = caltrans
        .into_iter()
        .chain(chp.iter().cloned())
        .filter_map(|mut condition| {
            let (lat, lon) = (condition.latitude?, condition.longitude?);
            let distance = distance_km(latitude, longitude, lat, lon);
            if distance > radius_km {
                return None;
            }
            condition.distance_km = Some((distance * 10.0).round() / 10.0);
            condition.bearing_deg = Some(bearing_deg(latitude, longitude, lat, lon).round());
            Some(condition)
        })
        .collect();
    located.sort_by(|a, b| a.distance_km.unwrap_or(0.0).total_cmp(&b.distance_km.unwrap_or(0.0)));
    let mut conditions: Vec<Condition> = weather.iter().cloned().collect();
    conditions.sort_by(|a, b| b.severity.cmp(&a.severity));
    conditions.extend(located);

    let note = |ok: bool| if ok { String::new() } else { "Couldn't refresh; showing the last copy, if any.".to_owned() };
    let outside = "Only covers California.".to_owned();
    Report {
        conditions,
        sources: vec![
            SourceStatus { name: "Caltrans", ok: caltrans_ok && in_california, note: if in_california { note(caltrans_ok) } else { outside.clone() } },
            SourceStatus { name: "CHP", ok: chp_ok && in_california, note: if in_california { note(chp_ok) } else { outside } },
            SourceStatus { name: "National Weather Service", ok: weather_ok, note: note(weather_ok) },
        ],
        fetched_at_unix: now,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn closure(kind: &str, start: i64, end: i64, cancelled: bool) -> Value {
        json!({"lcs": {"index": "C1-1", "location": {"travelFlowDirection": "North / South", "begin": {
            "beginLocationName": "Kent Ave", "beginNearbyPlace": "Bodega Bay", "beginLongitude": "-123.047732", "beginLatitude": "38.332587", "beginRoute": "SR-1"}},
            "closure": {"closureTimestamp": {"closureStartEpoch": start.to_string(), "closureEndEpoch": end.to_string(), "isClosureEndIndefinite": "false"},
                "typeOfClosure": kind, "typeOfWork": "Storm Damage Repairs", "estimatedDelay": "5", "lanesClosed": "1", "totalExistingLanes": "2",
                "code1098": {"isCode1098": "false"}, "code1022": {"isCode1022": if cancelled { "true" } else { "false" }}}}})
    }

    #[test]
    fn lane_closures_keep_only_what_is_active_or_about_to_start() {
        let now = 1_000_000;
        let feed = json!({"data": [
            closure("One-Way Traffic", now - 100, now + 100, false),
            closure("Full", now + 600, now + 9_000, false),
            closure("Lane", now - 9_000, now - 100, false),
            closure("Lane", now + 7_200, now + 9_000, false),
            closure("Lane", now - 100, now + 100, true),
        ]});
        let found = parse_lane_closures(&feed, now);
        assert_eq!(found.len(), 2, "ended, far-future and cancelled closures are dropped");
        assert_eq!(found[0].title, "One-way traffic control");
        assert_eq!(found[0].detail, "Storm Damage Repairs · lane 1 of 2 closed · about 5 min delay · north and southbound");
        assert_eq!((found[0].road.as_str(), found[0].place.as_str()), ("SR-1", "Kent Ave, Bodega Bay"));
        assert_eq!((found[1].title.as_str(), found[1].severity), ("Road closed soon", 3));
        assert!(parse_lane_closures(&json!({"nope": 1}), now).is_empty());
    }

    #[test]
    fn chain_controls_and_signs_skip_the_uninteresting_ones() {
        let point = |status: &str| json!({"cc": {"index": "3-ALP-89", "inService": "true", "location": {"locationName": "Luther Pass", "nearbyPlace": "Markleeville",
            "longitude": "-119.93968", "latitude": "38.787944", "route": "SR-89"}, "statusData": {"status": status, "statusDescription": "Chains required."}}});
        let chains = parse_chain_controls(&json!({"data": [point("R-0"), point("R-2")]}));
        assert_eq!(chains.len(), 1);
        assert_eq!((chains[0].title.as_str(), chains[0].severity), ("Chain control R-2", 3));

        let sign = |display: &str, line1: &str, line2: &str| json!({"cms": {"index": "7", "inService": "true", "location": {"district": "4", "nearbyPlace": "Corte Madera",
            "longitude": "-122.515881", "latitude": "37.932114", "route": "US-101"}, "message": {"display": display,
            "phase1": {"phase1Line1": line1, "phase1Line2": line2, "phase1Line3": ""}, "phase2": {"phase2Line1": "", "phase2Line2": "", "phase2Line3": ""}}}});
        let signs = parse_signs(&json!({"data": [
            sign("Blank", "", ""),
            sign("1 Page (Normal)", "PETALUMA  16 MIN", "ROHNRT PK 21 MIN"),
            sign("1 Page (Normal)", "ACCIDENT AHEAD", "LEFT LANE  BLOCKED"),
        ]}));
        assert_eq!(signs.len(), 1, "blank signs and travel-time signs are left out");
        assert_eq!(signs[0].detail, "ACCIDENT AHEAD LEFT LANE BLOCKED");
    }

    const CHP_SAMPLE: &str = r#"<?xml version="1.0" ?><State><Center ID = "SAHB"><Dispatch ID = "SACC">
        <Log ID = "261201SA0470"><LogTime>"Dec  1 2026  1:24PM"</LogTime><LogType>"1125-Traffic Hazard"</LogType>
            <Location>"Us50 W / Us50 W I80 E Con"</Location><Area>"Woodland"</Area><LATLON>"38575224:121557214"</LATLON>
            <LogDetails><details><IncidentDetail>"[1] WHI SEDAN, DRIVER JOHN"</IncidentDetail></details></LogDetails></Log>
        <Log ID = "261201SA0001"><LogTime>"Dec  1 2026  1:00PM"</LogTime><LogType>"SILVER-Missing Elderly"</LogType>
            <Location>"Somewhere"</Location><Area>"Woodland"</Area><LATLON>"38575224:121557214"</LATLON></Log>
        <Log ID = "261201SA0002"><LogTime>"Dec  1 2026  1:00PM"</LogTime><LogType>"1183-Trfc Collision-Unkn Inj"</LogType>
            <Location>"I5 N"</Location><Area>"South Sac"</Area><LATLON>"0:0"</LATLON></Log>
        <Log ID = "261201SA0003"><LogTime>"Dec  1 2026 12:10PM"</LogTime><LogType>"CLOSURE of a Road"</LogType>
            <Location>"Sr16"</Location><Area>"Woodland"</Area><LATLON>"38700000:121900000"</LATLON></Log>
        </Dispatch></Center></State>"#;

    #[test]
    fn chp_incidents_keep_type_place_and_time_but_no_dispatcher_notes() {
        let incidents = parse_chp(CHP_SAMPLE);
        assert_eq!(incidents.len(), 2, "missing-person alerts and entries without a position are dropped");
        let hazard = &incidents[0];
        assert_eq!((hazard.id.as_str(), hazard.title.as_str(), hazard.severity), ("chp-261201SA0470", "Traffic hazard", 2));
        assert_eq!(hazard.place, "Us50 W / Us50 W I80 E Con, Woodland");
        assert_eq!(hazard.detail, "Reported Dec 1 2026 1:24PM");
        assert_eq!((hazard.latitude, hazard.longitude), (Some(38.575224), Some(-121.557214)));
        assert!(!serde_json::to_string(&incidents).unwrap().contains("JOHN"));
        assert_eq!((incidents[1].title.as_str(), incidents[1].severity), ("Road closure", 3));
    }

    #[test]
    fn chp_types_get_plain_names() {
        assert_eq!(chp_kind("1183-Trfc Collision-Unkn Inj").unwrap().0, "Collision");
        assert_eq!(chp_kind("1182-Trfc Collision-No Inj").unwrap().0, "Collision, no injuries");
        assert_eq!(chp_kind("SIG Alert").unwrap(), ("SigAlert".to_owned(), 3));
        assert_eq!(chp_kind("ANIMAL-Live or Dead Animal").unwrap().0, "Animal on the road");
        assert_eq!(chp_kind("1144-Something New").unwrap().0, "Something New");
        assert!(chp_kind("MZP-Assist CT with Maintenance").is_none());
    }

    #[test]
    fn weather_alerts_keep_real_ones_and_rank_severity() {
        let alert = |status: &str, kind: &str, severity: &str| json!({"properties": {"id": "urn:1", "status": status, "messageType": kind, "event": "Wind Advisory",
            "severity": severity, "headline": "Wind Advisory until 6 PM", "areaDesc": "San Francisco Bay Shoreline"}});
        let found = parse_weather(&json!({"features": [alert("Actual", "Alert", "Moderate"), alert("Test", "Alert", "Severe"), alert("Actual", "Cancel", "Severe")]}));
        assert_eq!(found.len(), 1);
        assert_eq!((found[0].title.as_str(), found[0].severity, found[0].latitude), ("Wind Advisory", 2, None));
    }

    #[test]
    fn districts_are_picked_by_distance_and_only_in_california() {
        assert_eq!(districts_near(37.77, -122.42)[0], 4, "San Francisco is in the Oakland district");
        assert_eq!(districts_near(34.05, -118.24)[0], 7);
        assert_eq!(districts_near(37.77, -122.42).len(), 3);
        assert!(districts_near(40.71, -74.0).is_empty(), "New York gets no Caltrans feeds");
    }

    #[test]
    fn distance_and_bearing_are_sane() {
        let d = distance_km(37.7749, -122.4194, 34.0522, -118.2437);
        assert!((d - 559.0).abs() < 3.0, "San Francisco to Los Angeles is about 559 km, got {d}");
        assert!((bearing_deg(37.0, -122.0, 38.0, -122.0) - 0.0).abs() < 0.01);
        assert!((bearing_deg(37.0, -122.0, 37.0, -121.0) - 90.0).abs() < 1.0);
    }
}
