//! Place search for the Ride page: type-ahead suggestions, "near me" category
//! search, and the full search on submit.
//!
//! Sources, all key-free and all asked from the server so the map services
//! never see the rider's device:
//! - **Photon** (photon.komoot.io, OpenStreetMap data) for type-ahead. It is
//!   built for search-as-you-type and takes a position to bias results.
//!   Nominatim's usage policy forbids autocomplete, so it is not used for that.
//! - **Overpass** (OpenStreetMap's query service) for "gas near me" style
//!   searches, which need "everything tagged X within R metres", something
//!   neither geocoder does well.
//! - **Nominatim** only on form submit (throttled to one request a second),
//!   merged with Photon so both street addresses and businesses are found.
//!
//! Both public services ask for fair use: an identifying User-Agent (the
//! shared client sends one), caching, and no hammering. Every answer is
//! cached, identical lookups in flight are shared, and the number of
//! simultaneous upstream requests is capped. Nothing the rider types or
//! their coordinates are logged.

use crate::road_conditions::distance_km;
use crate::web_tools::{cached_lookup, fetch_json_as, truncate_chars, wait_for_search_turn};
use serde_json::{json, Value};
use std::time::Duration;

/// How many suggestions a type-ahead call returns.
pub const MAX_SUGGESTIONS: usize = 8;
/// How many places a "near me" search returns.
pub const MAX_NEARBY: usize = 10;
/// How many results the full search returns.
const MAX_SEARCH: usize = 8;

/// A type-ahead call that hasn't answered by now is given up on, so typing
/// never waits on a slow service.
const SUGGEST_BUDGET: Duration = Duration::from_millis(2500);
/// The full search is allowed a little longer; the rider pressed Enter.
const SEARCH_BUDGET: Duration = Duration::from_secs(5);
const SUGGEST_TTL: Duration = Duration::from_secs(10 * 60);
const NEARBY_TTL: Duration = Duration::from_secs(5 * 60);
/// Only this many requests to the public services at once, whatever the
/// riders do. Cached and shared lookups don't count.
const MAX_UPSTREAM_AT_ONCE: usize = 4;

/// How this app names itself to the map services, as their usage policies ask.
const AGENT: &str = "SurfaceRide/1.0 (+https://surface-marie.fly.dev)";
const PHOTON: &str = "https://photon.komoot.io/api/";
/// Public Overpass servers. They come and go (some answer with database
/// errors, some are slow), so the next one is started if the first hasn't
/// answered after a short wait, and the first good answer wins.
const OVERPASS_MIRRORS: [&str; 2] = ["https://overpass.openstreetmap.fr/api/interpreter", "https://overpass-api.de/api/interpreter"];
const OVERPASS_STAGGER: Duration = Duration::from_millis(2500);
const OVERPASS_BUDGET: Duration = Duration::from_secs(9);

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Business,
    Address,
    Street,
    Place,
    City,
}

/// One address, street, city or business, in the shape the Ride page reads.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Suggestion {
    /// The short title: "Chevron", "1600 Mission Blvd".
    pub name: String,
    /// The rest: "Monterey Road, San Jose, California".
    pub detail: String,
    pub kind: Kind,
    /// A simple lowercase tag for businesses (`fuel`, `cafe`, ...); null otherwise.
    pub category: Option<String>,
    pub latitude: f64,
    pub longitude: f64,
    /// From the rider's position when it was given.
    pub distance_km: Option<f64>,
}

// ---------------------------------------------------------------------------
// Input checks
// ---------------------------------------------------------------------------

/// The query as typed, trimmed, if it is long enough and plain text.
pub fn clean_query(raw: &str, min_chars: usize) -> Result<String, String> {
    let query = raw.trim();
    let length = query.chars().count();
    if !(min_chars..=120).contains(&length) || query.chars().any(char::is_control) {
        return Err(format!("Type at least {min_chars} letters of an address or place."));
    }
    Ok(query.to_owned())
}

/// Lowercase, single spaces: so "Chev " and "chev" share a cache entry.
fn normalise(query: &str) -> String {
    query.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase()
}

/// Positions are rounded for cache keys: about 11 km at 0.1 degrees.
fn cell(position: Option<(f64, f64)>, step: f64) -> String {
    match position {
        Some((lat, lon)) => format!("{:.0}:{:.0}", (lat / step).round(), (lon / step).round()),
        None => "none".to_owned(),
    }
}

// ---------------------------------------------------------------------------
// Upstream limit
// ---------------------------------------------------------------------------

static UPSTREAM: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(MAX_UPSTREAM_AT_ONCE);

// ---------------------------------------------------------------------------
// Type-ahead (Photon)
// ---------------------------------------------------------------------------

