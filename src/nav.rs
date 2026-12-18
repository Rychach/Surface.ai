//! In-app navigation, server side: routes with turn-by-turn steps, and the
//! road updates (closures, incidents, hazards, traffic) along a route.
//!
//! Two routing sources, one shape. With `TOMTOM_API_KEY` set the whole route
//! (shape, guidance and traffic) comes from TomTom, so the minutes, the
//! congestion stripes and the turns all describe the same road. Without a key,
//! or when TomTom doesn't answer, OSRM's public server gives the route and
//! traffic is reported as "none". Both are read into the same intermediate
//! `Raw` steps, and one writer turns those into the instructions a rider
//! hears, so the wording doesn't depend on who found the route.
//!
//! Nothing here logs a coordinate, a destination or a provider URL.

use crate::road_conditions::{self, Condition, SourceStatus};
use crate::{traffic, web_tools};
use serde::Serialize;
use serde_json::Value;
use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

pub type LatLon = [f64; 2];

/// The rider's route is thinned to at most this many points. Maneuver points
/// are never dropped, so it can only be exceeded by a route with thousands of turns.
pub const MAX_ROUTE_POINTS: usize = 5_000;
/// The page sends at most this many points of the remaining route.
pub const MAX_UPDATE_POINTS: usize = 300;
/// Whole budget for one route request, TomTom attempt and OSRM fallback together.
const TOMTOM_BUDGET: Duration = Duration::from_millis(2_800);
const OSRM_BUDGET: Duration = Duration::from_millis(3_400);
/// Reroutes ask again and again from nearly the same spot; a repeat within
/// this long is answered from memory.
const ROUTE_CACHE_TTL: Duration = Duration::from_secs(30);
const ROUTE_CACHE_CAPACITY: usize = 64;
/// Trips longer than this (straight line) aren't navigated here.
pub const MAX_TRIP_KM: f64 = 1_500.0;

// ---------------------------------------------------------------------------
// Geometry

pub fn distance_m(a: LatLon, b: LatLon) -> f64 {
    road_conditions::distance_km(a[0], a[1], b[0], b[1]) * 1_000.0
}

/// A route as a line, with the distance along it at every point.
pub struct Track {
    points: Vec<LatLon>,
    cumulative: Vec<f64>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Projection {
    /// Metres from the first point to the nearest spot on the line.
    pub along_m: f64,
    /// Metres from the position to that spot.
    pub off_m: f64,
    /// Which way the route runs there, degrees clockwise from north.
    pub bearing_deg: f64,
}

impl Track {
    pub fn new(points: &[LatLon]) -> Self {
        let mut cumulative = Vec::with_capacity(points.len());
        let mut total = 0.0;
        for (index, point) in points.iter().enumerate() {
            if index > 0 {
                total += distance_m(points[index - 1], *point);
            }
            cumulative.push(total);
        }
        Self { points: points.to_vec(), cumulative }
    }

    pub fn length_m(&self) -> f64 {
        self.cumulative.last().copied().unwrap_or(0.0)
    }

    /// The nearest spot on the line to `p`. Flat-earth maths around `p`, which
    /// is exact enough over the few hundred metres a corridor covers.
    pub fn project(&self, p: LatLon) -> Option<Projection> {
        if self.points.len() < 2 {
            return None;
        }
        let kx = 111_320.0 * p[0].to_radians().cos();
        let ky = 110_540.0;
        let mut best: Option<Projection> = None;
        for index in 0..self.points.len() - 1 {
            let (a, b) = (self.points[index], self.points[index + 1]);
            let (ax, ay) = ((a[1] - p[1]) * kx, (a[0] - p[0]) * ky);
            let (bx, by) = ((b[1] - p[1]) * kx, (b[0] - p[0]) * ky);
            let (dx, dy) = (bx - ax, by - ay);
            let length_sq = dx * dx + dy * dy;
            let t = if length_sq < 1e-9 { 0.0 } else { (-(ax * dx + ay * dy) / length_sq).clamp(0.0, 1.0) };
            let off = ((ax + t * dx).powi(2) + (ay + t * dy).powi(2)).sqrt();
            if best.is_none_or(|found| off < found.off_m) {
                let segment = self.cumulative[index + 1] - self.cumulative[index];
                best = Some(Projection { along_m: self.cumulative[index] + t * segment, off_m: off, bearing_deg: dx.atan2(dy).to_degrees().rem_euclid(360.0) });
            }
        }
        best
    }
}

/// Smallest angle between two compass bearings.
fn angle_between(a: f64, b: f64) -> f64 {
    let difference = (a - b).rem_euclid(360.0);
    difference.min(360.0 - difference)
}

/// Which points to keep so the line stays within `tolerance_m` of the original
/// (Douglas-Peucker), always keeping the protected indexes and both ends.
fn keep_within(points: &[LatLon], protected: &[usize], tolerance_m: f64) -> Vec<bool> {
    let mut keep = vec![false; points.len()];
    if points.is_empty() {
        return keep;
    }
    let kx = 111_320.0 * points[0][0].to_radians().cos();
    let flat: Vec<(f64, f64)> = points.iter().map(|p| (p[1] * kx, p[0] * 110_540.0)).collect();
    let mut anchors: Vec<usize> = protected.iter().copied().filter(|index| *index < points.len()).collect();
    anchors.push(0);
    anchors.push(points.len() - 1);
    anchors.sort_unstable();
    anchors.dedup();
    for anchor in &anchors {
        keep[*anchor] = true;
    }
    let mut stack: Vec<(usize, usize)> = anchors.windows(2).map(|pair| (pair[0], pair[1])).collect();
    while let Some((first, last)) = stack.pop() {
        if last <= first + 1 {
            continue;
        }
        let (ax, ay) = flat[first];
        let (dx, dy) = (flat[last].0 - ax, flat[last].1 - ay);
        let length_sq = dx * dx + dy * dy;
        let mut worst = (0.0, first);
        for (index, (fx, fy)) in flat.iter().enumerate().take(last).skip(first + 1) {
            let (px, py) = (fx - ax, fy - ay);
            let t = if length_sq < 1e-9 { 0.0 } else { ((px * dx + py * dy) / length_sq).clamp(0.0, 1.0) };
            let distance = ((px - t * dx).powi(2) + (py - t * dy).powi(2)).sqrt();
            if distance > worst.0 {
                worst = (distance, index);
            }
        }
        if worst.0 > tolerance_m {
            keep[worst.1] = true;
            stack.push((first, worst.1));
            stack.push((worst.1, last));
        }
    }
    keep
}

/// Remove the points `keep` leaves out. Returns the new line and, for every old
/// index, the index of the nearest kept point at or before it.
fn drop_points(points: &[LatLon], keep: &[bool]) -> (Vec<LatLon>, Vec<usize>) {
    let mut kept = Vec::new();
    let mut map = Vec::with_capacity(points.len());
    for (index, point) in points.iter().enumerate() {
        if keep[index] {
            kept.push(*point);
        }
        map.push(kept.len().saturating_sub(1));
    }
    (kept, map)
}

/// Thin a long line to at most `cap` points without moving any protected index.
fn thin_to(points: Vec<LatLon>, protected: &[usize], cap: usize) -> (Vec<LatLon>, Vec<usize>) {
    if points.len() <= cap {
        let identity = (0..points.len()).collect();
        return (points, identity);
    }
    let mut tolerance = 1.0;
    loop {
        let keep = keep_within(&points, protected, tolerance);
        if keep.iter().filter(|kept| **kept).count() <= cap || tolerance > 5_000.0 {
            return drop_points(&points, &keep);
        }
        tolerance *= 1.6;
    }
}

// ---------------------------------------------------------------------------
// The shapes the page reads

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Step {
    pub maneuver: &'static str,
    pub modifier: Option<&'static str>,
    pub instruction: String,
    pub road: Option<String>,
    #[serde(rename = "ref")]
    pub reference: Option<String>,
    pub exit: Option<String>,
    pub point_index: usize,
    pub distance_m: u64,
    pub duration_s: u64,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Congestion {
    pub from_index: usize,
    pub to_index: usize,
    pub level: &'static str,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Route {
    pub id: String,
    pub summary: String,
    pub distance_m: u64,
    pub duration_s: u64,
    pub typical_duration_s: u64,
    pub traffic_delay_s: Option<u64>,
    pub points: Vec<LatLon>,
    pub steps: Vec<Step>,
    pub congestion: Vec<Congestion>,
}

#[derive(Debug, Clone, Serialize)]
pub struct NavReply {
    pub routes: Vec<Route>,
    pub traffic: &'static str,
    pub provider: &'static str,
    /// Only present when the rider asked to avoid highways: whether the first
    /// route really avoids them. OSRM's public server can't exclude motorways,
    /// so there this is a best effort and may be false.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub avoid_highways_applied: Option<bool>,
}

// ---------------------------------------------------------------------------
// Steps: one intermediate form, one writer

#[derive(Debug, Clone, Copy, PartialEq)]
enum Kind {
    Depart,
    Turn,
    Merge,
    OnRamp,
    OffRamp,
    Fork,
    Roundabout,
    Uturn,
    EndOfRoad,
    Arrive,
    /// A name change, a "continue straight" and the like: nothing for a rider to do.
    Trivial,
}

#[derive(Debug, Clone)]
struct Raw {
    kind: Kind,
    modifier: Option<&'static str>,
    /// The road the rider is on after this maneuver.
    name: String,
    /// Its route number, normalised ("I-880"), possibly with a direction signed on the ramp.
    reference: String,
    exit: String,
    /// Where the signs say this leads.
    toward: String,
    roundabout_exit: u32,
    /// Heading after the maneuver.
    bearing: Option<f64>,
    at: usize,
    distance: f64,
    duration: f64,
}

impl Raw {
    fn new(kind: Kind) -> Self {
        Raw { kind, modifier: None, name: String::new(), reference: String::new(), exit: String::new(), toward: String::new(), roundabout_exit: 0, bearing: None, at: 0, distance: 0.0, duration: 0.0 }
    }
}

/// "I 880" -> "I-880", "US 101 North" -> "US-101 N". Empty when there is nothing usable.
fn normalise_ref(raw: &str) -> String {
    let first = raw.split(';').next().unwrap_or("").trim();
    let mut words: Vec<String> = first.split_whitespace().map(str::to_owned).collect();
    if words.is_empty() {
        return String::new();
    }
    if let Some(last) = words.last_mut() {
        let short = match last.to_ascii_lowercase().as_str() {
            "north" | "northbound" => Some("N"),
            "south" | "southbound" => Some("S"),
            "east" | "eastbound" => Some("E"),
            "west" | "westbound" => Some("W"),
            _ => None,
        };
        if let Some(short) = short {
            *last = short.to_owned();
        }
    }
    // A prefix of letters followed by a number gets a hyphen.
    if words.len() >= 2 && words[0].chars().all(|c| c.is_ascii_alphabetic()) && words[1].chars().next().is_some_and(|c| c.is_ascii_digit()) {
        let joined = format!("{}-{}", words[0], words[1]);
        words.splice(0..2, [joined]);
    }
    words.join(" ")
}

/// The part of a route number before any direction: "I-880 N" -> "I-880".
fn ref_base(reference: &str) -> &str {
    reference.split_whitespace().next().unwrap_or("")
}

fn is_highway_ref(reference: &str) -> bool {
    let base = ref_base(reference);
    ["I-", "US-", "CA-", "SR-"].iter().any(|prefix| base.starts_with(prefix))
}

/// N, E, S or W when `bearing` is within 25 degrees of it, else nothing: a
/// wrong direction on a highway name is worse than none.
fn cardinal(bearing: f64) -> Option<&'static str> {
    [(0.0, "N"), (90.0, "E"), (180.0, "S"), (270.0, "W")].iter().find(|(degrees, _)| angle_between(bearing, *degrees) <= 25.0).map(|(_, letter)| *letter)
}

fn compass(bearing: f64) -> &'static str {
    const NAMES: [&str; 8] = ["north", "northeast", "east", "southeast", "south", "southwest", "west", "northwest"];
    NAMES[(((bearing.rem_euclid(360.0)) + 22.5) / 45.0) as usize % 8]
}

