use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SurfaceMaterial {
    Oil,
    Water,
    Mud,
    UnknownLiquid,
    Gravel,
    Debris,
    Pothole,
    Ice,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct SurfaceHazardObservation {
    pub material: SurfaceMaterial,
    pub confidence: f32,
    pub distance_m: f32,
    pub sensor_id: String,
    pub timestamp_unix: i64,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct SurfaceHazardAlert {
    pub material: SurfaceMaterial,
    pub confidence: f32,
    pub distance_m: f32,
    pub message: String,
}

/// Converts future camera or optical-sensor observations into a HUD-safe alert.
/// It deliberately does not infer hazards without a sensor observation.
pub fn validate(observation: SurfaceHazardObservation) -> Option<SurfaceHazardAlert> {
    if observation.sensor_id.trim().is_empty()
        || !observation.confidence.is_finite()
        || !(0.0..=1.0).contains(&observation.confidence)
        || !observation.distance_m.is_finite()
        || observation.distance_m < 0.0
    {
        return None;
    }
    if observation.confidence < 0.6 {
        return None;
    }
    let material = match observation.material {
        SurfaceMaterial::Oil => "oil",
        SurfaceMaterial::Water => "water",
        SurfaceMaterial::Mud => "mud",
        SurfaceMaterial::UnknownLiquid => "unknown liquid",
        SurfaceMaterial::Gravel => "gravel",
        SurfaceMaterial::Debris => "debris",
        SurfaceMaterial::Pothole => "pothole",
        SurfaceMaterial::Ice => "ice",
    };
    Some(SurfaceHazardAlert {
        material: observation.material,
        confidence: observation.confidence,
        distance_m: observation.distance_m,
        message: format!(
            "Caution: {material} on road in {:.0} meters",
            observation.distance_m
        ),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_confident_sensor_observation() {
        let alert = validate(SurfaceHazardObservation {
            material: SurfaceMaterial::Water,
            confidence: 0.9,
            distance_m: 40.0,
            sensor_id: "front-camera-1".into(),
            timestamp_unix: 1,
        });
        assert_eq!(alert.unwrap().material, SurfaceMaterial::Water);
    }

    #[test]
    fn rejects_low_confidence_observation() {
        assert!(validate(SurfaceHazardObservation {
            material: SurfaceMaterial::Oil,
            confidence: 0.4,
            distance_m: 20.0,
            sensor_id: "camera".into(),
            timestamp_unix: 1,
        })
        .is_none());
    }
}
