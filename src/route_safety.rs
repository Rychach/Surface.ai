#![allow(dead_code)]

use crate::surface::SurfaceMaterial;
use serde::Serialize;

const EARTH_RADIUS_M: f64 = 6_371_000.0;
/// Reports of the same material within this radius are treated as one hazard.
const MERGE_RADIUS_M: f64 = 25.0;
/// Hazards farther than this from the rider are not worth surfacing yet.
const ALERT_RADIUS_M: f64 = 400.0;
/// Half-width of the forward cone used to decide whether a hazard is ahead
/// of the rider's current direction of travel.
const FORWARD_CONE_DEG: f64 = 70.0;
/// Hazard reports older than this are treated as stale (for example, a wet
/// patch that has likely dried) and excluded from alerts.
const MAX_AGE_SECONDS: i64 = 1_800;
/// Cap the number of hazards surfaced at once so the rider sees the most
/// relevant ones instead of everything nearby.
const MAX_RELEVANT_ALERTS: usize = 3;
/// The most hazards kept at once; the oldest are dropped beyond this.
const MAX_REPORTS: usize = 1_000;

/// A single hazard sighting, either from this rider's own sensors or
/// crowd-sourced from another rider or manual report.
#[derive(Debug, Clone)]
pub struct HazardReport {
    pub material: SurfaceMaterial,
    pub latitude: f64,
    pub longitude: f64,
    pub confidence: f32,
    pub reported_at_unix: i64,
    pub source: String,
}

/// A hazard that is relevant to a rider's current position and heading,
/// ready to display or speak to the rider.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct RouteHazardAlert {
    pub material: SurfaceMaterial,
    pub distance_m: f64,
    pub bearing_deg: f64,
    pub confidence: f32,
    pub message: String,
}

/// Keeps a rolling set of road-surface hazards (oil, water, mud, or other
/// slick conditions) and decides which of them matter for a given rider's
/// route right now.
#[derive(Debug, Default)]
pub struct HazardMap {
    reports: Vec<HazardReport>,
}

impl HazardMap {
    pub fn new() -> Self {
        Self { reports: Vec::new() }
    }

    /// Record a hazard sighting. Reports of the same material close to an
    /// existing entry strengthen that entry instead of creating duplicates,
    /// so one slick patch reported by several riders stays as one hazard.
    pub fn report(&mut self, report: HazardReport) {
        for existing in self.reports.iter_mut() {
            if existing.material == report.material
                && distance_m(
                    existing.latitude,
                    existing.longitude,
                    report.latitude,
                    report.longitude,
                ) <= MERGE_RADIUS_M
            {
                existing.confidence = existing.confidence.max(report.confidence);
                existing.reported_at_unix = report.reported_at_unix;
                existing.latitude = report.latitude;
                existing.longitude = report.longitude;
                existing.source = report.source;
                return;
            }
        }
        // Old reports go first, and the list has a ceiling, so reports can't
        // grow the server's memory without limit.
        self.prune(report.reported_at_unix);
        self.reports.push(report);
        // The new report competes with the rest: if it is the oldest (a late
        // delivery), it is the one dropped, not a newer warning.
        if self.reports.len() > MAX_REPORTS {
            let extra = self.reports.len() - MAX_REPORTS;
            self.reports.sort_by_key(|existing| existing.reported_at_unix);
            self.reports.drain(..extra);
        }
    }

    /// Drop hazards older than the retention window.
    pub fn prune(&mut self, now_unix: i64) {
        self.reports
            .retain(|report| now_unix - report.reported_at_unix <= MAX_AGE_SECONDS);
    }