/// "US 101 North: San Francisco" -> ("US-101 N", "San Francisco");
/// "Thornton Avenue, Paseo Padre Parkway" -> ("", "Thornton Avenue").
fn split_destinations(text: &str) -> (String, String) {
    let first = text.split(';').next().unwrap_or("").trim();
    match first.split_once(':') {
        Some((road, place)) => (normalise_ref(road), place.split(',').next().unwrap_or("").trim().to_owned()),
        None => (String::new(), first.split(',').next().unwrap_or("").trim().to_owned()),
    }
}

fn ordinal(number: u32) -> String {
    let suffix = match (number % 10, number % 100) {
        (_, 11..=13) => "th",
        (1, _) => "st",
        (2, _) => "nd",
        (3, _) => "rd",
        _ => "th",
    };
    format!("{number}{suffix}")
}

fn side_of(modifier: Option<&str>) -> Option<&'static str> {
    match modifier? {
        "left" | "slight_left" | "sharp_left" => Some("left"),
        "right" | "slight_right" | "sharp_right" => Some("right"),
        _ => None,
    }
}

/// The road to name in an instruction. Highway-style maneuvers prefer the
/// route number ("Merge onto I-880 N"), street turns prefer the street name.
fn road_label(raw: &Raw, prefer_ref: bool) -> Option<String> {
    let reference = (!raw.reference.is_empty()).then(|| {
        let signed_direction = raw.reference.split_whitespace().count() > 1;
        match (signed_direction, raw.bearing.and_then(cardinal)) {
            (false, Some(letter)) if is_highway_ref(&raw.reference) => format!("{} {letter}", raw.reference),
            _ => raw.reference.clone(),
        }
    });
    let name = (!raw.name.is_empty()).then(|| raw.name.clone());
    if prefer_ref { reference.or(name) } else { name.or(reference) }
}

/// Write the step a rider sees from one maneuver. Distances are never in the
/// text; the client adds them.
fn write_step(raw: &Raw, point_index: usize, distance: f64, duration: f64) -> Step {
    let modifier = raw.modifier;
    let side = side_of(modifier);
    let with = |sentence: String, road: &Option<String>| match road {
        Some(road) => format!("{sentence} onto {road}"),
        None => sentence,
    };
    let (maneuver, instruction, road, reference, exit): (&'static str, String, Option<String>, Option<String>, Option<String>) = match raw.kind {
        Kind::Depart => {
            let road = (!raw.name.is_empty()).then(|| raw.name.clone());
            let heading = raw.bearing.map(compass);
            let text = match (heading, &road) {
                (Some(heading), Some(road)) => format!("Head {heading} on {road}"),
                (Some(heading), None) => format!("Head {heading}"),
                (None, Some(road)) => format!("Start on {road}"),
                (None, None) => "Start your route".to_owned(),
            };
            ("depart", text, road, (!raw.reference.is_empty()).then(|| raw.reference.clone()), None)
        }
        Kind::Arrive => {
            let text = match side {
                Some(side) => format!("You have arrived. Your destination is on the {side}"),
                None => "You have arrived".to_owned(),
            };
            ("arrive", text, None, None, None)
        }
        Kind::Turn | Kind::Trivial => {
            let road = road_label(raw, false);
            let verb = match modifier {
                Some("left") => "Turn left",
                Some("right") => "Turn right",
                Some("slight_left") => "Bear left",
                Some("slight_right") => "Bear right",
                Some("sharp_left") => "Make a sharp left",
                Some("sharp_right") => "Make a sharp right",
                Some("uturn") => "Make a U-turn",
                _ => "Continue straight",
            };
            ("turn", with(verb.to_owned(), &road), road, (!raw.reference.is_empty()).then(|| raw.reference.clone()), None)
        }
        Kind::EndOfRoad => {
            let road = road_label(raw, false);
            let direction = match side {
                Some("left") => "turn left",
                Some("right") => "turn right",
                _ => "continue",
            };
            ("end_of_road", with(format!("At the end of the road, {direction}"), &road), road, (!raw.reference.is_empty()).then(|| raw.reference.clone()), None)
        }
        Kind::Uturn => {
            let road = road_label(raw, false);
            ("uturn", with("Make a U-turn".to_owned(), &road), road, None, None)
        }
        Kind::Merge => {
            let road = road_label(raw, true);
            let text = match &road {
                Some(road) => format!("Merge onto {road}"),
                None => "Merge".to_owned(),
            };
            ("merge", text, (!raw.name.is_empty()).then(|| raw.name.clone()), (!raw.reference.is_empty()).then(|| raw.reference.clone()), None)
        }
        Kind::OnRamp => {
            // The ramp itself has no name; the signs say which road it joins.
            let joins = if !raw.reference.is_empty() { Some(raw.reference.clone()) } else if !raw.name.is_empty() { Some(raw.name.clone()) } else { None };
            let text = match (&joins, raw.toward.is_empty()) {
                (Some(road), true) => format!("Take the ramp onto {road}"),
                (Some(road), false) => format!("Take the ramp onto {road} toward {}", raw.toward),
                (None, false) => format!("Take the ramp toward {}", raw.toward),
                (None, true) => "Take the ramp".to_owned(),
            };
            ("on_ramp", text, None, (!raw.reference.is_empty()).then(|| raw.reference.clone()), None)
        }
        Kind::OffRamp => {
            let exit = (!raw.exit.is_empty()).then(|| raw.exit.clone());
            let head = match &exit {
                Some(number) => format!("Take exit {number}"),
                None => "Take the exit".to_owned(),
            };
            let text = if !raw.reference.is_empty() && !raw.toward.is_empty() {
                format!("{head} to {} toward {}", raw.reference, raw.toward)
            } else if !raw.reference.is_empty() {
                format!("{head} to {}", raw.reference)
            } else if !raw.toward.is_empty() {
                format!("{head} toward {}", raw.toward)
            } else if !raw.name.is_empty() {
                format!("{head} onto {}", raw.name)
            } else {
                head
            };
            ("off_ramp", text, (!raw.name.is_empty()).then(|| raw.name.clone()), (!raw.reference.is_empty()).then(|| raw.reference.clone()), exit)
        }
        Kind::Fork => {
            let road = road_label(raw, true);
            let keep = match side {
                Some("left") => "Keep left at the fork",
                Some("right") => "Keep right at the fork",
                _ => "Stay in the middle at the fork",
            };
            let text = match (&road, raw.toward.is_empty()) {
                (Some(road), _) => format!("{keep} onto {road}"),
                (None, false) => format!("{keep} toward {}", raw.toward),
                (None, true) => keep.to_owned(),
            };
            ("fork", text, (!raw.name.is_empty()).then(|| raw.name.clone()), (!raw.reference.is_empty()).then(|| raw.reference.clone()), None)
        }
        Kind::Roundabout => {
            let road = road_label(raw, false);
            let exit = (raw.roundabout_exit > 0).then(|| raw.roundabout_exit.to_string());
            let head = match raw.roundabout_exit {
                0 => "At the roundabout, take the exit".to_owned(),
                number => format!("At the roundabout, take the {} exit", ordinal(number)),
            };
            ("roundabout", with(head, &road), road, None, exit)
        }
    };
    // A U-turn spoken as a turn keeps its own maneuver so the client can draw it.
    let (maneuver, modifier) = match (maneuver, modifier) {
        ("turn", Some("uturn")) => ("uturn", Some("uturn")),
        other => other,
    };
    Step { maneuver, modifier, instruction, road, reference, exit, point_index, distance_m: distance.max(0.0).round() as u64, duration_s: duration.max(0.0).round() as u64 }
}

/// A ramp no longer than this swallows the merge that ends it.
const RAMP_FOLD_M: f64 = 1_200.0;

/// Fold the trivial steps into the one before, write the rest.
fn build_steps(raws: &[Raw], last_index: usize) -> Vec<Step> {
    let mut kept: Vec<(Raw, f64, f64)> = Vec::new();
    for raw in raws {
        if raw.kind == Kind::Trivial {
            if let Some(previous) = kept.last_mut() {
                previous.1 += raw.distance;
                previous.2 += raw.duration;
                continue;
            }
        }
        // "Take the ramp onto I-880 S" already says where the ramp goes: the
        // merge at its foot isn't a choice, so it isn't announced separately.
        if raw.kind == Kind::Merge {
            if let Some(previous) = kept.last_mut() {
                let same_road = !raw.reference.is_empty() && ref_base(&previous.0.reference) == ref_base(&raw.reference);
                if previous.0.kind == Kind::OnRamp && same_road && previous.1 <= RAMP_FOLD_M {
                    previous.1 += raw.distance;
                    previous.2 += raw.duration;
                    continue;
                }
            }
        }
        kept.push((raw.clone(), raw.distance, raw.duration));
    }
    // The first step is the departure at the very start, the last the arrival.
    if kept.first().is_none_or(|(raw, _, _)| raw.kind != Kind::Depart) {
        let mut depart = Raw::new(Kind::Depart);
        depart.at = 0;
        kept.insert(0, (depart, 0.0, 0.0));
    }
    if let Some(first) = kept.first_mut() {
        first.0.at = 0;
    }
    if kept.last().is_none_or(|(raw, _, _)| raw.kind != Kind::Arrive) {
        kept.push((Raw::new(Kind::Arrive), 0.0, 0.0));
    }
    let count = kept.len();
    if let Some(last) = kept.last_mut() {
        last.0.at = last_index;
        last.1 = 0.0;
        last.2 = 0.0;
    }
    let mut steps = Vec::with_capacity(count);
    for (raw, distance, duration) in kept.iter() {
        steps.push(write_step(raw, raw.at, *distance, *duration));
    }
    steps
}

/// A ramp's direction ("I-880 N") is signed on the ramp; the merge or fork
/// that follows onto the same road takes it, so it isn't guessed from the heading.
fn carry_signed_directions(raws: &mut [Raw]) {
    let mut signed: Option<String> = None;
    for raw in raws.iter_mut() {
        match raw.kind {
            Kind::OnRamp | Kind::OffRamp if raw.reference.split_whitespace().count() > 1 => signed = Some(raw.reference.clone()),
            Kind::Merge | Kind::Fork if !raw.reference.is_empty() => {
                if let Some(sign) = &signed {
                    if ref_base(sign) == ref_base(&raw.reference) {
                        raw.reference = sign.clone();
                    }
                }
            }
            _ => {}
        }
    }
}

