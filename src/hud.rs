use crate::proximity;
use crate::route_safety::RouteHazardAlert;
use crate::surface;
use serde::{Deserialize, Serialize};

const GPS_STALE_AFTER_SECONDS: f64 = 3.0;

#[derive(Debug, Clone, Deserialize)]
pub struct HudInput {
    pub timestamp_unix: i64,
    pub gps: GpsFix,
    pub road: RoadContext,
    #[serde(default)]
    pub navigation_provider: Option<String>,
    #[serde(default)]
    pub surface_observation: Option<surface::SurfaceHazardObservation>,
    #[serde(default)]
    pub proximity_observation: Option<proximity::ProximityThreatObservation>,
    #[serde(default)]
    pub coyote: Option<CoyoteAlert>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct GpsFix {
    pub latitude: f64,
    pub longitude: f64,
    pub speed_kmh: f64,
    pub accuracy_m: f64,
    pub age_seconds: f64,
    /// Direction of travel in compass degrees (0 = north, 90 = east), when
    /// the device can report it. Used to decide whether a hazard is ahead
    /// of the rider rather than behind or off to the side.
    #[serde(default)]
    pub heading_deg: Option<f64>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct RoadContext {
    pub speed_limit_kmh: Option<f64>,
    pub jurisdiction: String,
    pub source: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct CoyoteAlert {
    pub kind: CoyoteAlertKind,
    pub distance_m: f64,
    pub speed_limit_kmh: Option<f64>,
    pub confidence: f64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CoyoteAlertKind {
    FixedCamera,
    MobileCamera,
    RedLightCamera,
    Hazard,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct HudFrame {
    pub timestamp_unix: i64,
    pub speed_kmh: Option<f64>,
    pub speed_limit_kmh: Option<f64>,
    pub speed_limit_source: Option<String>,
    pub jurisdiction: Option<String>,
    pub navigation_provider: Option<String>,
    pub surface_hazard: Option<surface::SurfaceHazardAlert>,
    /// Route-relevant hazards (oil, water, mud, or other slick conditions)
    /// gathered from this rider's own sensors and other riders' reports,
    /// filtered to what is ahead of and close to this rider right now.
    pub nearby_hazards: Vec<RouteHazardAlert>,
    pub safety_rating: Option<u8>,
    pub speed_warning: Option<SpeedWarning>,
    pub coyote_alert: Option<HudAlert>,
    /// A vehicle closing in dangerously fast from behind, left, or right.
    pub proximity_alert: Option<proximity::ProximityAlert>,
    pub location: Option<Location>,
}

impl HudFrame {
    pub fn with_nearby_hazards(mut self, hazards: Vec<RouteHazardAlert>) -> Self {
        self.nearby_hazards = hazards;
        self
    }
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct SpeedWarning {
    pub over_by_kmh: f64,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct HudAlert {
    pub kind: String,
    pub distance_m: f64,
    pub speed_limit_kmh: Option<f64>,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Location {
    pub latitude: f64,
    pub longitude: f64,
}

pub fn render(input: HudInput) -> HudFrame {
    let valid_gps = input.gps.age_seconds <= GPS_STALE_AFTER_SECONDS
        && input.gps.accuracy_m.is_finite()
        && input.gps.speed_kmh.is_finite()
        && input.gps.speed_kmh >= 0.0;

    let speed_kmh = valid_gps.then_some(input.gps.speed_kmh);
    let speed_limit_kmh = input.road.speed_limit_kmh.filter(|value| *value > 0.0);
    let speed_warning = match (speed_kmh, speed_limit_kmh) {
        (Some(speed), Some(limit)) if speed > limit + 1.0 => Some(SpeedWarning {
            over_by_kmh: round(speed - limit),
            message: format!("Reduce speed: {} km/h over limit", round(speed - limit)),
        }),
        _ => None,
    };

    let coyote_alert = input.coyote.and_then(|alert| {
        if alert.confidence < 0.5 || alert.distance_m < 0.0 {
            return None;
        }
        let kind = match alert.kind {
            CoyoteAlertKind::FixedCamera => "fixed speed camera",
            CoyoteAlertKind::MobileCamera => "mobile speed camera",
            CoyoteAlertKind::RedLightCamera => "red-light camera",
            CoyoteAlertKind::Hazard => "road hazard",
        };
        Some(HudAlert {
            kind: kind.to_owned(),
            distance_m: round(alert.distance_m),
            speed_limit_kmh: alert.speed_limit_kmh,
            message: format!("{kind} in {} m", round(alert.distance_m)),
        })
    });

    let surface_hazard = input.surface_observation.and_then(surface::validate);
    let proximity_alert = input.proximity_observation.and_then(proximity::evaluate);

    HudFrame {
        timestamp_unix: input.timestamp_unix,
        speed_kmh,
        speed_limit_kmh,
        speed_limit_source: speed_limit_kmh.map(|_| input.road.source),
        jurisdiction: speed_limit_kmh.map(|_| input.road.jurisdiction),
        navigation_provider: input
            .navigation_provider
            .or_else(|| Some("unknown".to_owned())),
        surface_hazard,
        nearby_hazards: Vec::new(),
        safety_rating: None,
        speed_warning,
        coyote_alert,
        proximity_alert,
        location: valid_gps.then_some(Location {
            latitude: input.gps.latitude,
            longitude: input.gps.longitude,
        }),
    }
}

fn round(value: f64) -> f64 {
    (value * 10.0).round() / 10.0
}

#[cfg(test)]
mod tests {
    use super::*;

    fn input(speed_kmh: f64, age_seconds: f64) -> HudInput {
        HudInput {
            timestamp_unix: 1,
            gps: GpsFix {
                latitude: 48.85,
                longitude: 2.35,
                speed_kmh,
                accuracy_m: 4.0,
                age_seconds,
                heading_deg: None,
            },
            road: RoadContext {
                speed_limit_kmh: Some(50.0),
                jurisdiction: "FR".to_owned(),
                source: "road-law-service".to_owned(),
            },
            navigation_provider: Some("apple_maps".to_owned()),
            surface_observation: None,
            proximity_observation: None,
            coyote: None,
        }
    }

    #[test]
    fn warns_when_speed_exceeds_limit() {
        let frame = render(input(62.0, 0.5));
        assert_eq!(frame.speed_warning.unwrap().over_by_kmh, 12.0);
    }

    #[test]
    fn suppresses_stale_gps() {
        let frame = render(input(62.0, 4.0));
        assert_eq!(frame.speed_kmh, None);
        assert_eq!(frame.speed_warning, None);
        assert_eq!(frame.location, None);
    }

    #[test]
    fn surfaces_proximity_alert_for_fast_closing_vehicle() {
        let mut frame_input = input(40.0, 0.2);
        frame_input.proximity_observation = Some(proximity::ProximityThreatObservation {
            direction: proximity::ApproachDirection::Rear,
            distance_m: 10.0,
            closing_speed_kmh: 30.0,
            confidence: 0.9,
            sensor_id: "rear-radar-1".to_owned(),
            timestamp_unix: 1,
        });
        let frame = render(frame_input);
        assert_eq!(
            frame.proximity_alert.unwrap().severity,
            proximity::ProximitySeverity::Critical
        );
    }

    #[test]
    fn ignores_weak_proximity_observation() {
        let mut frame_input = input(40.0, 0.2);
        frame_input.proximity_observation = Some(proximity::ProximityThreatObservation {
            direction: proximity::ApproachDirection::Left,
            distance_m: 200.0,
            closing_speed_kmh: 2.0,
            confidence: 0.9,
            sensor_id: "left-radar-1".to_owned(),
            timestamp_unix: 1,
        });
        let frame = render(frame_input);
        assert_eq!(frame.proximity_alert, None);
    }
}