/// Suggestions for what the rider has typed so far. Never an error: when the
/// source is down the list is empty and `note` says why, so a type-ahead
/// doesn't flash errors at someone mid-word.
pub async fn suggest(query: &str, near: Option<(f64, f64)>) -> Value {
    let normalised = normalise(query);
    let key = format!("suggest:{normalised}:{}", cell(near, 0.1));
    let lookup_query = normalised.clone();
    let value = cached_lookup(key, SUGGEST_TTL, ok_value, async move {
        let Ok(_slot) = UPSTREAM.try_acquire() else { return json!({"error": "busy"}) };
        match photon(&lookup_query, near, SUGGEST_BUDGET).await {
            Ok(found) => json!({"suggestions": found}),
            Err(message) => json!({"error": message}),
        }
    })
    .await;
    suggest_reply(&value, &normalised, near)
}

/// The reply for a lookup result: the ranked list, or, when the source
/// failed, an empty list with a note (a type-ahead shouldn't flash errors).
fn suggest_reply(value: &Value, normalised: &str, near: Option<(f64, f64)>) -> Value {
    if value.get("error").is_some() {
        return json!({"suggestions": [], "note": "Suggestions aren't available right now. You can still search."});
    }
    let found: Vec<Suggestion> = serde_json::from_value(value["suggestions"].clone()).unwrap_or_default();
    json!({"suggestions": rank(found, normalised, near, MAX_SUGGESTIONS)})
}

fn ok_value(value: &Value) -> bool {
    value.get("error").is_none()
}

async fn photon(query: &str, near: Option<(f64, f64)>, budget: Duration) -> Result<Vec<Suggestion>, String> {
    // More than are shown, because de-duplication and ranking thin them out.
    let mut url = format!("{PHOTON}?q={}&limit=14&lang=en", urlencoding::encode(query));
    if let Some((lat, lon)) = near {
        url.push_str(&format!("&lat={lat:.4}&lon={lon:.4}"));
    }
    let value = fetch_json_as(&url, budget, AGENT).await?;
    Ok(parse_photon(&value))
}

/// Read Photon's GeoJSON into suggestions, dropping rows without a usable
/// name or position.
fn parse_photon(value: &Value) -> Vec<Suggestion> {
    let mut found = Vec::new();
    for feature in value.get("features").and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default() {
        let props = &feature["properties"];
        let text = |key: &str| props.get(key).and_then(Value::as_str).map(str::trim).filter(|t| !t.is_empty());
        let coords = feature["geometry"]["coordinates"].as_array();
        let (Some(longitude), Some(latitude)) = (coords.and_then(|c| c.first()).and_then(Value::as_f64), coords.and_then(|c| c.get(1)).and_then(Value::as_f64)) else { continue };
        if !valid_position(latitude, longitude) {
            continue;
        }
        let (key, value_tag, layer) = (text("osm_key").unwrap_or(""), text("osm_value").unwrap_or(""), text("type").unwrap_or(""));
        let street_line = match (text("housenumber"), text("street")) {
            (Some(number), Some(street)) => Some(format!("{number} {street}")),
            (None, Some(street)) => Some(street.to_owned()),
            _ => None,
        };
        let kind = photon_kind(key, layer, text("housenumber").is_some(), text("name").is_some());
        let name = match (text("name"), kind) {
            (Some(name), _) => name.to_owned(),
            // An address with no name is titled by its number and street.
            (None, Kind::Address) => match &street_line {
                Some(line) => line.clone(),
                None => continue,
            },
            _ => continue,
        };
        // Where it is: the street (for things that sit on one), then town, state.
        let mut parts: Vec<String> = Vec::new();
        if matches!(kind, Kind::Business | Kind::Place) || (kind == Kind::Address && text("name").is_some()) {
            parts.extend(street_line.clone());
        }
        for part in [text("district"), text("city"), text("county").filter(|_| text("city").is_none()), text("state")].into_iter().flatten() {
            if !parts.iter().any(|seen| seen == part) && part != name {
                parts.push(part.to_owned());
            }
        }
        if let Some(country) = text("country").filter(|c| *c != "United States") {
            parts.push(country.to_owned());
        }
        let category = (kind == Kind::Business).then(|| category_of(key, value_tag));
        found.push(Suggestion {
            name: truncate_chars(&name, 80).0,
            detail: truncate_chars(&parts.join(", "), 140).0,
            kind,
            category,
            latitude,
            longitude,
            distance_km: None,
        });
    }
    found
}

fn valid_position(latitude: f64, longitude: f64) -> bool {
    latitude.is_finite() && longitude.is_finite() && latitude.abs() <= 90.0 && longitude.abs() <= 180.0
}

/// What sort of thing a Photon row is, from its OSM key and Photon's layer.
fn photon_kind(osm_key: &str, layer: &str, has_house_number: bool, has_name: bool) -> Kind {
    match layer {
        "street" => Kind::Street,
        "city" | "locality" | "district" | "county" | "state" | "country" => Kind::City,
        _ if osm_key == "place" => Kind::City,
        "house" if has_house_number && !has_name && matches!(osm_key, "building" | "place" | "addr") => Kind::Address,
        _ if is_business_key(osm_key) => Kind::Business,
        _ if has_house_number && !has_name => Kind::Address,
        _ => Kind::Place,
    }
}