/// "I-680 N and CA-84 W": the two roads that carry most of the distance, in driving order.
fn summarise(raws: &[Raw]) -> String {
    let mut totals: Vec<(String, f64)> = Vec::new();
    for raw in raws {
        let Some(label) = road_label(raw, true) else { continue };
        match totals.iter_mut().find(|(known, _)| *known == label) {
            Some(entry) => entry.1 += raw.distance,
            None => totals.push((label, raw.distance)),
        }
    }
    let mut ranked: Vec<usize> = (0..totals.len()).collect();
    ranked.sort_by(|a, b| totals[*b].1.total_cmp(&totals[*a].1));
    ranked.truncate(2);
    // A second road only earns a mention if it carries a real share of the trip.
    if ranked.len() == 2 && totals[ranked[1]].1 < totals[ranked[0]].1 * 0.25 {
        ranked.truncate(1);
    }
    ranked.sort_unstable();
    let names: Vec<&str> = ranked.iter().map(|index| totals[*index].0.as_str()).collect();
    if names.is_empty() { "Direct route".to_owned() } else { names.join(" and ") }
}

// ---------------------------------------------------------------------------
// From a provider's route to the page's route

pub(crate) struct Candidate {
    points: Vec<LatLon>,
    raws: Vec<Raw>,
    distance_m: f64,
    duration_s: f64,
    typical_s: f64,
    delay_s: Option<f64>,
    congestion: Vec<(usize, usize, &'static str)>,
}

fn finish(candidate: Candidate, id: usize) -> Option<Route> {
    let Candidate { points, mut raws, distance_m, duration_s, typical_s, delay_s, congestion } = candidate;
    let rounded: Vec<LatLon> = points
        .into_iter()
        .filter(|p| p[0].is_finite() && p[1].is_finite() && p[0].abs() <= 90.0 && p[1].abs() <= 180.0)
        .map(|p| [(p[0] * 1e5).round() / 1e5, (p[1] * 1e5).round() / 1e5])
        .collect();
    if rounded.len() < 2 {
        return None;
    }
    carry_signed_directions(&mut raws);
    let summary = summarise(&raws);
    // Points repeated by the joins between a provider's pieces go first.
    let mut keep = vec![true; rounded.len()];
    for index in 1..rounded.len() {
        keep[index] = rounded[index] != rounded[index - 1];
    }
    // The comparison above is against the previous raw point; a run of repeats stays collapsed.
    let (distinct, map) = drop_points(&rounded, &keep);
    if distinct.len() < 2 {
        return None;
    }
    for raw in raws.iter_mut() {
        raw.at = map[raw.at.min(map.len() - 1)];
    }
    let mut congestion: Vec<(usize, usize, &'static str)> = congestion.into_iter().map(|(a, b, level)| (map[a.min(map.len() - 1)], map[b.min(map.len() - 1)], level)).filter(|(a, b, _)| b > a).collect();
    let mut protected: Vec<usize> = raws.iter().map(|raw| raw.at).collect();
    protected.extend(congestion.iter().flat_map(|(a, b, _)| [*a, *b]));
    let (points, map) = thin_to(distinct, &protected, MAX_ROUTE_POINTS);
    for raw in raws.iter_mut() {
        raw.at = map[raw.at];
    }
    for entry in congestion.iter_mut() {
        entry.0 = map[entry.0];
        entry.1 = map[entry.1];
    }
    let steps = build_steps(&raws, points.len() - 1);
    let seconds = |value: f64| value.max(0.0).round() as u64;
    Some(Route {
        id: format!("r{id}"),
        summary,
        distance_m: seconds(distance_m),
        duration_s: seconds(duration_s),
        typical_duration_s: seconds(typical_s),
        traffic_delay_s: delay_s.map(seconds),
        points,
        steps,
        congestion: congestion.into_iter().filter(|(a, b, _)| b > a).map(|(from_index, to_index, level)| Congestion { from_index, to_index, level }).collect(),
    })
}

fn modifier_of(text: &str) -> Option<&'static str> {
    Some(match text {
        "left" => "left",
        "right" => "right",
        "slight left" => "slight_left",
        "slight right" => "slight_right",
        "sharp left" => "sharp_left",
        "sharp right" => "sharp_right",
        "straight" => "straight",
        "uturn" => "uturn",
        _ => return None,
    })
}

fn text_of(value: &Value, key: &str) -> String {
    value.get(key).and_then(Value::as_str).unwrap_or("").trim().to_owned()
}

fn number_of(value: &Value, key: &str) -> Option<f64> {
    value.get(key).and_then(Value::as_f64).filter(|n| n.is_finite())
}

fn lat_lon_pair(pair: &Value) -> Option<LatLon> {
    let (lon, lat) = (pair.get(0)?.as_f64()?, pair.get(1)?.as_f64()?);
    (lat.abs() <= 90.0 && lon.abs() <= 180.0).then_some([lat, lon])
}

/// Read OSRM's `route` response (steps, geojson geometry) into candidates, in OSRM's order.
pub(crate) fn parse_osrm(value: &Value) -> Vec<Candidate> {
    let Some(routes) = value.get("routes").and_then(Value::as_array) else { return Vec::new() };
    routes.iter().filter_map(parse_osrm_route).collect()
}

fn parse_osrm_route(route: &Value) -> Option<Candidate> {
    let mut points: Vec<LatLon> = Vec::new();
    let mut raws: Vec<Raw> = Vec::new();
    for leg in route.get("legs")?.as_array()? {
        for step in leg.get("steps")?.as_array()? {
            let maneuver = step.get("maneuver")?;
            let kind_text = maneuver.get("type").and_then(Value::as_str).unwrap_or("");
            let modifier = maneuver.get("modifier").and_then(Value::as_str).and_then(modifier_of);
            // Each step's line starts where the last one ended, so its first point is the maneuver.
            let line: Vec<LatLon> = step.get("geometry")?.get("coordinates")?.as_array()?.iter().filter_map(lat_lon_pair).collect();
            let at = points.len().saturating_sub(1);
            if points.is_empty() {
                points.extend(&line);
            } else {
                points.extend(line.iter().skip(1));
            }
            let (ramp_road, toward) = split_destinations(&text_of(step, "destinations"));
            let mut raw = Raw::new(Kind::Trivial);
            raw.modifier = modifier;
            raw.name = text_of(step, "name");
            raw.reference = if ramp_road.is_empty() { normalise_ref(&text_of(step, "ref")) } else { ramp_road };
            raw.exit = text_of(step, "exits");
            raw.toward = toward;
            raw.bearing = number_of(maneuver, "bearing_after");
            raw.at = if raws.is_empty() { 0 } else { at };
            raw.distance = number_of(step, "distance").unwrap_or(0.0);
            raw.duration = number_of(step, "duration").unwrap_or(0.0);
            raw.kind = match (kind_text, modifier) {
                ("depart", _) => Kind::Depart,
                ("arrive", _) => Kind::Arrive,
                ("turn", Some("straight")) | ("continue", Some("straight")) | ("new name", _) => Kind::Trivial,
                ("turn", Some("uturn")) | ("continue", Some("uturn")) => Kind::Uturn,
                ("turn", _) | ("continue", _) | ("roundabout turn", _) | ("rotary turn", _) => Kind::Turn,
                ("merge", _) => Kind::Merge,
                ("on ramp", _) => Kind::OnRamp,
                ("off ramp", _) => Kind::OffRamp,
                ("fork", _) => Kind::Fork,
                ("end of road", _) => Kind::EndOfRoad,
                ("roundabout", _) | ("rotary", _) => {
                    raw.roundabout_exit = maneuver.get("exit").and_then(Value::as_u64).unwrap_or(0).min(20) as u32;
                    Kind::Roundabout
                }
                // Leaving the roundabout is part of the instruction that entered it:
                // the road named here is the one the rider ends up on.
                ("exit roundabout", _) | ("exit rotary", _) => {
                    let before = raws.len().checked_sub(2).map(|index| raws[index].name.clone()).unwrap_or_default();
                    if let Some(entry) = raws.last_mut().filter(|entry: &&mut Raw| entry.kind == Kind::Roundabout) {
                        // Going straight on through a roundabout, staying on the same named road,
                        // needs no instruction: the rider just keeps going.
                        let straight_on = matches!(entry.modifier, Some("straight") | Some("slight_left") | Some("slight_right"));
                        if straight_on && !raw.name.is_empty() && raw.name == before {
                            entry.kind = Kind::Trivial;
                        }
                        entry.name = raw.name.clone();
                        entry.reference = raw.reference.clone();
                        entry.distance += raw.distance;
                        entry.duration += raw.duration;
                        continue;
                    }
                    Kind::Trivial
                }
                _ => Kind::Trivial,
            };
            if kind_text == "arrive" {
                raw.distance = 0.0;
            }
            raws.push(raw);
        }
    }
    if points.len() < 2 || raws.is_empty() {
        return None;
    }
    let distance_m = number_of(route, "distance")?;
    let duration_s = number_of(route, "duration")?;
    Some(Candidate { points, raws, distance_m, duration_s, typical_s: duration_s, delay_s: None, congestion: Vec::new() })
}

/// TomTom's maneuver codes, as documented for Calculate Route guidance
/// instructions. Unknown codes are trivial: the docs say clients must tolerate new ones.
fn tomtom_kind(code: &str, angle: Option<f64>) -> (Kind, Option<&'static str>) {
    let by_angle = |angle: Option<f64>| match angle {
        Some(a) if a <= -135.0 => Some("sharp_left"),
        Some(a) if a <= -60.0 => Some("left"),
        Some(a) if a < -10.0 => Some("slight_left"),
        Some(a) if a >= 135.0 => Some("sharp_right"),
        Some(a) if a >= 60.0 => Some("right"),
        Some(a) if a > 10.0 => Some("slight_right"),
        Some(_) => Some("straight"),
        None => None,
    };
    match code {
        "DEPART" => (Kind::Depart, None),
        "ARRIVE" => (Kind::Arrive, None),
        "ARRIVE_LEFT" => (Kind::Arrive, Some("left")),
        "ARRIVE_RIGHT" => (Kind::Arrive, Some("right")),
        "TURN_LEFT" => (Kind::Turn, Some("left")),
        "TURN_RIGHT" => (Kind::Turn, Some("right")),
        "BEAR_LEFT" => (Kind::Turn, Some("slight_left")),
        "BEAR_RIGHT" => (Kind::Turn, Some("slight_right")),
        "SHARP_LEFT" => (Kind::Turn, Some("sharp_left")),
        "SHARP_RIGHT" => (Kind::Turn, Some("sharp_right")),
        "MAKE_UTURN" | "TRY_MAKE_UTURN" => (Kind::Uturn, Some("uturn")),
        "KEEP_LEFT" => (Kind::Fork, Some("slight_left")),
        "KEEP_RIGHT" => (Kind::Fork, Some("slight_right")),
        "ENTER_MOTORWAY" | "ENTER_FREEWAY" | "ENTER_HIGHWAY" | "ENTRANCE_RAMP" => (Kind::OnRamp, by_angle(angle)),
        "TAKE_EXIT" => (Kind::OffRamp, by_angle(angle)),
        "MOTORWAY_EXIT_LEFT" => (Kind::OffRamp, Some("slight_left")),
        "MOTORWAY_EXIT_RIGHT" => (Kind::OffRamp, Some("slight_right")),
        "ROUNDABOUT_CROSS" => (Kind::Roundabout, Some("straight")),
        "ROUNDABOUT_RIGHT" => (Kind::Roundabout, Some("right")),
        "ROUNDABOUT_LEFT" => (Kind::Roundabout, Some("left")),
        "ROUNDABOUT_BACK" => (Kind::Roundabout, Some("uturn")),
        // STRAIGHT, FOLLOW, SWITCH_*, WAYPOINT_*, TAKE_FERRY and anything new.
        _ => (Kind::Trivial, None),
    }
}

/// TomTom's congestion for a traffic section, or nothing when it isn't a slowdown.
fn tomtom_level(section: &Value) -> Option<&'static str> {
    let category = section.get("simpleCategory").and_then(Value::as_str).unwrap_or("");
    let magnitude = section.get("magnitudeOfDelay").and_then(Value::as_u64).unwrap_or(0);
    let speed = number_of(section, "effectiveSpeedInKmh");
    match category {
        "ROAD_CLOSURE" => Some("stopped"),
        "JAM" => Some(match (magnitude, speed) {
            (_, Some(speed)) if speed <= 5.0 => "stopped",
            (3.., _) => "stopped",
            (2, _) => "heavy",
            _ => "slow",
        }),
        _ => None,
    }
}

