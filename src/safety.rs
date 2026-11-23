#![allow(dead_code)]

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SafetyEventKind {
    Overspeed,
    HarshBraking,
    HardAcceleration,
    SurfaceHazard,
    Distraction,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct SafetyEvent {
    pub kind: SafetyEventKind,
    pub severity: f32,
    pub timestamp_unix: i64,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct SafetySummary {
    pub rating: u8,
    pub rides: u32,
    pub events: u32,
    pub focus: bool,
    pub explanation: String,
}

pub fn summarize(events: &[SafetyEvent], rides: u32, focus: bool) -> SafetySummary {
    let penalty: f32 = events
        .iter()
        .map(|event| event.severity.clamp(0.0, 1.0))
        .sum();
    let rating = (10.0 - penalty * 1.5).round().clamp(1.0, 10.0) as u8;
    let explanation = if rating >= 9 {
        "Strong ride discipline".to_owned()
    } else if rating >= 7 {
        "Solid habits with room to improve".to_owned()
    } else if rating >= 4 {
        "Review recent alerts before your next ride".to_owned()
    } else {
        "High-risk pattern detected; take a break and review".to_owned()
    };
    SafetySummary {
        rating,
        rides,
        events: events.len() as u32,
        focus,
        explanation,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn score_stays_between_one_and_ten() {
        let events = vec![
            SafetyEvent {
                kind: SafetyEventKind::Overspeed,
                severity: 1.0,
                timestamp_unix: 1
            };
            20
        ];
        let summary = summarize(&events, 1, true);
        assert!((1..=10).contains(&summary.rating));
    }
}