fn is_business_key(osm_key: &str) -> bool {
    matches!(osm_key, "amenity" | "shop" | "tourism" | "craft" | "office" | "healthcare")
}

/// A simple tag for a business from its OSM key and value.
fn category_of(osm_key: &str, osm_value: &str) -> String {
    let tag = match (osm_key, osm_value) {
        (_, "fuel") => "fuel",
        (_, "restaurant" | "fast_food" | "food_court") => "restaurant",
        (_, "cafe") => "cafe",
        ("shop", "motorcycle" | "motorcycle_repair") => "motorcycle_shop",
        ("amenity", "motorcycle_rental" | "motorcycle_parking") => "motorcycle_shop",
        ("tourism", "hotel" | "motel" | "hostel" | "guest_house" | "apartment" | "resort") => "lodging",
        (_, "parking" | "parking_space") => "parking",
        (_, "hospital" | "clinic" | "doctors" | "emergency_room") => "hospital",
        (_, "supermarket") => "supermarket",
        (_, "charging_station") => "charging",
        (_, other) if !other.is_empty() => other,
        (other, _) => other,
    };
    tag.chars().map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_lowercase() } else { '_' }).collect()
}

// ---------------------------------------------------------------------------
// Ranking and de-duplication
// ---------------------------------------------------------------------------

/// Put the best matches first: exact name, then results where every typed
/// word starts a word of the title, then of the title or place line, then the rest; nearest first within
/// each when the rider's position is known (otherwise the source's own order,
/// which already favours well-known places). Drops repeats and fills in
/// `distance_km`.
fn rank(found: Vec<Suggestion>, query: &str, near: Option<(f64, f64)>, limit: usize) -> Vec<Suggestion> {
    let words: Vec<&str> = query.split_whitespace().collect();
    // (tier, distance, source order, the place)
    type Scored = (u8, f64, usize, Suggestion);
    let mut scored: Vec<Scored> = Vec::new();
    for (order, mut item) in found.into_iter().enumerate() {
        item.distance_km = near.map(|(lat, lon)| (distance_km(lat, lon, item.latitude, item.longitude) * 100.0).round() / 100.0);
        let name = item.name.to_lowercase();
        let haystack = format!("{name} {}", item.detail.to_lowercase());
        let matches = |text: &str| words.iter().all(|word| text.split(|c: char| !c.is_alphanumeric()).any(|w| word_matches(word, w)));
        // A match in the title beats one only in the town or street line.
        let tier = if name == query || (item.kind == Kind::Address && query.starts_with(&name)) {
            0
        } else if matches(&name) {
            1
        } else if matches(&haystack) {
            2
        } else {
            3
        };
        scored.push((tier, item.distance_km.unwrap_or(0.0), order, item));
    }
    // With no position every distance is 0, so the sort keeps source order.
    scored.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.total_cmp(&b.1)).then(a.2.cmp(&b.2)));
    let mut kept: Vec<Suggestion> = Vec::new();
    for (_, _, _, item) in scored {
        if !kept.iter().any(|seen| same_place(seen, &item)) {
            kept.push(item);
        }
        if kept.len() == limit {
            break;
        }
    }
    kept
}

/// Street-type abbreviations riders type, and what they stand for.
const ABBREVIATIONS: [(&str, &str); 10] = [
    ("blvd", "boulevard"),
    ("st", "street"),
    ("ave", "avenue"),
    ("rd", "road"),
    ("dr", "drive"),
    ("ln", "lane"),
    ("hwy", "highway"),
    ("pkwy", "parkway"),
    ("ct", "court"),
    ("fwy", "freeway"),
];

/// Does the typed `word` start `candidate`, or abbreviate it ("mission bl"
/// finds "Mission Boulevard", "mission blvd" too)?
fn word_matches(word: &str, candidate: &str) -> bool {
    candidate.starts_with(word) || ABBREVIATIONS.iter().any(|(short, full)| candidate == *full && word.len() >= 2 && short.starts_with(word))
}

/// The same name within about 150 m, or the same spot to the metre-ish,
/// is one place listed twice (a building and its shop, two data sources).
fn same_place(a: &Suggestion, b: &Suggestion) -> bool {
    let apart_m = distance_km(a.latitude, a.longitude, b.latitude, b.longitude) * 1000.0;
    let same_name = a.name.eq_ignore_ascii_case(&b.name) || a.name.to_lowercase() == b.name.to_lowercase();
    (same_name && apart_m < 150.0) || apart_m < 8.0 && a.kind == b.kind
}

// ---------------------------------------------------------------------------
// Full search on submit (Photon + Nominatim)
// ---------------------------------------------------------------------------