/// Read TomTom's Calculate Route response (`sectionType=traffic`,
/// `instructionsType=text`, `computeTravelTimeFor=all`) into candidates.
pub(crate) fn parse_tomtom(value: &Value) -> Vec<Candidate> {
    let Some(routes) = value.get("routes").and_then(Value::as_array) else { return Vec::new() };
    routes.iter().filter_map(parse_tomtom_route).collect()
}

fn parse_tomtom_route(route: &Value) -> Option<Candidate> {
    let summary = route.get("summary")?;
    let distance_m = number_of(summary, "lengthInMeters")?;
    let duration_s = number_of(summary, "travelTimeInSeconds")?;
    let delay_s = number_of(summary, "trafficDelayInSeconds");
    let typical_s = number_of(summary, "noTrafficTravelTimeInSeconds").or_else(|| delay_s.map(|delay| (duration_s - delay).max(0.0))).unwrap_or(duration_s);
    let mut points: Vec<LatLon> = Vec::new();
    for leg in route.get("legs")?.as_array()? {
        let leg_points = leg.get("points")?.as_array()?;
        for (index, point) in leg_points.iter().enumerate() {
            // A leg starts where the last one ended.
            if index == 0 && !points.is_empty() {
                continue;
            }
            points.push([point.get("latitude")?.as_f64()?, point.get("longitude")?.as_f64()?]);
        }
    }
    if points.len() < 2 {
        return None;
    }
    let instructions = route.get("guidance")?.get("instructions")?.as_array()?;
    let mut raws: Vec<Raw> = Vec::new();
    for (index, instruction) in instructions.iter().enumerate() {
        let offset = number_of(instruction, "routeOffsetInMeters").unwrap_or(0.0);
        let seconds = number_of(instruction, "travelTimeInSeconds").unwrap_or(0.0);
        let (next_offset, next_seconds) = match instructions.get(index + 1) {
            Some(next) => (number_of(next, "routeOffsetInMeters").unwrap_or(offset), number_of(next, "travelTimeInSeconds").unwrap_or(seconds)),
            None => (distance_m, duration_s),
        };
        let angle = number_of(instruction, "turnAngleInDecimalDegrees");
        let (kind, modifier) = tomtom_kind(instruction.get("maneuver").and_then(Value::as_str).unwrap_or(""), angle);
        let mut raw = Raw::new(kind);
        raw.modifier = modifier;
        raw.name = text_of(instruction, "street");
        raw.reference = instruction.get("roadNumbers").and_then(Value::as_array).and_then(|numbers| numbers.first()).and_then(Value::as_str).map(normalise_ref).unwrap_or_default();
        raw.exit = text_of(instruction, "exitNumber").split(',').next().unwrap_or("").trim().to_owned();
        raw.toward = text_of(instruction, "signpostText");
        raw.roundabout_exit = instruction.get("roundaboutExitNumber").and_then(|n| n.as_u64().or_else(|| n.as_str().and_then(|text| text.parse().ok()))).unwrap_or(0).min(20) as u32;
        raw.at = instruction.get("pointIndex").and_then(Value::as_u64).unwrap_or(0) as usize;
        raw.distance = (next_offset - offset).max(0.0);
        raw.duration = (next_seconds - seconds).max(0.0);
        raws.push(raw);
    }
    // Where each road runs: the bearing out of each maneuver, from the line itself.
    for raw in raws.iter_mut() {
        let at = raw.at.min(points.len() - 1);
        if let Some(next) = points.get(at + 1) {
            raw.bearing = Some(road_conditions::bearing_deg(points[at][0], points[at][1], next[0], next[1]));
        }
    }
    if raws.is_empty() {
        return None;
    }
    let congestion = route
        .get("sections")
        .and_then(Value::as_array)
        .map(|sections| {
            sections
                .iter()
                .filter(|section| section.get("sectionType").and_then(Value::as_str) == Some("TRAFFIC"))
                .filter_map(|section| {
                    let level = tomtom_level(section)?;
                    Some((section.get("startPointIndex")?.as_u64()? as usize, section.get("endPointIndex")?.as_u64()? as usize, level))
                })
                .collect()
        })
        .unwrap_or_default();
    Some(Candidate { points, raws, distance_m, duration_s, typical_s, delay_s, congestion })
}

// ---------------------------------------------------------------------------
// Asking the providers

#[derive(Debug, Clone)]
pub struct PlanRequest {
    pub from: LatLon,
    pub to: LatLon,
    pub heading_deg: Option<f64>,
    pub avoid_highways: bool,
}

fn osrm_url(request: &PlanRequest, with_heading: bool) -> String {
    let mut url = format!(
        "https://routing.openstreetmap.de/routed-car/route/v1/driving/{:.5},{:.5};{:.5},{:.5}?steps=true&alternatives=true&overview=false&geometries=geojson",
        request.from[1], request.from[0], request.to[1], request.to[0]
    );
    // `bearings` is "heading,tolerance" per waypoint; only the start has one.
    if let (true, Some(heading)) = (with_heading, request.heading_deg) {
        url.push_str(&format!("&bearings={},60;", heading.rem_euclid(360.0).round() as u32 % 360));
    }
    url
}

fn tomtom_url(request: &PlanRequest, key: &str) -> String {
    let mut url = format!(
        "https://api.tomtom.com/routing/1/calculateRoute/{:.5},{:.5}:{:.5},{:.5}/json?key={key}&traffic=true&computeTravelTimeFor=all&sectionType=traffic&instructionsType=text&language=en-US&travelMode=car&routeType=fastest&maxAlternatives=2",
        request.from[0], request.from[1], request.to[0], request.to[1]
    );
    if let Some(heading) = request.heading_deg {
        url.push_str(&format!("&vehicleHeading={}", heading.rem_euclid(360.0).round() as u32 % 360));
    }
    if request.avoid_highways {
        url.push_str("&avoid=motorways");
    }
    url
}

fn uses_freeway(candidate: &Candidate) -> bool {
    candidate.raws.iter().any(|raw| matches!(raw.kind, Kind::OnRamp | Kind::OffRamp))
}

async fn plan_osrm(request: &PlanRequest) -> Result<NavReply, String> {
    let deadline = Instant::now() + OSRM_BUDGET;
    let mut answer = web_tools::fetch_json(&osrm_url(request, true), OSRM_BUDGET).await;
    // A heading with no road behind it (parking lot, new road) makes OSRM refuse; ask again without it.
    if request.heading_deg.is_some() && answer.as_ref().map(|value| value.get("code").and_then(Value::as_str) != Some("Ok")).unwrap_or(true) {
        let remaining = deadline.saturating_duration_since(Instant::now()).max(Duration::from_millis(1_200));
        answer = web_tools::fetch_json(&osrm_url(request, false), remaining).await;
    }
    let answer = answer.map_err(|_| "Routing isn't answering right now.".to_owned())?;
    match answer.get("code").and_then(Value::as_str) {
        Some("Ok") => {}
        Some("NoRoute") | Some("NoSegment") => return Ok(NavReply { routes: Vec::new(), traffic: "none", provider: "osm", avoid_highways_applied: request.avoid_highways.then_some(true) }),
        _ => return Err("Routing couldn't work that trip out.".to_owned()),
    }
    let mut candidates = parse_osrm(&answer);
    // OSRM's public server can't exclude motorways, so when asked to avoid
    // them, any alternative without a freeway ramp goes first.
    candidates.sort_by(|a, b| {
        let (a_free, b_free) = (request.avoid_highways && uses_freeway(a), request.avoid_highways && uses_freeway(b));
        a_free.cmp(&b_free).then(a.duration_s.total_cmp(&b.duration_s))
    });
    let applied = request.avoid_highways.then(|| candidates.first().is_some_and(|first| !uses_freeway(first)));
    let routes: Vec<Route> = candidates.into_iter().take(3).enumerate().filter_map(|(index, candidate)| finish(candidate, index)).collect();
    Ok(NavReply { routes, traffic: "none", provider: "osm", avoid_highways_applied: applied })
}

async fn plan_tomtom(request: &PlanRequest, key: &str) -> Result<NavReply, String> {
    let answer = web_tools::fetch_json(&tomtom_url(request, key), TOMTOM_BUDGET).await?;
    let mut candidates = parse_tomtom(&answer);
    candidates.sort_by(|a, b| a.duration_s.total_cmp(&b.duration_s));
    let applied = request.avoid_highways.then_some(true);
    let routes: Vec<Route> = candidates.into_iter().take(3).enumerate().filter_map(|(index, candidate)| finish(candidate, index)).collect();
    if routes.is_empty() {
        return Err("TomTom found no route.".to_owned());
    }
    Ok(NavReply { routes, traffic: "live", provider: "tomtom", avoid_highways_applied: applied })
}

static ROUTE_CACHE: LazyLock<Mutex<HashMap<String, (Instant, NavReply)>>> = LazyLock::new(Default::default);

fn cache_key(request: &PlanRequest) -> String {
    format!(
        "{:.4},{:.4}>{:.4},{:.4}|{}|{}",
        request.from[0],
        request.from[1],
        request.to[0],
        request.to[1],
        request.heading_deg.map(|heading| (heading.rem_euclid(360.0) / 45.0).round() as u32 % 8).map_or(-1, |bucket| bucket as i32),
        request.avoid_highways
    )
}