    /// Every fresh hazard within `radius_km`, nearest first, in the same
    /// shape as official road conditions so the Ride page shows one list.
    pub fn nearby_conditions(&self, latitude: f64, longitude: f64, radius_km: f64, now_unix: i64) -> Vec<crate::road_conditions::Condition> {
        let mut found: Vec<crate::road_conditions::Condition> = self
            .reports
            .iter()
            .filter(|report| now_unix - report.reported_at_unix <= MAX_AGE_SECONDS)
            .filter_map(|report| {
                let distance = distance_m(latitude, longitude, report.latitude, report.longitude) / 1_000.0;
                if distance > radius_km {
                    return None;
                }
                let minutes = ((now_unix - report.reported_at_unix).max(0) + 30) / 60;
                let label = material_label(report.material);
                Some(crate::road_conditions::Condition {
                    id: format!("rider-{:.5}-{:.5}-{label}", report.latitude, report.longitude),
                    source: "riders",
                    kind: "hazard",
                    severity: 2,
                    title: format!("Rider report: {}", label.trim_start_matches("an ").trim_start_matches("a ")),
                    detail: if minutes <= 1 { "Reported just now".to_owned() } else { format!("Reported {minutes} min ago") },
                    road: String::new(),
                    place: String::new(),
                    latitude: Some(report.latitude),
                    longitude: Some(report.longitude),
                    starts_unix: Some(report.reported_at_unix),
                    ends_unix: Some(report.reported_at_unix + MAX_AGE_SECONDS),
                    distance_km: Some((distance * 10.0).round() / 10.0),
                    bearing_deg: Some(bearing_deg(latitude, longitude, report.latitude, report.longitude).round()),
                })
            })
            .collect();
        found.sort_by(|a, b| a.distance_km.unwrap_or(0.0).total_cmp(&b.distance_km.unwrap_or(0.0)));
        found
    }

    pub fn len(&self) -> usize {
        self.reports.len()
    }

