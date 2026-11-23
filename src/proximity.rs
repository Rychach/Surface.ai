#![allow(dead_code)]

use serde::{Deserialize, Serialize};

/// Where another vehicle is approaching from, relative to the rider.
#[derive(Debug, Clone, Copy, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ApproachDirection {
    Rear,
    Left,
    Right,
}

/// A raw reading from a rear or blind-spot proximity sensor (for example, a
/// motorcycle-mounted radar unit). This is distinct from the Coyote camera
/// feed: it reports another vehicle closing in on the rider, not a fixed
/// hazard on the map.
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct ProximityThreatObservation {
    pub direction: ApproachDirection,
    pub distance_m: f32,
    pub closing_speed_kmh: f32,
    pub confidence: f32,
    pub sensor_id: String,
    pub timestamp_unix: i64,
}

#[derive(Debug, Clone, Copy, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ProximitySeverity {
    Warning,
    Critical,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct ProximityAlert {
    pub direction: ApproachDirection,
    pub distance_m: f32,
    pub closing_speed_kmh: f32,
    pub severity: ProximitySeverity,
    pub message: String,
}

const WARNING_DISTANCE_M: f32 = 40.0;
const WARNING_CLOSING_SPEED_KMH: f32 = 10.0;
const CRITICAL_DISTANCE_M: f32 = 15.0;
const CRITICAL_CLOSING_SPEED_KMH: f32 = 20.0;
const MIN_CONFIDENCE: f32 = 0.6;

/// Turn a raw proximity-sensor reading into a HUD-safe alert. Only reacts to
/// a vehicle that is both close enough and closing fast enough to matter;
/// slow or distant traffic, or a vehicle pulling away, is left alone.
pub fn evaluate(observation: ProximityThreatObservation) -> Option<ProximityAlert> {
    if observation.sensor_id.trim().is_empty()
        || !observation.confidence.is_finite()
        || !(0.0..=1.0).contains(&observation.confidence)
        || observation.confidence < MIN_CONFIDENCE
        || !observation.distance_m.is_finite()
        || observation.distance_m < 0.0
        || !observation.closing_speed_kmh.is_finite()
        || observation.closing_speed_kmh <= 0.0
    {
        return None;
    }

    let severity = if observation.distance_m <= CRITICAL_DISTANCE_M
        && observation.closing_speed_kmh >= CRITICAL_CLOSING_SPEED_KMH
    {
        ProximitySeverity::Critical
    } else if observation.distance_m <= WARNING_DISTANCE_M
        && observation.closing_speed_kmh >= WARNING_CLOSING_SPEED_KMH
    {
        ProximitySeverity::Warning
    } else {
        return None;
    };

    let side = match observation.direction {
        ApproachDirection::Rear => "behind you",
        ApproachDirection::Left => "on your left",
        ApproachDirection::Right => "on your right",
    };

    let message = match severity {
        ProximitySeverity::Critical => format!(
            "Vehicle closing fast {side}: {:.0} m, {:.0} km/h faster than you",
            observation.distance_m, observation.closing_speed_kmh
        ),
        ProximitySeverity::Warning => {
            format!("Vehicle approaching {side}: {:.0} m away", observation.distance_m)
        }
    };

    Some(ProximityAlert {
        direction: observation.direction,
        distance_m: observation.distance_m,
        closing_speed_kmh: observation.closing_speed_kmh,
        severity,
        message,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn observation(
        direction: ApproachDirection,
        distance_m: f32,
        closing_speed_kmh: f32,
    ) -> ProximityThreatObservation {
        ProximityThreatObservation {
            direction,
            distance_m,
            closing_speed_kmh,
            confidence: 0.9,
            sensor_id: "rear-radar-1".into(),
            timestamp_unix: 1,
        }
    }

    #[test]
    fn critical_when_close_and_fast_from_behind() {
        let alert = evaluate(observation(ApproachDirection::Rear, 10.0, 30.0)).unwrap();
        assert_eq!(alert.severity, ProximitySeverity::Critical);
    }

    #[test]
    fn warning_when_moderately_close_and_closing() {
        let alert = evaluate(observation(ApproachDirection::Left, 30.0, 15.0)).unwrap();
        assert_eq!(alert.severity, ProximitySeverity::Warning);
    }

    #[test]
    fn ignored_when_far_and_slow() {
        assert!(evaluate(observation(ApproachDirection::Right, 100.0, 5.0)).is_none());
    }

    #[test]
    fn ignored_when_vehicle_is_pulling_away() {
        assert!(evaluate(observation(ApproachDirection::Rear, 10.0, -5.0)).is_none());
    }

    #[test]
    fn ignored_for_low_confidence_reading() {
        let mut observation = observation(ApproachDirection::Rear, 10.0, 30.0);
        observation.confidence = 0.3;
        assert!(evaluate(observation).is_none());
    }

    #[test]
    fn ignored_without_sensor_id() {
        let mut observation = observation(ApproachDirection::Rear, 10.0, 30.0);
        observation.sensor_id = String::new();
        assert!(evaluate(observation).is_none());
    }

    #[test]
    fn side_alerts_mention_left_and_right() {
        let left = evaluate(observation(ApproachDirection::Left, 10.0, 30.0)).unwrap();
        let right = evaluate(observation(ApproachDirection::Right, 10.0, 30.0)).unwrap();
        assert!(left.message.contains("left"));
        assert!(right.message.contains("right"));
    }
}