/// The routes for a trip. TomTom first when a key is set (one provider for
/// shape, guidance and traffic), OSRM when there is no key or TomTom fails.
/// `Err` only when neither could be reached.
pub async fn plan(request: &PlanRequest) -> Result<NavReply, String> {
    let key = cache_key(request);
    if let Ok(cache) = ROUTE_CACHE.lock() {
        if let Some((stored, reply)) = cache.get(&key) {
            if stored.elapsed() < ROUTE_CACHE_TTL {
                return Ok(reply.clone());
            }
        }
    }
    let started = Instant::now();
    let reply = match traffic::api_key() {
        Some(api_key) => match plan_tomtom(request, &api_key).await {
            Ok(reply) => Ok(reply),
            Err(reason) => {
                tracing::warn!(reason = %reason, "nav_tomtom_failed");
                plan_osrm(request).await
            }
        },
        None => plan_osrm(request).await,
    };
    if let Ok(reply) = &reply {
        tracing::info!(provider = reply.provider, routes = reply.routes.len(), ms = started.elapsed().as_millis() as u64, "nav_route");
        if !reply.routes.is_empty() {
            if let Ok(mut cache) = ROUTE_CACHE.lock() {
                if cache.len() >= ROUTE_CACHE_CAPACITY {
                    cache.retain(|_, (stored, _)| stored.elapsed() < ROUTE_CACHE_TTL);
                    if cache.len() >= ROUTE_CACHE_CAPACITY {
                        cache.clear();
                    }
                }
                cache.insert(key, (Instant::now(), reply.clone()));
            }
        }
    }
    reply
}

// ---------------------------------------------------------------------------
// Updates along a route

/// How far from the route line something may be and still count as "on the route".
const OFFICIAL_CORRIDOR_M: f64 = 250.0;
/// Rider reports and TomTom incidents carry real positions, so the corridor is tighter.
const PRECISE_CORRIDOR_M: f64 = 120.0;
const MAX_UPDATES: usize = 60;
/// Official feeds are asked per 100 km of route, at most three times.
const FEED_CHUNK_KM: f64 = 100.0;

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Update {
    pub id: String,
    pub kind: &'static str,
    pub severity: u8,
    pub title: String,
    pub detail: String,
    pub road: String,
    pub place: String,
    pub source: &'static str,
    pub latitude: Option<f64>,
    pub longitude: Option<f64>,
    pub along_m: u64,
    pub off_route_m: u64,
}

#[derive(Debug, Serialize)]
pub struct UpdatesReply {
    pub updates: Vec<Update>,
    pub sources: Vec<SourceStatus>,
    pub traffic: &'static str,
}

/// Where to centre a search of rider hazards so it covers the whole route:
/// (latitude, longitude, radius in km).
pub fn route_centre(points: &[LatLon]) -> (f64, f64, f64) {
    let (mut south, mut north, mut west, mut east) = (f64::MAX, f64::MIN, f64::MAX, f64::MIN);
    for point in points {
        south = south.min(point[0]);
        north = north.max(point[0]);
        west = west.min(point[1]);
        east = east.max(point[1]);
    }
    let (lat, lon) = ((south + north) / 2.0, (west + east) / 2.0);
    let radius = road_conditions::distance_km(south, west, north, east) / 2.0 + 1.0;
    (lat, lon, radius.min(400.0))
}

/// Compass bearings a text says traffic is moving in ("northbound", "SB"). Empty when it doesn't say.
fn stated_directions(text: &str) -> Vec<f64> {
    let lower = text.to_lowercase();
    let mut found = Vec::new();
    for word in lower.split(|c: char| !c.is_ascii_alphabetic()) {
        match word {
            "northbound" | "nb" => found.push(0.0),
            "eastbound" | "eb" => found.push(90.0),
            "southbound" | "sb" => found.push(180.0),
            "westbound" | "wb" => found.push(270.0),
            _ => {}
        }
    }
    // "north and southbound" leaves "north" bare; the suffix applies to both.
    if lower.contains("north and south") || lower.contains("south and north") {
        found.extend([0.0, 180.0]);
    }
    if lower.contains("east and west") || lower.contains("west and east") {
        found.extend([90.0, 270.0]);
    }
    found
}

/// False for something that applies only to the other carriageway: it names a
/// direction and the route runs the opposite way.
fn applies_to_direction(condition: &Condition, route_bearing: f64) -> bool {
    let directions = stated_directions(&format!("{} {}", condition.title, condition.detail));
    directions.is_empty() || directions.iter().any(|bearing| angle_between(*bearing, route_bearing) <= 110.0)
}

/// An official or rider-reported condition with the line it covers (one point for most).
pub struct Located {
    pub condition: Condition,
    pub shape: Vec<LatLon>,
    pub corridor_m: f64,
}

/// Place conditions along `track`: those on or right beside it, nearest the
/// start first. Pure, so the corridor rules can be tested.
pub fn place_along(track: &Track, located: Vec<Located>) -> Vec<Update> {
    let mut seen: Vec<String> = Vec::new();
    let mut updates: Vec<Update> = Vec::new();
    for item in located {
        let condition = item.condition;
        if seen.contains(&condition.id) {
            continue;
        }
        // Every vertex counts, so a long jam is placed where the route reaches it.
        let best = item
            .shape
            .iter()
            .filter_map(|point| track.project(*point).map(|found| (*point, found)))
            .filter(|(_, found)| found.off_m <= item.corridor_m && applies_to_direction(&condition, found.bearing_deg))
            .min_by(|a, b| a.1.along_m.total_cmp(&b.1.along_m));
        let (position, along_m, off_m) = match best {
            Some((point, found)) => (Some(point), found.along_m, found.off_m),
            // An alert for the whole area (a weather warning) is listed once, at the start.
            None if condition.latitude.is_none() && item.shape.is_empty() => (None, 0.0, 0.0),
            None => continue,
        };
        // The same notice filed twice by a feed (two ids, one place, one text) is shown once.
        if updates.iter().any(|known| known.kind == condition.kind && known.title == condition.title && known.detail == condition.detail && known.along_m.abs_diff(along_m.round() as u64) < 30) {
            continue;
        }
        seen.push(condition.id.clone());
        updates.push(Update {
            id: condition.id,
            kind: condition.kind,
            severity: condition.severity.clamp(1, 3),
            title: condition.title,
            detail: condition.detail,
            road: condition.road,
            place: condition.place,
            source: condition.source,
            latitude: position.map(|p| p[0]),
            longitude: position.map(|p| p[1]),
            along_m: along_m.round() as u64,
            off_route_m: off_m.round() as u64,
        });
    }
    updates.sort_by(|a, b| a.along_m.cmp(&b.along_m).then(b.severity.cmp(&a.severity)));
    updates.truncate(MAX_UPDATES);
    updates
}

/// Everything worth telling a rider about on the road ahead. `riders` are the
/// hazards reported by riders (the caller reads them from the shared map).
pub async fn updates_along(points: &[LatLon], riders: Vec<Condition>) -> UpdatesReply {
    let track = Track::new(points);
    let started = Instant::now();
    // The official feeds answer for a circle; long routes need a few circles.
    let chunks = ((track.length_m() / 1_000.0 / FEED_CHUNK_KM).ceil() as usize).clamp(1, 3);
    let per_chunk = points.len().div_ceil(chunks).max(2);
    let circles: Vec<(f64, f64, f64)> = points.chunks(per_chunk).take(3).filter(|chunk| !chunk.is_empty()).map(route_centre).collect();
    let reports = futures_util::future::join_all(circles.iter().map(|(lat, lon, radius)| road_conditions::nearby(*lat, *lon, radius.clamp(3.0, road_conditions::MAX_RADIUS_KM)))).await;

    let mut located: Vec<Located> = Vec::new();
    let mut sources: Vec<SourceStatus> = Vec::new();
    for report in reports {
        for condition in report.conditions {
            let shape = match (condition.latitude, condition.longitude) {
                (Some(lat), Some(lon)) => vec![[lat, lon]],
                _ => Vec::new(),
            };
            located.push(Located { condition, shape, corridor_m: OFFICIAL_CORRIDOR_M });
        }
        for status in report.sources {
            match sources.iter_mut().find(|known| known.name == status.name) {
                Some(known) => {
                    if !status.ok {
                        known.ok = false;
                        known.note = status.note;
                    }
                    known.age_seconds = known.age_seconds.max(status.age_seconds);
                }
                None => sources.push(status),
            }
        }
    }
    for condition in riders {
        let shape = match (condition.latitude, condition.longitude) {
            (Some(lat), Some(lon)) => vec![[lat, lon]],
            _ => Vec::new(),
        };
        located.push(Located { condition, shape, corridor_m: PRECISE_CORRIDOR_M });
    }
    let mut live = "none";
    if traffic::api_key().is_some() {
        match traffic::incidents_along(points).await {
            Ok(incidents) => {
                live = "live";
                located.extend(incidents.into_iter().map(|(condition, shape)| Located { condition, shape, corridor_m: PRECISE_CORRIDOR_M }));
                sources.push(SourceStatus { name: "tomtom", ok: true, note: String::new(), age_seconds: Some(0) });
            }
            Err(reason) => {
                tracing::warn!(reason = %reason, "nav_incidents_failed");
                sources.push(SourceStatus { name: "tomtom", ok: false, note: "Live traffic incidents aren't available right now.".to_owned(), age_seconds: None });
            }
        }
    }
    let updates = place_along(&track, located);
    tracing::info!(count = updates.len(), ms = started.elapsed().as_millis() as u64, "nav_updates");
    UpdatesReply { updates, sources, traffic: live }
}

/// What the rider asked about the route Surface is navigating, when their
/// whole turn is that question. Anything longer goes to the model.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RouteQuestion {
    NextTurn,
    Arrival,
}

/// "What's my next turn?" or "how long until I arrive?", said on its own.
pub fn route_question(text: &str) -> Option<RouteQuestion> {
    let words: Vec<String> = text.to_lowercase().split(|c: char| !c.is_alphanumeric() && c != '\'').filter(|word| !word.is_empty()).map(str::to_owned).collect();
    let core: Vec<&str> = words.iter().map(String::as_str).filter(|word| !["marie", "hey", "okay", "ok", "please", "so", "um", "uh", "now", "again"].contains(word)).collect();
    let joined = core.join(" ");
    const NEXT_TURN: [&str; 18] = [
        "what's my next turn", "whats my next turn", "what is my next turn", "what's the next turn", "whats the next turn", "what is the next turn", "next turn",
        "what's my next direction", "what is my next direction", "what's the next direction", "next direction", "what's the next step", "what's my next step",
        "where do i turn", "where do i turn next", "when do i turn", "where am i turning", "what do i do next",
    ];
    const ARRIVAL: [&str; 16] = [
        "how long until i arrive", "how long till i arrive", "how long until i get there", "how long till i get there", "how much longer", "how much further", "how much farther",
        "how far to go", "how far is it", "how far left", "when do i arrive", "when will i arrive", "when do i get there", "when will i get there", "what's my eta", "what is my eta",
    ];
    if NEXT_TURN.contains(&joined.as_str()) {
        Some(RouteQuestion::NextTurn)
    } else if ARRIVAL.contains(&joined.as_str()) {
        Some(RouteQuestion::Arrival)
    } else {
        None
    }
}

