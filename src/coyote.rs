use hmac::{Hmac, Mac};
use serde::Deserialize;
use sha2::Sha256;
use std::env;

#[derive(Debug, Deserialize, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub struct CoyoteWebhookAlert {
    pub kind: String,
    pub distance_m: f64,
    pub speed_limit_kmh: Option<f64>,
    pub confidence: f64,
}

pub fn verify_coyote_signature(body: &[u8], signature_hex: &str, secret: &str) -> bool {
    // An empty secret would let anyone sign a request.
    if secret.is_empty() {
        return false;
    }
    let Ok(signature) = hex::decode(signature_hex.trim()) else {
        return false;
    };
    let Ok(mut mac) = Hmac::<Sha256>::new_from_slice(secret.as_bytes()) else {
        return false;
    };
    mac.update(body);
    mac.verify_slice(&signature).is_ok()
}

pub fn validate_alert(alert: CoyoteWebhookAlert) -> Result<CoyoteWebhookAlert, &'static str> {
    if alert.distance_m < 0.0 || !alert.distance_m.is_finite() {
        return Err("invalid distance");
    }
    if !(0.0..=1.0).contains(&alert.confidence) || !alert.confidence.is_finite() {
        return Err("invalid confidence");
    }
    Ok(alert)
}

pub fn webhook_secret() -> Result<String, &'static str> {
    env::var("COYOTE_WEBHOOK_SECRET").ok().filter(|secret| !secret.trim().is_empty()).ok_or("COYOTE_WEBHOOK_SECRET is not set")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_matching_hmac() {
        let body = br#"{"kind":"fixed_camera","distance_m":100,"confidence":0.9}"#;
        let mut mac = Hmac::<Sha256>::new_from_slice(b"secret").unwrap();
        mac.update(body);
        let signature = hex::encode(mac.finalize().into_bytes());
        assert!(verify_coyote_signature(body, &signature, "secret"));
    }
}