/// Addresses and businesses matching what the rider typed. Photon finds
/// businesses and streets; Nominatim (throttled to one request a second, as
/// its policy asks) is better at full street addresses. Either may fail; only
/// both failing is an error.
pub async fn search(query: &str, near: Option<(f64, f64)>) -> Result<Vec<Suggestion>, String> {
    let normalised = normalise(query);
    let key = format!("search:{normalised}:{}", cell(near, 0.1));
    let lookup_query = query.to_owned();
    let value = cached_lookup(key, SUGGEST_TTL, ok_value, async move {
        let (from_photon, from_nominatim) = tokio::join!(
            async {
                let _slot = UPSTREAM.acquire().await.ok()?;
                photon(&lookup_query, near, SEARCH_BUDGET).await.ok()
            },
            async {
                let _slot = UPSTREAM.acquire().await.ok()?;
                nominatim(&lookup_query, near).await.ok()
            }
        );
        match (from_photon, from_nominatim) {
            (None, None) => json!({"error": "The address search isn't answering right now."}),
            (a, b) => {
                let mut all = a.unwrap_or_default();
                all.extend(b.unwrap_or_default());
                json!({"suggestions": all})
            }
        }
    })
    .await;
    if let Some(message) = value.get("error").and_then(Value::as_str) {
        return Err(message.to_owned());
    }
    let found: Vec<Suggestion> = serde_json::from_value(value["suggestions"].clone()).unwrap_or_default();
    Ok(rank(found, &normalised, near, MAX_SEARCH))
}

async fn nominatim(query: &str, near: Option<(f64, f64)>) -> Result<Vec<Suggestion>, String> {
    let mut url = format!("https://nominatim.openstreetmap.org/search?q={}&format=jsonv2&limit=6", urlencoding::encode(query));
    if let Some((lat, lon)) = near {
        // Prefer matches in the rider's region, without excluding the rest.
        url.push_str(&format!("&viewbox={:.2},{:.2},{:.2},{:.2}&bounded=0", lon - 1.5, lat + 1.5, lon + 1.5, lat - 1.5));
    }
    wait_for_search_turn().await;
    let value = fetch_json_as(&url, SEARCH_BUDGET + Duration::from_secs(3), AGENT).await?;
    Ok(parse_nominatim(&value))
}

/// Read Nominatim's `jsonv2` answer.
fn parse_nominatim(value: &Value) -> Vec<Suggestion> {
    let mut found: Vec<Suggestion> = Vec::new();
    for row in value.as_array().map(Vec::as_slice).unwrap_or_default() {
        let number = |key: &str| row.get(key).and_then(Value::as_str).and_then(|text| text.parse::<f64>().ok());
        let (Some(latitude), Some(longitude)) = (number("lat"), number("lon")) else { continue };
        if !valid_position(latitude, longitude) {
            continue;
        }
        let full = row.get("display_name").and_then(Value::as_str).unwrap_or("").trim();
        let mut parts = full.split(", ").map(str::trim).filter(|part| !part.is_empty());
        let Some(first) = parts.next() else { continue };
        let mut rest: Vec<&str> = parts.collect();
        // "1600, Some Avenue, ...": a house number belongs with its street.
        let numbered = first.chars().all(|c| c.is_ascii_digit() || c == '-') && !rest.is_empty();
        let name = if numbered { format!("{first} {}", rest.remove(0)) } else { first.to_owned() };
        // Drop the county, postcode and country noise from the detail.
        rest.retain(|part| !part.ends_with(" County") && *part != "United States" && !part.chars().all(|c| c.is_ascii_digit() || c == '-'));
        let (category, osm_type) = (row["category"].as_str().unwrap_or(""), row["type"].as_str().unwrap_or(""));
        let kind = match (category, row["addresstype"].as_str().unwrap_or("")) {
            _ if numbered => Kind::Address,
            ("highway", _) => Kind::Street,
            ("boundary" | "place", _) => Kind::City,
            (_, "city" | "town" | "village" | "hamlet" | "suburb" | "state" | "county") => Kind::City,
            (key, _) if is_business_key(key) => Kind::Business,
            _ => Kind::Place,
        };
        let category = (kind == Kind::Business).then(|| category_of(category, osm_type));
        found.push(Suggestion {
            name: truncate_chars(&name, 80).0,
            detail: truncate_chars(&rest.join(", "), 140).0,
            kind,
            category,
            latitude,
            longitude,
            distance_km: None,
        });
    }
    found
}

// ---------------------------------------------------------------------------
// "Near me" category search (Overpass)
// ---------------------------------------------------------------------------

/// What the quick buttons ask for, and how to find it in OpenStreetMap.
struct Category {
    name: &'static str,
    /// Overpass tag filters (every one must match).
    filters: &'static str,
    /// The tag the page shows, and the title for an unnamed one.
    tag: &'static str,
    fallback_name: &'static str,
    /// Search radii in metres; the next is tried only if too little was found.
    /// Gas and food are everywhere in the Bay Area; motorcycle shops and
    /// hotels are further apart, so their search starts wider.
    radii_m: [u32; 3],
    /// Enough found at a radius to stop widening.
    enough: usize,
}