/// One or two spoken sentences from a `get_navigation_status` result.
pub fn route_answer(question: RouteQuestion, status: &Value) -> String {
    let text = |key: &str| status.get(key).and_then(Value::as_str).unwrap_or("").trim().to_owned();
    match status.get("status").and_then(Value::as_str) {
        Some("navigating" | "off_route") => {}
        Some("arrived") => return "You've arrived.".to_owned(),
        Some("no_route") => return "You're not navigating a route in Surface right now.".to_owned(),
        _ => return status.get("message").or_else(|| status.get("error")).and_then(Value::as_str).unwrap_or("I couldn't check your route just now.").to_owned(),
    }
    let arrival = {
        let (time, distance, clock) = (text("remaining_time"), text("remaining_distance"), text("arrival_time"));
        match (time.is_empty(), distance.is_empty(), clock.is_empty()) {
            (true, _, _) => String::new(),
            (false, false, false) => format!("{time} to go, {distance}. You'll arrive around {clock}."),
            (false, false, true) => format!("{time} to go, {distance}."),
            (false, true, _) => format!("{time} to go."),
        }
    };
    if question == RouteQuestion::Arrival {
        return if arrival.is_empty() { "I can't tell how long is left right now.".to_owned() } else { capitalised(&arrival) };
    }
    let instruction = status.pointer("/next/instruction").and_then(Value::as_str).unwrap_or("").trim().trim_end_matches('.');
    if instruction.is_empty() {
        return if arrival.is_empty() { "There are no more turns on this route.".to_owned() } else { format!("No more turns. {}", capitalised(&arrival)) };
    }
    let distance = status.pointer("/next/distance").and_then(Value::as_str).unwrap_or("").trim();
    let mut answer = if distance.is_empty() { format!("{instruction}.") } else { format!("{instruction}, in {distance}.") };
    let then = text("then");
    if !then.is_empty() {
        answer.push_str(&format!(" Then {}.", lower_first(then.trim_end_matches('.'))));
    }
    if status.get("status").and_then(Value::as_str) == Some("off_route") {
        answer = format!("You're off the route. Once you're back on it: {}", lower_first(&answer));
    }
    answer
}

fn capitalised(text: &str) -> String {
    let mut letters = text.chars();
    letters.next().map(|first| first.to_uppercase().collect::<String>() + letters.as_str()).unwrap_or_default()
}

