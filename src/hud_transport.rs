#![allow(dead_code)]

use crate::hud::HudFrame;
use crate::proximity::ProximitySeverity;
use serde_json::json;

const FLAG_SPEED_WARNING: u8 = 1;
const FLAG_COYOTE_ALERT: u8 = 2;
const FLAG_LOCATION: u8 = 4;
const FLAG_PROXIMITY_ALERT: u8 = 8;

/// Encode the stable HUD frame into a small binary packet for BLE firmware.
/// Packet layout: version, flags, speed deci-km/h, limit deci-km/h,
/// coyote alert distance metres, proximity alert distance metres,
/// latitude/longitude in 1e-5 degrees.
pub fn encode_ble(frame: &HudFrame) -> Vec<u8> {
    let mut packet = Vec::with_capacity(26);
    let mut flags = 0;
    if frame.speed_warning.is_some() {
        flags |= FLAG_SPEED_WARNING;
    }
    if frame.coyote_alert.is_some() {
        flags |= FLAG_COYOTE_ALERT;
    }
    if frame.location.is_some() {
        flags |= FLAG_LOCATION;
    }
    if frame.proximity_alert.is_some() {
        flags |= FLAG_PROXIMITY_ALERT;
    }
    packet.extend([1, flags]);
    packet.extend((scaled_u16(frame.speed_kmh)).to_le_bytes());
    packet.extend((scaled_u16(frame.speed_limit_kmh)).to_le_bytes());
    packet.extend(
        (frame
            .coyote_alert
            .as_ref()
            .map(|a| a.distance_m as u16)
            .unwrap_or(0))
        .to_le_bytes(),
    );
    packet.extend(
        (frame
            .proximity_alert
            .as_ref()
            .map(|a| a.distance_m as u16)
            .unwrap_or(0))
        .to_le_bytes(),
    );
    if let Some(location) = &frame.location {
        packet.extend(((location.latitude * 100_000.0).round() as i32).to_le_bytes());
        packet.extend(((location.longitude * 100_000.0).round() as i32).to_le_bytes());
    } else {
        packet.extend([0; 8]);
    }
    packet
}

fn scaled_u16(value: Option<f64>) -> u16 {
    value
        .filter(|value| value.is_finite() && *value >= 0.0)
        .map(|value| (value * 10.0).round().min(u16::MAX as f64) as u16)
        .unwrap_or(0)
}

pub fn encode_json(frame: &HudFrame) -> Result<String, serde_json::Error> {
    serde_json::to_string(frame)
}

/// Return a compact phone-friendly view with a display priority. A vehicle
/// closing in fast on the rider outranks everything else, followed by
/// camera alerts, a slower-closing vehicle, speed warnings, and finally any
/// slick road-surface hazard along the route.
pub fn encode_phone(frame: &HudFrame) -> serde_json::Value {
    let proximity_severity = frame.proximity_alert.as_ref().map(|alert| alert.severity);
    let priority = if proximity_severity == Some(ProximitySeverity::Critical) {
        "vehicle_threat_critical"
    } else if frame.coyote_alert.is_some() {
        "camera_alert"
    } else if proximity_severity == Some(ProximitySeverity::Warning) {
        "vehicle_threat_warning"
    } else if frame.speed_warning.is_some() {
        "speed_warning"
    } else if !frame.nearby_hazards.is_empty() {
        "surface_hazard"
    } else {
        "normal"
    };
    json!({
        "type": "hud_frame",
        "priority": priority,
        "frame": frame,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hud::{HudAlert, Location, SpeedWarning};
    use crate::proximity::{ApproachDirection, ProximityAlert};

    fn frame() -> HudFrame {
        HudFrame {
            timestamp_unix: 1,
            speed_kmh: Some(61.2),
            speed_limit_kmh: Some(50.0),
            speed_limit_source: Some("road-law-service".to_owned()),
            jurisdiction: Some("FR".to_owned()),
            navigation_provider: Some("apple_maps".to_owned()),
            surface_hazard: None,
            nearby_hazards: Vec::new(),
            safety_rating: None,
            speed_warning: Some(SpeedWarning {
                over_by_kmh: 11.2,
                message: "Reduce speed".to_owned(),
            }),
            coyote_alert: Some(HudAlert {
                kind: "fixed speed camera".to_owned(),
                distance_m: 250.0,
                speed_limit_kmh: Some(50.0),
                message: "fixed speed camera in 250 m".to_owned(),
            }),
            proximity_alert: None,
            location: Some(Location {
                latitude: 48.85,
                longitude: 2.35,
            }),
        }
    }

    #[test]
    fn ble_packet_has_expected_header_and_flags() {
        let packet = encode_ble(&frame());
        assert_eq!(&packet[..2], &[1, 7]);
        assert_eq!(packet.len(), 18);
    }

    #[test]
    fn phone_alert_has_highest_priority() {
        assert_eq!(encode_phone(&frame())["priority"], "camera_alert");
    }

    #[test]
    fn critical_vehicle_threat_outranks_camera_alert() {
        let mut f = frame();
        f.proximity_alert = Some(ProximityAlert {
            direction: ApproachDirection::Rear,
            distance_m: 8.0,
            closing_speed_kmh: 25.0,
            severity: ProximitySeverity::Critical,
            message: "Vehicle closing fast behind you".to_owned(),
        });
        assert_eq!(encode_phone(&f)["priority"], "vehicle_threat_critical");
    }

    #[test]
    fn warning_vehicle_threat_ranks_below_camera_alert() {
        let mut f = frame();
        f.proximity_alert = Some(ProximityAlert {
            direction: ApproachDirection::Left,
            distance_m: 25.0,
            closing_speed_kmh: 14.0,
            severity: ProximitySeverity::Warning,
            message: "Vehicle approaching on your left: 25 m away".to_owned(),
        });
        assert_eq!(encode_phone(&f)["priority"], "camera_alert");
    }
}