const DENSE: ([u32; 3], usize) = ([3_000, 10_000, 30_000], 3);
const SPARSE: ([u32; 3], usize) = ([10_000, 30_000, 60_000], 2);

const CATEGORIES: [Category; 6] = [
    Category { name: "fuel", filters: r#"["amenity"="fuel"]"#, tag: "fuel", fallback_name: "Gas station", radii_m: DENSE.0, enough: DENSE.1 },
    Category { name: "food", filters: r#"["amenity"~"^(restaurant|fast_food|food_court)$"]"#, tag: "restaurant", fallback_name: "Restaurant", radii_m: DENSE.0, enough: DENSE.1 },
    Category { name: "coffee", filters: r#"["amenity"="cafe"]"#, tag: "cafe", fallback_name: "Cafe", radii_m: DENSE.0, enough: DENSE.1 },
    Category { name: "motorcycle", filters: r#"["shop"~"^(motorcycle|motorcycle_repair)$"]"#, tag: "motorcycle_shop", fallback_name: "Motorcycle shop", radii_m: SPARSE.0, enough: SPARSE.1 },
    Category { name: "lodging", filters: r#"["tourism"~"^(hotel|motel|hostel|guest_house)$"]"#, tag: "lodging", fallback_name: "Lodging", radii_m: SPARSE.0, enough: SPARSE.1 },
    // Private and customers-only lots are no use to a rider passing through.
    Category { name: "parking", filters: r#"["amenity"="parking"]["access"!~"^(private|customers|permit|delivery)$"]"#, tag: "parking", fallback_name: "Parking", radii_m: DENSE.0, enough: DENSE.1 },
];

pub fn is_category(name: &str) -> bool {
    CATEGORIES.iter().any(|c| c.name == name)
}

/// The nearest places of a category, nearest first. `Err` only when the
/// source can't be reached.
pub async fn nearby(category: &str, position: (f64, f64)) -> Result<Vec<Suggestion>, String> {
    let Some(spec) = CATEGORIES.iter().find(|c| c.name == category) else { return Err("Unknown category.".to_owned()) };
    // Searched from the middle of a ~2 km cell so riders in the same area
    // share one cached answer; distances are then worked out from the rider.
    let centre = (round_to(position.0, 0.02), round_to(position.1, 0.02));
    let key = format!("nearby:{category}:{:.2}:{:.2}", centre.0, centre.1);
    let value = cached_lookup(key, NEARBY_TTL, ok_value, async move {
        let Ok(_slot) = UPSTREAM.try_acquire() else { return json!({"error": "The place search is busy. Try again in a moment."}) };
        let deadline = tokio::time::Instant::now() + OVERPASS_BUDGET;
        let mut best: Vec<Suggestion> = Vec::new();
        for radius in spec.radii_m {
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            if remaining < Duration::from_millis(500) {
                break;
            }
            match overpass(&overpass_query(spec, centre, radius), remaining).await {
                Ok(reply) => {
                    best = parse_overpass(&reply, spec);
                    if best.len() >= spec.enough {
                        break;
                    }
                }
                // Out of time or sources: keep what an earlier radius found.
                Err(message) if best.is_empty() => return json!({"error": message}),
                Err(_) => break,
            }
        }
        json!({"suggestions": best})
    })
    .await;
    if let Some(message) = value.get("error").and_then(Value::as_str) {
        return Err(message.to_owned());
    }
    let found: Vec<Suggestion> = serde_json::from_value(value["suggestions"].clone()).unwrap_or_default();
    // Words are irrelevant here, so only distance orders them.
    Ok(rank(found, "", Some(position), MAX_NEARBY))
}

fn round_to(value: f64, step: f64) -> f64 {
    (value / step).round() * step
}

fn overpass_query(spec: &Category, centre: (f64, f64), radius_m: u32) -> String {
    format!("[out:json][timeout:8];nwr{}(around:{radius_m},{:.4},{:.4});out center 60;", spec.filters, centre.0, centre.1)
}

/// Ask the Overpass servers, starting the next one if the first is slow, and
/// taking the first good answer. An answer that is really an error page, or a
/// runtime error inside JSON, counts as a failure.
async fn overpass(query: &str, budget: Duration) -> Result<Value, String> {
    use futures_util::FutureExt;
    let attempts = OVERPASS_MIRRORS.iter().enumerate().map(|(index, mirror)| {
        let url = format!("{mirror}?data={}", urlencoding::encode(query));
        async move {
            tokio::time::sleep(OVERPASS_STAGGER * index as u32).await;
            let reply = fetch_json_as(&url, budget, AGENT).await.inspect_err(|message| tracing::warn!(mirror = index, %message, "overpass_attempt_failed"))?;
            if reply.get("elements").is_none() || reply["remark"].as_str().is_some_and(|remark| remark.contains("error")) {
                return Err("The place search had a problem.".to_owned());
            }
            Ok(reply)
        }
        .boxed()
    });
    match tokio::time::timeout(budget, futures_util::future::select_ok(attempts)).await {
        Ok(Ok((reply, _))) => Ok(reply),
        _ => Err("The place search isn't answering right now.".to_owned()),
    }
}

/// Read Overpass elements (with `out center`) into suggestions.
fn parse_overpass(reply: &Value, spec: &Category) -> Vec<Suggestion> {
    let mut found = Vec::new();
    for element in reply.get("elements").and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default() {
        let (latitude, longitude) = match (element["lat"].as_f64(), element["lon"].as_f64()) {
            (Some(lat), Some(lon)) => (lat, lon),
            _ => match (element["center"]["lat"].as_f64(), element["center"]["lon"].as_f64()) {
                (Some(lat), Some(lon)) => (lat, lon),
                _ => continue,
            },
        };
        if !valid_position(latitude, longitude) {
            continue;
        }
        let tags = &element["tags"];
        let tag = |key: &str| tags.get(key).and_then(Value::as_str).map(str::trim).filter(|t| !t.is_empty());
        let name = tag("name").or_else(|| tag("brand")).or_else(|| tag("operator")).unwrap_or(spec.fallback_name);
        let street = match (tag("addr:housenumber"), tag("addr:street")) {
            (Some(number), Some(street)) => Some(format!("{number} {street}")),
            (None, Some(street)) => Some(street.to_owned()),
            _ => None,
        };
        let detail: Vec<String> = [street, tag("addr:city").map(str::to_owned)].into_iter().flatten().collect();
        found.push(Suggestion {
            name: truncate_chars(name, 80).0,
            detail: truncate_chars(&detail.join(", "), 140).0,
            kind: Kind::Business,
            category: Some(spec.tag.to_owned()),
            latitude,
            longitude,
            distance_km: None,
        });
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    // Trimmed from real Photon answers for "chev" near San Jose.
    fn photon_chev() -> Value {
        json!({"type":"FeatureCollection","features":[
            {"type":"Feature","properties":{"osm_type":"W","osm_id":8970493,"osm_key":"highway","osm_value":"residential","type":"street","name":"Chevalier Drive","city":"San Jose","county":"Santa Clara","state":"California","country":"United States","postcode":"95124"},"geometry":{"type":"Point","coordinates":[-121.915952,37.2400689]}},
            {"type":"Feature","properties":{"osm_type":"W","osm_key":"amenity","osm_value":"fuel","type":"house","name":"Chevron","street":"Horning Street","district":"Luna Park","city":"San Jose","county":"Santa Clara","state":"California","country":"United States","postcode":"95112"},"geometry":{"type":"Point","coordinates":[-121.8919104,37.3620259]}},
            {"type":"Feature","properties":{"osm_type":"N","osm_key":"amenity","osm_value":"car_wash","type":"house","name":"Chevron","street":"Oakland Road","city":"San Jose","state":"California","country":"United States"},"geometry":{"type":"Point","coordinates":[-121.8921424,37.3623071]}},
            {"type":"Feature","properties":{"osm_type":"N","osm_id":1,"osm_key":"shop","osm_value":"convenience","type":"house","housenumber":"2252","name":"Chevron","street":"Lincoln Avenue","city":"San Jose","state":"CA","country":"United States"},"geometry":{"type":"Point","coordinates":[-121.9,37.3]}},
            {"type":"Feature","properties":{"osm_type":"N","osm_id":2,"osm_key":"highway","osm_value":"bus_stop","type":"other","country":"United States"},"geometry":{"type":"Point","coordinates":[-121.9,37.3]}},
            {"type":"Feature","properties":{"name":"Broken","type":"house"},"geometry":{"type":"Point","coordinates":["x",37.3]}}
        ]})
    }

    #[test]
    fn photon_rows_become_suggestions_with_kind_and_category() {
        let found = parse_photon(&photon_chev());
        assert_eq!(found.len(), 4, "rows with no name or a bad position are dropped");
        assert_eq!((found[0].name.as_str(), found[0].kind, found[0].category.clone()), ("Chevalier Drive", Kind::Street, None));
        assert_eq!(found[0].detail, "San Jose, California");
        assert_eq!((found[1].kind, found[1].category.as_deref()), (Kind::Business, Some("fuel")));
        assert_eq!(found[1].detail, "Horning Street, Luna Park, San Jose, California");
        assert_eq!(found[2].category.as_deref(), Some("car_wash"));
        assert_eq!(found[3].detail, "2252 Lincoln Avenue, San Jose, CA");
        assert!((found[1].latitude - 37.3620259).abs() < 1e-9 && (found[1].longitude + 121.8919104).abs() < 1e-9, "Photon sends longitude first");
    }

    #[test]
    fn an_unnamed_house_is_titled_by_its_number_and_street() {
        let reply = json!({"features":[{"properties":{"osm_key":"building","osm_value":"yes","type":"house","housenumber":"1600","street":"Broadway","city":"Oakland","state":"California","country":"United States"},"geometry":{"coordinates":[-122.27,37.81]}}]});
        let found = parse_photon(&reply);
        assert_eq!((found[0].name.as_str(), found[0].kind), ("1600 Broadway", Kind::Address));
        assert_eq!(found[0].detail, "Oakland, California");
    }

    #[test]
    fn cities_are_cities_and_foreign_places_name_their_country() {
        let reply = json!({"features":[
            {"properties":{"osm_key":"place","osm_value":"city","type":"city","name":"Oakland","county":"Alameda County","state":"California","country":"United States"},"geometry":{"coordinates":[-122.27,37.80]}},
            {"properties":{"osm_key":"place","osm_value":"city","type":"city","name":"Vancouver","state":"British Columbia","country":"Canada"},"geometry":{"coordinates":[-123.1,49.2]}}]});
        let found = parse_photon(&reply);
        assert_eq!(found[0].kind, Kind::City);
        assert_eq!(found[0].detail, "Alameda County, California");
        assert_eq!(found[1].detail, "British Columbia, Canada");
    }

    #[test]
    fn nothing_readable_gives_an_empty_list() {
        assert!(parse_photon(&json!({"message": "bad"})).is_empty());
        assert!(parse_photon(&Value::Null).is_empty());
        assert!(parse_nominatim(&json!({"error": "x"})).is_empty());
    }

    #[test]
    fn categories_map_to_simple_lowercase_tags() {
        assert_eq!(category_of("amenity", "fuel"), "fuel");
        assert_eq!(category_of("amenity", "fast_food"), "restaurant");
        assert_eq!(category_of("shop", "motorcycle"), "motorcycle_shop");
        assert_eq!(category_of("tourism", "motel"), "lodging");
        assert_eq!(category_of("amenity", "Car Wash"), "car_wash");
    }

    fn here() -> Option<(f64, f64)> {
        Some((37.3382, -121.8863)) // downtown San Jose
    }

    #[test]
    fn nearer_matches_come_first_and_distance_is_filled_in() {
        let ranked = rank(parse_photon(&photon_chev()), "chev", here(), 8);
        // Chevalier Drive is ~15 km away; the Chevrons are closer.
        assert_eq!(ranked.last().map(|s| s.name.as_str()), Some("Chevalier Drive"));
        assert!(ranked.iter().all(|s| s.distance_km.is_some()));
        assert!(ranked[0].distance_km <= ranked[1].distance_km);
    }

    #[test]
    fn without_a_position_the_sources_order_is_kept_and_distance_is_null() {
        let ranked = rank(parse_photon(&photon_chev()), "chev", None, 8);
        assert_eq!(ranked[0].name, "Chevalier Drive");
        assert!(ranked.iter().all(|s| s.distance_km.is_none()));
    }

    #[test]
    fn an_exact_name_beats_nearer_partial_matches_and_repeats_are_dropped() {
        let near = |name: &str, lat: f64| Suggestion { name: name.into(), detail: "".into(), kind: Kind::City, category: None, latitude: lat, longitude: -121.9, distance_km: None };
        let ranked = rank(vec![near("San Francisco Street", 37.34), near("San Francisco", 37.77), near("San Francisco", 37.7701)], "san francisco", here(), 8);
        assert_eq!(ranked.len(), 2, "the same name twice within 150 m is one place");
        assert_eq!(ranked[0].name, "San Francisco");
    }

    #[test]
    fn a_typed_street_address_beats_businesses_on_the_same_street() {
        let item = |name: &str, kind| Suggestion { name: name.into(), detail: "Oakland, California".into(), kind, category: None, latitude: 37.81, longitude: -122.27, distance_km: None };
        let found = vec![item("NUG", Kind::Business), item("1600 Broadway", Kind::Address)];
        // Different spots, so neither is a repeat of the other.
        let found: Vec<_> = found.into_iter().enumerate().map(|(i, mut s)| { s.latitude += i as f64 * 0.01; s }).collect();
        assert_eq!(rank(found, "1600 broadway oakland", None, 8)[0].name, "1600 Broadway");
    }

    #[test]
    fn words_must_each_start_a_word_of_the_result() {
        let item = |name: &str| Suggestion { name: name.into(), detail: "Fremont, California".into(), kind: Kind::Street, category: None, latitude: 37.5, longitude: -122.0, distance_km: None };
        let ranked = rank(vec![item("Mission College"), item("Mission Boulevard")], "mission bl", None, 8);
        assert_eq!(ranked[0].name, "Mission Boulevard");
    }

    #[test]
    fn queries_are_checked_and_normalised() {
        assert_eq!(clean_query("  chev ", 2).as_deref(), Ok("chev"));
        assert!(clean_query("c", 2).is_err());
        assert!(clean_query(&"x".repeat(121), 2).is_err());
        assert!(clean_query("ab\ncd", 2).is_err());
        assert_eq!(normalise("  Mission   BL "), "mission bl");
        assert_eq!(cell(Some((37.33, -121.89)), 0.1), cell(Some((37.34, -121.88)), 0.1));
        assert_ne!(cell(Some((37.33, -121.89)), 0.1), cell(Some((37.46, -121.89)), 0.1));
    }

    #[test]
    fn nominatim_rows_are_cleaned_and_typed() {
        let reply = json!([
            {"lat":"37.5437281","lon":"-122.0133697","category":"amenity","type":"fuel","addresstype":"amenity","name":"Chevron","display_name":"Chevron, 37631;37635, Blacow Road, Mattos, Fremont, Alameda County, California, 94560, United States"},
            {"lat":"37.8044557","lon":"-122.2713560","category":"boundary","type":"administrative","addresstype":"city","name":"Oakland","display_name":"Oakland, Alameda County, California, United States"},
            {"lat":"37.81","lon":"-122.27","category":"building","type":"yes","addresstype":"building","name":"","display_name":"1600, Broadway, Downtown, Oakland, Alameda County, California, 94612, United States"},
            {"lat":"north","lon":"-122.27","display_name":"Broken"}]);
        let found = parse_nominatim(&reply);
        assert_eq!(found.len(), 3);
        assert_eq!((found[0].kind, found[0].category.as_deref()), (Kind::Business, Some("fuel")));
        assert_eq!(found[0].detail, "37631;37635, Blacow Road, Mattos, Fremont, California");
        assert_eq!(found[1].kind, Kind::City);
        assert_eq!((found[2].name.as_str(), found[2].kind), ("1600 Broadway", Kind::Address));
        assert_eq!(found[2].detail, "Downtown, Oakland, California");
    }

    // Trimmed from a real Overpass answer for fuel near Fremont.
    fn overpass_fuel() -> Value {
        json!({"version":0.6,"elements":[
            {"type":"node","id":340151574,"lat":37.5665390,"lon":-122.0227705,"tags":{"addr:city":"Fremont","addr:housenumber":"35900","addr:street":"Fremont Boulevard","amenity":"fuel","brand":"Arco","name":"Arco"}},
            {"type":"way","id":5,"center":{"lat":37.5600,"lon":-122.0100},"tags":{"amenity":"fuel","brand":"Shell"}},
            {"type":"node","id":6,"lat":37.5,"lon":-122.0,"tags":{"amenity":"fuel"}},
            {"type":"node","id":7,"tags":{"amenity":"fuel"}}]})
    }

    #[test]
    fn overpass_elements_become_nearby_places_named_even_when_untagged() {
        let spec = CATEGORIES.iter().find(|c| c.name == "fuel").unwrap();
        let found = parse_overpass(&overpass_fuel(), spec);
        assert_eq!(found.len(), 3, "an element with no position is dropped");
        assert_eq!((found[0].name.as_str(), found[0].detail.as_str()), ("Arco", "35900 Fremont Boulevard, Fremont"));
        assert_eq!(found[1].name, "Shell", "an unnamed station is called by its brand");
        assert_eq!(found[2].name, "Gas station");
        assert!(found.iter().all(|s| s.kind == Kind::Business && s.category.as_deref() == Some("fuel")));
        let ranked = rank(found, "", Some((37.5483, -121.9886)), MAX_NEARBY);
        assert_eq!(ranked[0].name, "Shell", "nearest first");
    }

    #[test]
    fn every_category_builds_a_bounded_query() {
        for spec in &CATEGORIES {
            let query = overpass_query(spec, (37.5483, -121.9886), 4000);
            assert!(query.starts_with("[out:json][timeout:8];nwr[") && query.contains("(around:4000,37.5483,-121.9886)") && query.ends_with("out center 60;"), "{query}");
        }
        assert!(is_category("coffee") && !is_category("bank"));
    }

    #[test]
    fn suggestions_serialise_in_the_documented_shape() {
        let item = Suggestion { name: "Chevron".into(), detail: "Fremont, California".into(), kind: Kind::Business, category: Some("fuel".into()), latitude: 37.5, longitude: -122.0, distance_km: None };
        assert_eq!(
            serde_json::to_value(&item).unwrap(),
            json!({"name":"Chevron","detail":"Fremont, California","kind":"business","category":"fuel","latitude":37.5,"longitude":-122.0,"distance_km":null})
        );
    }

    #[test]
    fn a_failed_source_gives_an_empty_list_and_a_note_not_an_error() {
        let reply = suggest_reply(&json!({"error": "The website didn't respond in time."}), "chev", None);
        assert_eq!(reply["suggestions"], json!([]));
        assert!(reply["note"].as_str().is_some_and(|note| !note.is_empty()));
        let fine = suggest_reply(&json!({"suggestions": []}), "chev", None);
        assert!(fine.get("note").is_none());
    }
}