/// "Turn left onto Main Street" in the middle of a sentence. A road number
/// or a name at the start ("US-101 …") keeps its capitals.
fn lower_first(text: &str) -> String {
    let first_word = text.split_whitespace().next().unwrap_or("");
    if first_word.chars().skip(1).any(|c| c.is_uppercase() || c.is_ascii_digit()) {
        return text.to_owned();
    }
    let mut letters = text.chars();
    letters.next().map(|first| first.to_lowercase().collect::<String>() + letters.as_str()).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_merge_at_the_foot_of_a_ramp_is_not_announced_separately() {
        let step = |kind, reference: &str, at, distance| {
            let mut raw = Raw::new(kind);
            (raw.reference, raw.at, raw.distance, raw.duration) = (reference.to_owned(), at, distance, distance / 20.0);
            raw
        };
        let raws = [step(Kind::Depart, "", 0, 900.0), step(Kind::OnRamp, "I-880 S", 10, 480.0), step(Kind::Merge, "I-880", 20, 21_000.0), step(Kind::Arrive, "", 90, 0.0)];
        let steps = build_steps(&raws, 90);
        assert_eq!(steps.iter().map(|step| step.maneuver).collect::<Vec<_>>(), ["depart", "on_ramp", "arrive"]);
        assert_eq!((steps[1].distance_m, steps[1].point_index), (21_480, 10), "the ramp step now runs to the next real maneuver");
        // A merge onto a different road, or after a long connector, is still its own step.
        let other = [step(Kind::Depart, "", 0, 900.0), step(Kind::OnRamp, "CA-84 W", 10, 480.0), step(Kind::Merge, "I-880", 20, 5_000.0), step(Kind::Arrive, "", 90, 0.0)];
        assert_eq!(build_steps(&other, 90).len(), 4);
        let long = [step(Kind::Depart, "", 0, 900.0), step(Kind::OnRamp, "I-880 S", 10, 2_500.0), step(Kind::Merge, "I-880", 20, 5_000.0), step(Kind::Arrive, "", 90, 0.0)];
        assert_eq!(build_steps(&long, 90).len(), 4);
    }
    use serde_json::json;

    fn condition(id: &str, kind: &'static str, at: Option<LatLon>, title: &str, detail: &str) -> Condition {
        Condition {
            id: id.to_owned(),
            source: "caltrans",
            kind,
            severity: 2,
            title: title.to_owned(),
            detail: detail.to_owned(),
            road: String::new(),
            place: String::new(),
            latitude: at.map(|p| p[0]),
            longitude: at.map(|p| p[1]),
            starts_unix: None,
            ends_unix: None,
            distance_km: None,
            bearing_deg: None,
        }
    }

    /// A straight line running due east from Fremont, about 8.9 km long.
    fn east_line() -> Vec<LatLon> {
        (0..=10).map(|i| [37.5, -122.0 + f64::from(i) * 0.01]).collect()
    }

    #[test]
    fn a_point_beside_the_line_is_measured_along_and_off_it() {
        let track = Track::new(&east_line());
        let found = track.project([37.5009, -121.95]).expect("a line");
        assert!((found.along_m - 4_400.0).abs() < 60.0, "along {}", found.along_m);
        assert!((found.off_m - 100.0).abs() < 5.0, "off {}", found.off_m);
        assert!((found.bearing_deg - 90.0).abs() < 0.5);
    }

    #[test]
    fn a_point_past_the_end_is_measured_to_the_end() {
        let track = Track::new(&east_line());
        let found = track.project([37.5, -121.8]).expect("a line");
        assert!((found.along_m - track.length_m()).abs() < 1.0);
        assert!(found.off_m > 8_000.0);
    }

    #[test]
    fn a_single_point_is_not_a_route() {
        assert!(Track::new(&[[37.5, -122.0]]).project([37.5, -122.0]).is_none());
    }

    #[test]
    fn route_length_matches_the_distance_between_the_ends_on_a_straight_line() {
        let line = east_line();
        let track = Track::new(&line);
        assert!((track.length_m() - distance_m(line[0], line[10])).abs() < 1.0);
    }

    #[test]
    fn thinning_keeps_the_protected_points_and_the_shape() {
        // A gentle arc of 600 points with a protected point in the middle of a nearly straight stretch.
        let arc: Vec<LatLon> = (0..600).map(|i| [37.3 + f64::from(i) * 0.0001, -121.9 + (f64::from(i) * 0.01).sin() * 0.002]).collect();
        let (thinned, map) = thin_to(arc.clone(), &[299], 80);
        assert!(thinned.len() <= 80, "{}", thinned.len());
        assert!(thinned.contains(&arc[299]), "protected point survived");
        assert_eq!(thinned.first(), arc.first());
        assert_eq!(thinned.last(), arc.last());
        assert_eq!(thinned[map[299]], arc[299]);
        // The thinned line stays within a few tens of metres of the original.
        let track = Track::new(&thinned);
        let worst = arc.iter().filter_map(|p| track.project(*p)).map(|found| found.off_m).fold(0.0, f64::max);
        assert!(worst < 60.0, "worst {worst}");
    }

    #[test]
    fn a_short_line_is_left_alone() {
        let (same, map) = thin_to(east_line(), &[], 5_000);
        assert_eq!(same.len(), 11);
        assert_eq!(map, (0..11).collect::<Vec<_>>());
    }

    #[test]
    fn route_numbers_are_written_the_way_signs_show_them() {
        assert_eq!(normalise_ref("I 880"), "I-880");
        assert_eq!(normalise_ref("US 101 North"), "US-101 N");
        assert_eq!(normalise_ref("CA 84;CA 92"), "CA-84");
        assert_eq!(normalise_ref("I-680 N"), "I-680 N");
        assert_eq!(normalise_ref(""), "");
    }

    #[test]
    fn ramp_signs_are_split_into_road_and_place() {
        assert_eq!(split_destinations("US 101 North: San Francisco"), ("US-101 N".to_owned(), "San Francisco".to_owned()));
        assert_eq!(split_destinations("Thornton Avenue, Paseo Padre Parkway"), (String::new(), "Thornton Avenue".to_owned()));
        assert_eq!(split_destinations(""), (String::new(), String::new()));
    }

    #[test]
    fn ordinals_are_spoken_correctly() {
        let spoken: Vec<String> = [1, 2, 3, 4, 11, 12, 13, 21].iter().map(|n| ordinal(*n)).collect();
        assert_eq!(spoken, ["1st", "2nd", "3rd", "4th", "11th", "12th", "13th", "21st"]);
    }

    // Trimmed from a real routing.openstreetmap.de answer (steps=true, geojson):
    // Fremont, through a freeway ramp, a mini-roundabout chain and a name change.
    const OSRM_ROUNDABOUT: &str = r#"{"code":"Ok","routes":[{"distance":9931.4,"duration":988.4,"legs":[{"steps":[
      {"distance":410,"duration":61,"name":"Vincente Street","maneuver":{"type":"depart","modifier":"right","bearing_after":238},"geometry":{"coordinates":[[-121.9886,37.5483],[-121.9890,37.5480]]}},
      {"distance":128,"duration":14,"name":"Cabrillo Court","maneuver":{"type":"end of road","modifier":"right","bearing_after":310},"geometry":{"coordinates":[[-121.9890,37.5480],[-121.9900,37.5486]]}},
      {"distance":3569,"duration":186,"name":"Decoto Road","maneuver":{"type":"turn","modifier":"left","bearing_after":310},"geometry":{"coordinates":[[-121.9900,37.5486],[-121.9950,37.5500]]}},
      {"distance":408,"duration":35,"name":"","exits":"36","destinations":"Thornton Avenue, Paseo Padre Parkway","maneuver":{"type":"off ramp","modifier":"slight right","bearing_after":237},"geometry":{"coordinates":[[-121.9950,37.5500],[-121.9960,37.5490]]}},
      {"distance":118,"duration":14,"name":"Paseo Padre Parkway","maneuver":{"type":"turn","modifier":"left","bearing_after":234},"geometry":{"coordinates":[[-121.9960,37.5490],[-121.9970,37.5485]]}},
      {"distance":2455,"duration":165,"name":"Thornton Avenue","maneuver":{"type":"new name","modifier":"straight","bearing_after":157},"geometry":{"coordinates":[[-121.9970,37.5485],[-121.9900,37.5300]]}},
      {"distance":409,"duration":37,"name":"Willow Street","maneuver":{"type":"turn","modifier":"right","bearing_after":157},"geometry":{"coordinates":[[-121.9900,37.5300],[-121.9890,37.5280]]}},
      {"distance":26,"duration":2,"name":"Willow Street","maneuver":{"type":"roundabout","modifier":"slight right","exit":2,"bearing_after":198},"geometry":{"coordinates":[[-121.9890,37.5280],[-121.9889,37.5279]]}},
      {"distance":217,"duration":20,"name":"Niles Boulevard","maneuver":{"type":"exit roundabout","modifier":"right","exit":2,"bearing_after":151},"geometry":{"coordinates":[[-121.9889,37.5279],[-121.9870,37.5270]]}},
      {"distance":32,"duration":10,"name":"","maneuver":{"type":"turn","modifier":"straight","bearing_after":151},"geometry":{"coordinates":[[-121.9870,37.5270],[-121.9865,37.5268]]}},
      {"distance":0,"duration":0,"name":"","maneuver":{"type":"arrive","bearing_after":0},"geometry":{"coordinates":[[-121.9865,37.5268],[-121.9865,37.5268]]}}
    ]}]}]}"#;

    fn first_route(text: &str) -> Route {
        let value: Value = serde_json::from_str(text).expect("fixture parses");
        finish(parse_osrm(&value).into_iter().next().expect("a route"), 0).expect("a route")
    }

    #[test]
    fn a_real_osrm_route_reads_as_clear_steps() {
        let route = first_route(OSRM_ROUNDABOUT);
        let spoken: Vec<&str> = route.steps.iter().map(|step| step.instruction.as_str()).collect();
        assert_eq!(
            spoken,
            [
                "Head southwest on Vincente Street",
                "At the end of the road, turn right onto Cabrillo Court",
                "Turn left onto Decoto Road",
                "Take exit 36 toward Thornton Avenue",
                "Turn left onto Paseo Padre Parkway",
                "Turn right onto Willow Street",
                "At the roundabout, take the 2nd exit onto Niles Boulevard",
                "You have arrived",
            ]
        );
        // The name change onto Thornton Avenue is folded into the turn before it.
        assert_eq!(route.steps[4].distance_m, 118 + 2455);
        // The roundabout covers going round it and the first stretch after it, and the "straight" blip.
        assert_eq!(route.steps[6].distance_m, 26 + 217 + 32);
        assert_eq!(route.steps[6].exit.as_deref(), Some("2"));
        assert_eq!(route.steps[3].exit.as_deref(), Some("36"));
    }

    #[test]
    fn steps_start_with_departure_and_end_with_arrival_on_the_last_point() {
        let route = first_route(OSRM_ROUNDABOUT);
        let (first, last) = (route.steps.first().expect("a step"), route.steps.last().expect("a step"));
        assert_eq!((first.maneuver, first.point_index), ("depart", 0));
        assert_eq!((last.maneuver, last.point_index, last.distance_m), ("arrive", route.points.len() - 1, 0));
        assert!(route.steps.windows(2).all(|pair| pair[0].point_index <= pair[1].point_index));
        assert_eq!(route.id, "r0");
        assert_eq!(route.traffic_delay_s, None);
        assert!(route.congestion.is_empty());
        assert_eq!(route.duration_s, route.typical_duration_s);
    }

    #[test]
    fn instructions_never_contain_a_distance() {
        let route = first_route(OSRM_ROUNDABOUT);
        for step in &route.steps {
            let text = step.instruction.to_lowercase();
            assert!(!text.contains(" mile") && !text.contains(" feet") && !text.contains(" km") && !text.contains(" meters"), "{text}");
        }
    }

    #[test]
    fn points_are_five_decimals_and_maneuver_points_sit_on_their_streets() {
        let route = first_route(OSRM_ROUNDABOUT);
        for point in &route.points {
            assert!(((point[0] * 1e5).round() - point[0] * 1e5).abs() < 1e-6);
        }
        // The turn onto Decoto Road happens at the point where that street's line begins.
        assert_eq!(route.points[route.steps[2].point_index], [37.5486, -121.99]);
    }

    // Trimmed from a real answer for San Jose to Berkeley: a ramp onto US-101 with its direction
    // signed, the merge that follows, an exit, and a fork with a route number.
    const OSRM_FREEWAY: &str = r#"{"code":"Ok","routes":[{"distance":40000,"duration":2400,"legs":[{"steps":[
      {"distance":140,"duration":20,"name":"View Street","maneuver":{"type":"depart","bearing_after":27},"geometry":{"coordinates":[[-122.0800,37.3800],[-122.0790,37.3810]]}},
      {"distance":264,"duration":23,"name":"","destinations":"US 101 North: San Francisco","maneuver":{"type":"on ramp","modifier":"right","bearing_after":126},"geometry":{"coordinates":[[-122.0790,37.3810],[-122.0700,37.3900]]}},
      {"distance":10150,"duration":437,"name":"Bayshore Freeway","ref":"US 101","maneuver":{"type":"merge","modifier":"slight left","bearing_after":285},"geometry":{"coordinates":[[-122.0700,37.3900],[-122.1000,37.4400]]}},
      {"distance":392,"duration":36,"name":"","exits":"404","destinations":"Willow Road","maneuver":{"type":"off ramp","modifier":"slight right","bearing_after":313},"geometry":{"coordinates":[[-122.1000,37.4400],[-122.1100,37.4500]]}},
      {"distance":10935,"duration":562,"name":"Warren Freeway","ref":"CA 13","destinations":"CA 13: Berkeley, Warren Freeway","maneuver":{"type":"fork","modifier":"slight right","bearing_after":336},"geometry":{"coordinates":[[-122.1100,37.4500],[-122.2000,37.8000]]}},
      {"distance":0,"duration":0,"name":"South Hall Road","maneuver":{"type":"arrive","modifier":"right","bearing_after":0},"geometry":{"coordinates":[[-122.2000,37.8000],[-122.2000,37.8000]]}}
    ]}]}]}"#;

    #[test]
    fn freeway_maneuvers_use_route_numbers_and_the_direction_signed_on_the_ramp() {
        let route = first_route(OSRM_FREEWAY);
        let spoken: Vec<&str> = route.steps.iter().map(|step| step.instruction.as_str()).collect();
        assert_eq!(
            spoken,
            [
                "Head northeast on View Street",
                "Take the ramp onto US-101 N toward San Francisco",
                "Take exit 404 toward Willow Road",
                "Keep right at the fork onto CA-13 N",
                "You have arrived. Your destination is on the right",
            ]
        );
        assert_eq!(route.summary, "US-101 N and CA-13 N");
    }

    #[test]
    fn a_route_with_ramps_counts_as_using_a_freeway() {
        let value: Value = serde_json::from_str(OSRM_FREEWAY).expect("fixture");
        assert!(uses_freeway(&parse_osrm(&value)[0]));
        let value: Value = serde_json::from_str(OSRM_ROUNDABOUT).expect("fixture");
        // The Fremont fixture leaves Decoto Road by an exit ramp.
        assert!(uses_freeway(&parse_osrm(&value)[0]));
    }

    // The documented shape of TomTom's Calculate Route answer with
    // sectionType=traffic, instructionsType=text and computeTravelTimeFor=all
    // (trimmed; Bay Area coordinates in place of the docs' Amsterdam ones).
    const TOMTOM_ROUTE: &str = r#"{"formatVersion":"0.0.12","routes":[{
      "summary":{"lengthInMeters":30100,"travelTimeInSeconds":2100,"trafficDelayInSeconds":420,"noTrafficTravelTimeInSeconds":1680,"liveTrafficIncidentsTravelTimeInSeconds":2100,"departureTime":"2026-12-05T08:00:00-08:00","arrivalTime":"2026-12-05T08:35:00-08:00"},
      "legs":[{"summary":{"lengthInMeters":30100,"travelTimeInSeconds":2100},"points":[
        {"latitude":37.54850,"longitude":-122.03600},{"latitude":37.54800,"longitude":-122.03000},{"latitude":37.50000,"longitude":-121.98000},
        {"latitude":37.45000,"longitude":-121.93000},{"latitude":37.40000,"longitude":-121.90000},{"latitude":37.33820,"longitude":-121.88630}]}],
      "sections":[
        {"startPointIndex":2,"endPointIndex":4,"sectionType":"TRAFFIC","simpleCategory":"JAM","effectiveSpeedInKmh":22,"delayInSeconds":300,"magnitudeOfDelay":2},
        {"startPointIndex":4,"endPointIndex":5,"sectionType":"TRAFFIC","simpleCategory":"ROAD_CLOSURE","magnitudeOfDelay":4},
        {"startPointIndex":0,"endPointIndex":1,"sectionType":"TRAFFIC","simpleCategory":"ROAD_WORK","magnitudeOfDelay":0},
        {"startPointIndex":0,"endPointIndex":5,"sectionType":"CAR_TRAIN"}],
      "guidance":{"instructions":[
        {"routeOffsetInMeters":0,"travelTimeInSeconds":0,"point":{"latitude":37.5485,"longitude":-122.036},"pointIndex":0,"instructionType":"LOCATION_DEPARTURE","street":"McDonald Avenue","maneuver":"DEPART","message":"Leave from McDonald Avenue"},
        {"routeOffsetInMeters":150,"travelTimeInSeconds":20,"pointIndex":1,"instructionType":"TURN","street":"Thornton Avenue","turnAngleInDecimalDegrees":-90,"drivingSide":"RIGHT","maneuver":"TURN_LEFT","message":"Turn left onto Thornton Avenue"},
        {"routeOffsetInMeters":900,"travelTimeInSeconds":90,"pointIndex":1,"instructionType":"ROAD_CHANGE","street":"Thornton Avenue","maneuver":"STRAIGHT"},
        {"routeOffsetInMeters":1500,"travelTimeInSeconds":140,"pointIndex":2,"instructionType":"TURN","roadNumbers":["I-880 N"],"street":"Nimitz Freeway","signpostText":"Oakland","junctionType":"REGULAR","maneuver":"ENTER_FREEWAY"},
        {"routeOffsetInMeters":24000,"travelTimeInSeconds":1500,"pointIndex":3,"instructionType":"TURN","exitNumber":"12B","signpostText":"Mowry Avenue","street":"Mowry Avenue","maneuver":"TAKE_EXIT"},
        {"routeOffsetInMeters":24800,"travelTimeInSeconds":1580,"pointIndex":4,"instructionType":"TURN","junctionType":"ROUNDABOUT","roundaboutExitNumber":2,"street":"Niles Boulevard","maneuver":"ROUNDABOUT_RIGHT"},
        {"routeOffsetInMeters":30100,"travelTimeInSeconds":2100,"pointIndex":5,"instructionType":"LOCATION_ARRIVAL","maneuver":"ARRIVE_LEFT"}]}}]}"#;

    #[test]
    fn a_tomtom_route_carries_live_traffic_and_its_own_guidance() {
        let value: Value = serde_json::from_str(TOMTOM_ROUTE).expect("fixture");
        let route = finish(parse_tomtom(&value).into_iter().next().expect("a route"), 0).expect("route");
        assert_eq!((route.distance_m, route.duration_s, route.typical_duration_s, route.traffic_delay_s), (30_100, 2_100, 1_680, Some(420)));
        assert_eq!(route.points.len(), 6);
        // Jam sections become congestion; closures are "stopped"; road works and other section kinds are not congestion.
        assert_eq!(
            route.congestion,
            vec![Congestion { from_index: 2, to_index: 4, level: "heavy" }, Congestion { from_index: 4, to_index: 5, level: "stopped" }]
        );
        let spoken: Vec<&str> = route.steps.iter().map(|step| step.instruction.as_str()).collect();
        assert_eq!(
            spoken,
            [
                "Head east on McDonald Avenue",
                "Turn left onto Thornton Avenue",
                "Take the ramp onto I-880 N toward Oakland",
                "Take exit 12B toward Mowry Avenue",
                "At the roundabout, take the 2nd exit onto Niles Boulevard",
                "You have arrived. Your destination is on the left",
            ]
        );
        // Distances come from the offsets between instructions; the no-op "straight" folded into the turn.
        assert_eq!(route.steps[1].distance_m, 1_350);
        assert_eq!(route.steps[5].point_index, 5);
    }

    #[test]
    fn unknown_tomtom_maneuvers_are_ignored_not_fatal() {
        assert_eq!(tomtom_kind("SOMETHING_NEW", None).0, Kind::Trivial);
        assert_eq!(tomtom_kind("KEEP_LEFT", None), (Kind::Fork, Some("slight_left")));
        assert_eq!(tomtom_kind("ENTER_MOTORWAY", Some(20.0)), (Kind::OnRamp, Some("slight_right")));
    }

    #[test]
    fn answers_with_no_route_or_garbage_give_no_candidates() {
        assert!(parse_osrm(&json!({"code": "NoRoute"})).is_empty());
        assert!(parse_osrm(&json!({"routes": [{"legs": "x"}]})).is_empty());
        assert!(parse_tomtom(&json!({"routes": [{"summary": {"lengthInMeters": 5}}]})).is_empty());
        assert!(parse_tomtom(&json!({"error": {"description": "Bad key"}})).is_empty());
    }

    #[test]
    fn a_long_route_is_thinned_but_every_maneuver_point_survives() {
        let mut points: Vec<LatLon> = (0..9_000).map(|i| [37.0 + f64::from(i) * 0.00002, -122.0 + (f64::from(i) * 0.003).sin() * 0.003]).collect();
        points.dedup();
        let mut raws: Vec<Raw> = vec![Raw::new(Kind::Depart)];
        for at in [1_234usize, 4_000, 4_001, 8_000] {
            let mut turn = Raw::new(Kind::Turn);
            turn.modifier = Some("left");
            turn.at = at;
            turn.distance = 100.0;
            raws.push(turn);
        }
        let mut arrive = Raw::new(Kind::Arrive);
        arrive.at = points.len() - 1;
        raws.push(arrive);
        let wanted: Vec<LatLon> = [1_234usize, 4_000, 4_001, 8_000].iter().map(|i| [(points[*i][0] * 1e5).round() / 1e5, (points[*i][1] * 1e5).round() / 1e5]).collect();
        let candidate = Candidate { points, raws, distance_m: 20_000.0, duration_s: 900.0, typical_s: 900.0, delay_s: None, congestion: vec![(2_000, 3_000, "slow")] };
        let route = finish(candidate, 1).expect("route");
        assert!(route.points.len() <= MAX_ROUTE_POINTS, "{}", route.points.len());
        assert_eq!(route.id, "r1");
        for (step, wanted) in route.steps[1..5].iter().zip(&wanted) {
            assert_eq!(&route.points[step.point_index], wanted);
        }
        assert_eq!(route.steps.len(), 6);
        let stripe = &route.congestion[0];
        assert!(stripe.from_index < stripe.to_index && stripe.to_index < route.points.len());
    }

    #[test]
    fn route_cache_keys_ignore_gps_jitter_but_not_the_trip() {
        let base = PlanRequest { from: [37.54850, -122.03600], to: [37.33820, -121.88630], heading_deg: Some(10.0), avoid_highways: false };
        let jitter = PlanRequest { from: [37.548504, -122.036002], heading_deg: Some(20.0), ..base.clone() };
        assert_eq!(cache_key(&base), cache_key(&jitter));
        let elsewhere = PlanRequest { to: [37.8044, -122.2712], ..base.clone() };
        assert_ne!(cache_key(&base), cache_key(&elsewhere));
        assert_ne!(cache_key(&base), cache_key(&PlanRequest { avoid_highways: true, ..base.clone() }));
    }

    #[test]
    fn provider_urls_carry_heading_and_avoidance() {
        let request = PlanRequest { from: [37.5485, -122.036], to: [37.3382, -121.8863], heading_deg: Some(370.0), avoid_highways: true };
        let osrm = osrm_url(&request, true);
        assert!(osrm.contains("-122.03600,37.54850;-121.88630,37.33820"), "OSRM takes longitude first: {osrm}");
        assert!(osrm.contains("bearings=10,60;"));
        assert!(!osrm_url(&request, false).contains("bearings"));
        let tomtom = tomtom_url(&request, "KEY");
        assert!(tomtom.contains("37.54850,-122.03600:37.33820,-121.88630"), "TomTom takes latitude first");
        assert!(tomtom.contains("vehicleHeading=10") && tomtom.contains("avoid=motorways") && tomtom.contains("sectionType=traffic"));
    }

    #[test]
    fn things_on_the_route_are_listed_in_driving_order_and_things_beside_it_are_not() {
        let track = Track::new(&east_line());
        let located = vec![
            Located { condition: condition("far", "incident", Some([37.5, -121.92]), "Crash", ""), shape: vec![[37.5, -121.92]], corridor_m: 250.0 },
            Located { condition: condition("near", "closure", Some([37.5008, -121.97]), "Lane closed", ""), shape: vec![[37.5008, -121.97]], corridor_m: 250.0 },
            // A frontage road 600 m south of the route.
            Located { condition: condition("frontage", "incident", Some([37.4946, -121.96]), "Crash on Frontage Rd", ""), shape: vec![[37.4946, -121.96]], corridor_m: 250.0 },
            Located { condition: condition("elsewhere", "incident", Some([38.0, -121.0]), "Far away", ""), shape: vec![[38.0, -121.0]], corridor_m: 250.0 },
        ];
        let updates = place_along(&track, located);
        let ids: Vec<&str> = updates.iter().map(|update| update.id.as_str()).collect();
        assert_eq!(ids, ["near", "far"]);
        assert!(updates[0].along_m < updates[1].along_m);
        assert!(updates[0].off_route_m < 100);
    }

    #[test]
    fn the_other_carriageway_is_left_out_when_the_text_names_a_direction() {
        // The route runs east.
        let track = Track::new(&east_line());
        let located = vec![
            Located { condition: condition("west", "closure", Some([37.5, -121.97]), "Lane closure", "lane 1 of 2 closed · westbound"), shape: vec![[37.5, -121.97]], corridor_m: 250.0 },
            Located { condition: condition("east", "closure", Some([37.5, -121.96]), "Lane closure", "lane 1 of 2 closed · eastbound"), shape: vec![[37.5, -121.96]], corridor_m: 250.0 },
            Located { condition: condition("both", "closure", Some([37.5, -121.95]), "Lane closure", "east and westbound"), shape: vec![[37.5, -121.95]], corridor_m: 250.0 },
            Located { condition: condition("silent", "incident", Some([37.5, -121.94]), "Crash", ""), shape: vec![[37.5, -121.94]], corridor_m: 250.0 },
        ];
        let ids: Vec<String> = place_along(&track, located).into_iter().map(|update| update.id).collect();
        assert_eq!(ids, ["east", "both", "silent"]);
    }

    #[test]
    fn the_same_notice_filed_twice_is_shown_once() {
        let track = Track::new(&east_line());
        let twice = |id: &str| Located { condition: condition(id, "closure", Some([37.5, -121.95]), "Road closed", "Flooding"), shape: vec![[37.5, -121.95]], corridor_m: 250.0 };
        assert_eq!(place_along(&track, vec![twice("a"), twice("b")]).len(), 1);
    }

    #[test]
    fn an_area_alert_is_listed_once_at_the_start_with_no_position() {
        let track = Track::new(&east_line());
        let alert = condition("nws-1", "weather", None, "Wind Advisory", "");
        let updates = place_along(&track, vec![Located { condition: alert.clone(), shape: Vec::new(), corridor_m: 250.0 }, Located { condition: alert, shape: Vec::new(), corridor_m: 250.0 }]);
        assert_eq!(updates.len(), 1);
        assert_eq!((updates[0].along_m, updates[0].latitude, updates[0].longitude), (0, None, None));
    }

    #[test]
    fn a_long_jam_is_placed_where_the_route_first_reaches_it() {
        let track = Track::new(&east_line());
        let jam = condition("jam", "traffic", Some([37.5, -121.95]), "Slow traffic", "");
        let shape = vec![[37.5, -121.93], [37.5, -121.95], [37.5, -121.97]];
        let updates = place_along(&track, vec![Located { condition: jam, shape, corridor_m: 120.0 }]);
        assert_eq!(updates.len(), 1);
        assert!((updates[0].along_m as f64 - 2_650.0).abs() < 60.0, "{}", updates[0].along_m);
        assert_eq!(updates[0].longitude, Some(-121.97));
    }

    #[test]
    fn the_search_circle_covers_the_whole_route() {
        let (lat, lon, radius) = route_centre(&east_line());
        assert!((lat - 37.5).abs() < 1e-9 && (lon - -121.95).abs() < 1e-9);
        assert!(radius > 4.4 && radius < 6.0, "{radius}");
    }

    #[test]
    fn route_questions_are_recognised_only_when_they_are_the_whole_request() {
        for said in ["What's my next turn?", "Hey Marie, what is the next turn", "next turn", "Where do I turn?", "what's the next direction"] {
            assert_eq!(route_question(said), Some(RouteQuestion::NextTurn), "{said}");
        }
        for said in ["How long until I arrive?", "how much longer", "Marie, when do I get there", "what's my ETA"] {
            assert_eq!(route_question(said), Some(RouteQuestion::Arrival), "{said}");
        }
        for said in ["how far is it to Lisbon", "what's my next turn signal for", "next song", "where do I turn off the traction control", "how long until sunset"] {
            assert_eq!(route_question(said), None, "{said}");
        }
    }

    #[test]
    fn route_answers_are_one_or_two_short_spoken_sentences() {
        let status = serde_json::json!({"status": "navigating", "next": {"instruction": "Turn right onto Mowry Avenue", "distance": "half a mile"},
            "then": "Turn left onto Fremont Boulevard", "remaining_distance": "three miles", "remaining_time": "9 min", "arrival_time": "4:12 PM"});
        assert_eq!(route_answer(RouteQuestion::NextTurn, &status), "Turn right onto Mowry Avenue, in half a mile. Then turn left onto Fremont Boulevard.");
        assert_eq!(route_answer(RouteQuestion::Arrival, &status), "9 min to go, three miles. You'll arrive around 4:12 PM.");
        // No turn left, no "then", a road number kept as written.
        let last = serde_json::json!({"status": "navigating", "next": null, "then": "", "remaining_distance": "400 feet", "remaining_time": "1 min", "arrival_time": ""});
        assert_eq!(route_answer(RouteQuestion::NextTurn, &last), "No more turns. 1 min to go, 400 feet.");
        let numbered = serde_json::json!({"status": "navigating", "next": {"instruction": "Keep left", "distance": ""}, "then": "I-880 South continues for 4 miles."});
        assert_eq!(route_answer(RouteQuestion::NextTurn, &numbered), "Keep left. Then I-880 South continues for 4 miles.");
        let off = serde_json::json!({"status": "off_route", "next": {"instruction": "Turn left onto Main Street", "distance": "200 feet"}});
        assert_eq!(route_answer(RouteQuestion::NextTurn, &off), "You're off the route. Once you're back on it: turn left onto Main Street, in 200 feet.");
        assert_eq!(route_answer(RouteQuestion::NextTurn, &serde_json::json!({"status": "arrived"})), "You've arrived.");
        assert!(route_answer(RouteQuestion::Arrival, &serde_json::json!({"status": "no_route"})).contains("not navigating"));
        assert!(route_answer(RouteQuestion::NextTurn, &serde_json::json!({"status": "unavailable", "message": "It works in the Surface app for Android."})).contains("Android"));
    }
}