    /// Return hazards relevant to a rider's route: fresh, within the alert
    /// radius, and ahead of their direction of travel when heading is known.
    /// Closest hazards are returned first, capped to a small usable set.
    pub fn relevant_alerts(
        &self,
        latitude: f64,
        longitude: f64,
        heading_deg: Option<f64>,
        now_unix: i64,
    ) -> Vec<RouteHazardAlert> {
        let mut alerts: Vec<RouteHazardAlert> = self
            .reports
            .iter()
            .filter(|report| now_unix - report.reported_at_unix <= MAX_AGE_SECONDS)
            .filter_map(|report| {
                let distance = distance_m(latitude, longitude, report.latitude, report.longitude);
                if distance > ALERT_RADIUS_M {
                    return None;
                }
                let bearing = bearing_deg(latitude, longitude, report.latitude, report.longitude);
                if let Some(heading) = heading_deg {
                    if angle_diff(heading, bearing) > FORWARD_CONE_DEG {
                        return None;
                    }
                }
                let material = material_label(report.material);
                Some(RouteHazardAlert {
                    material: report.material,
                    distance_m: round1(distance),
                    bearing_deg: round1(bearing),
                    confidence: report.confidence,
                    message: format!("Caution: {material} on the road in {:.0} m", distance),
                })
            })
            .collect();

        alerts.sort_by(|a, b| {
            a.distance_m
                .partial_cmp(&b.distance_m)
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        alerts.truncate(MAX_RELEVANT_ALERTS);
        alerts
    }
}

fn material_label(material: SurfaceMaterial) -> &'static str {
    match material {
        SurfaceMaterial::Oil => "oil",
        SurfaceMaterial::Water => "water",
        SurfaceMaterial::Mud => "mud",
        SurfaceMaterial::UnknownLiquid => "an unknown liquid",
        SurfaceMaterial::Gravel => "gravel",
        SurfaceMaterial::Debris => "debris",
        SurfaceMaterial::Pothole => "a pothole",
        SurfaceMaterial::Ice => "ice",
    }
}

fn distance_m(lat1: f64, lon1: f64, lat2: f64, lon2: f64) -> f64 {
    let phi1 = lat1.to_radians();
    let phi2 = lat2.to_radians();
    let dphi = (lat2 - lat1).to_radians();
    let dlambda = (lon2 - lon1).to_radians();
    let a = (dphi / 2.0).sin().powi(2) + phi1.cos() * phi2.cos() * (dlambda / 2.0).sin().powi(2);
    let c = 2.0 * a.sqrt().atan2((1.0 - a).sqrt());
    EARTH_RADIUS_M * c
}

fn bearing_deg(lat1: f64, lon1: f64, lat2: f64, lon2: f64) -> f64 {
    let phi1 = lat1.to_radians();
    let phi2 = lat2.to_radians();
    let dlambda = (lon2 - lon1).to_radians();
    let y = dlambda.sin() * phi2.cos();
    let x = phi1.cos() * phi2.sin() - phi1.sin() * phi2.cos() * dlambda.cos();
    (y.atan2(x).to_degrees() + 360.0) % 360.0
}

fn angle_diff(a: f64, b: f64) -> f64 {
    let d = (a - b).abs() % 360.0;
    if d > 180.0 {
        360.0 - d
    } else {
        d
    }
}

fn round1(value: f64) -> f64 {
    (value * 10.0).round() / 10.0
}

/// Project a destination point `distance_m` along `bearing_deg` from a
/// starting coordinate. Used to place a sensor-reported hazard at its real
/// location ahead of the rider rather than at the rider's own GPS fix.
pub fn project(latitude: f64, longitude: f64, bearing_deg: f64, distance_m: f64) -> (f64, f64) {
    if !distance_m.is_finite() || distance_m <= 0.0 {
        return (latitude, longitude);
    }
    let delta = distance_m / EARTH_RADIUS_M;
    let theta = bearing_deg.to_radians();
    let phi1 = latitude.to_radians();
    let lambda1 = longitude.to_radians();

    let phi2 = (phi1.sin() * delta.cos() + phi1.cos() * delta.sin() * theta.cos()).asin();
    let lambda2 = lambda1
        + (theta.sin() * delta.sin() * phi1.cos()).atan2(delta.cos() - phi1.sin() * phi2.sin());

    (phi2.to_degrees(), lambda2.to_degrees())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn report(lat: f64, lon: f64, material: SurfaceMaterial, confidence: f32, at: i64) -> HazardReport {
        HazardReport {
            material,
            latitude: lat,
            longitude: lon,
            confidence,
            reported_at_unix: at,
            source: "test".into(),
        }
    }

    #[test]
    fn the_report_list_has_a_ceiling_and_drops_the_oldest_even_when_it_arrives_last() {
        let mut map = HazardMap::new();
        // Fill to the ceiling with distinct places, all at time 1,000.
        for n in 0..MAX_REPORTS {
            map.report(report(10.0 + n as f64 * 0.01, 20.0, SurfaceMaterial::Oil, 0.9, 1_000));
        }
        assert_eq!(map.len(), MAX_REPORTS);
        // A late delivery of an older report must not push out a newer one.
        map.report(report(-40.0, 20.0, SurfaceMaterial::Mud, 0.9, 900));
        assert_eq!(map.len(), MAX_REPORTS);
        assert!(map.nearby_conditions(-40.0, 20.0, 1.0, 1_000).is_empty(), "the older report was the one dropped");
        // A newer report does take a place.
        map.report(report(-41.0, 20.0, SurfaceMaterial::Mud, 0.9, 1_001));
        assert_eq!(map.len(), MAX_REPORTS);
        assert_eq!(map.nearby_conditions(-41.0, 20.0, 1.0, 1_001).len(), 1);
    }

    #[test]
    fn distance_between_close_points_is_small() {
        let d = distance_m(37.7749, -122.4194, 37.7750, -122.4194);
        assert!(d > 0.0 && d < 15.0);
    }

    #[test]
    fn merges_nearby_same_material_reports() {
        let mut map = HazardMap::new();
        map.report(report(37.7749, -122.4194, SurfaceMaterial::Oil, 0.6, 1));
        map.report(report(37.77491, -122.41941, SurfaceMaterial::Oil, 0.95, 2));
        assert_eq!(map.len(), 1);
    }

    #[test]
    fn keeps_distinct_materials_separate() {
        let mut map = HazardMap::new();
        map.report(report(37.7749, -122.4194, SurfaceMaterial::Oil, 0.8, 1));
        map.report(report(37.7749, -122.4194, SurfaceMaterial::Water, 0.8, 1));
        assert_eq!(map.len(), 2);
    }

    #[test]
    fn alert_excluded_when_hazard_is_behind_rider() {
        let mut map = HazardMap::new();
        map.report(report(37.7760, -122.4194, SurfaceMaterial::Water, 0.9, 100));
        let alerts = map.relevant_alerts(37.7749, -122.4194, Some(180.0), 100);
        assert!(alerts.is_empty());
    }

    #[test]
    fn alert_included_when_hazard_is_ahead_of_rider() {
        let mut map = HazardMap::new();
        map.report(report(37.7760, -122.4194, SurfaceMaterial::Water, 0.9, 100));
        let alerts = map.relevant_alerts(37.7749, -122.4194, Some(0.0), 100);
        assert_eq!(alerts.len(), 1);
        assert_eq!(alerts[0].material, SurfaceMaterial::Water);
    }

    #[test]
    fn omnidirectional_fallback_includes_hazard_without_heading() {
        let mut map = HazardMap::new();
        map.report(report(37.7760, -122.4194, SurfaceMaterial::Mud, 0.9, 100));
        let alerts = map.relevant_alerts(37.7749, -122.4194, None, 100);
        assert_eq!(alerts.len(), 1);
    }

    #[test]
    fn excludes_hazard_beyond_alert_radius() {
        let mut map = HazardMap::new();
        map.report(report(38.5, -122.4194, SurfaceMaterial::Oil, 0.9, 100));
        let alerts = map.relevant_alerts(37.7749, -122.4194, None, 100);
        assert!(alerts.is_empty());
    }

    #[test]
    fn excludes_stale_hazard_reports() {
        let mut map = HazardMap::new();
        map.report(report(37.7760, -122.4194, SurfaceMaterial::Oil, 0.9, 0));
        let alerts = map.relevant_alerts(37.7749, -122.4194, None, MAX_AGE_SECONDS + 10);
        assert!(alerts.is_empty());
    }

    #[test]
    fn prune_removes_old_reports() {
        let mut map = HazardMap::new();
        map.report(report(37.7760, -122.4194, SurfaceMaterial::Oil, 0.9, 0));
        map.prune(MAX_AGE_SECONDS + 10);
        assert_eq!(map.len(), 0);
    }

    #[test]
    fn caps_relevant_alerts_and_sorts_by_distance() {
        let mut map = HazardMap::new();
        map.report(report(37.7752, -122.4194, SurfaceMaterial::Oil, 0.9, 100));
        map.report(report(37.7751, -122.4194, SurfaceMaterial::Water, 0.9, 100));
        map.report(report(37.7755, -122.4194, SurfaceMaterial::Mud, 0.9, 100));
        map.report(report(37.7758, -122.4194, SurfaceMaterial::UnknownLiquid, 0.9, 100));
        let alerts = map.relevant_alerts(37.7749, -122.4194, None, 100);
        assert_eq!(alerts.len(), 3);
        assert!(alerts[0].distance_m <= alerts[1].distance_m);
        assert!(alerts[1].distance_m <= alerts[2].distance_m);
    }

    #[test]
    fn projecting_due_north_increases_latitude_by_expected_amount() {
        let (lat, lon) = project(37.7749, -122.4194, 0.0, 111.32);
        assert!((lat - 37.77590).abs() < 0.0005);
        assert!((lon - (-122.4194)).abs() < 0.0005);
    }

    #[test]
    fn projecting_zero_distance_returns_original_point() {
        let (lat, lon) = project(37.7749, -122.4194, 45.0, 0.0);
        assert_eq!(lat, 37.7749);
        assert_eq!(lon, -122.4194);
    }

    #[test]
    fn projected_hazard_is_found_ahead_of_rider() {
        let (lat, lon) = project(37.7749, -122.4194, 0.0, 50.0);
        let mut map = HazardMap::new();
        map.report(report(lat, lon, SurfaceMaterial::Oil, 0.9, 100));
        let alerts = map.relevant_alerts(37.7749, -122.4194, Some(0.0), 100);
        assert_eq!(alerts.len(), 1);
        assert!((alerts[0].distance_m - 50.0).abs() < 1.0);
    }
}
