//! Riding technique coaching Marie can give, with sources: lane splitting
//! done efficiently within the evidence, machine control (rev matching, gear
//! choice, engine braking, throttle and brakes) and traffic strategy
//! (scanning, lane position, escape paths, being seen), and wheelies
//! (technique, rear-brake control, Yamaha lift control, where it's legal).
//!
//! The knowledge lives in `src/knowledge/riding_coach.json`, compiled into
//! the server. Every entry carries a short source quote and link (UC Berkeley
//! SafeTREC, CHP, DMV, the MSF Motorcycle Operator Manual, NHTSA and others).
//! Coaching stays inside the law and the evidence: it teaches assertive,
//! smooth, decisive riding, never speeding or reckless riding.

use crate::knowledge;
use serde::Deserialize;
use serde_json::{json, Value};
use std::sync::LazyLock;

const COACH_JSON: &str = include_str!("knowledge/riding_coach.json");
const MAX_RESULTS: usize = 3;
const COACH_STOP_WORDS: [&str; 7] = ["bike", "motorcycle", "motorbike", "riding", "ride", "tips", "tip"];

#[derive(Debug, Clone, Deserialize)]
pub struct CoachEntry {
    pub category: String,
    pub topic: String,
    #[serde(default)]
    pub keywords: Vec<String>,
    pub coaching: String,
    #[serde(default)]
    pub caution: String,
    #[serde(default)]
    pub quote: String,
    pub source_url: String,
    #[serde(default)]
    pub confidence: String,
    pub verified: String,
}

#[derive(Debug, Deserialize)]
struct CoachFile {
    entries: Vec<CoachEntry>,
}

static COACH: LazyLock<CoachFile> =
    LazyLock::new(|| serde_json::from_str(COACH_JSON).expect("src/knowledge/riding_coach.json must be valid"));

/// The search index, one per entry in file order, built once.
static INDEX: LazyLock<Vec<knowledge::Indexed>> = LazyLock::new(|| {
    COACH
        .entries
        .iter()
        .map(|entry| {
            let searchable =
                knowledge::Searchable { keywords: &entry.keywords, title: &entry.topic, body: &entry.coaching, exact: &[] };
            knowledge::Indexed::new(&searchable, &COACH_STOP_WORDS)
        })
        .collect()
});

/// The `riding_coach` tool.
pub fn lookup(args: &Value) -> Value {
    let question = args.get("question").and_then(Value::as_str).unwrap_or("").trim();
    if question.is_empty() {
        return json!({"error": "Say what you'd like help with, for example 'how do I rev match' or 'lane splitting tips'."});
    }
    let query = knowledge::Query::new(question, &COACH_STOP_WORDS);
    let ranked = knowledge::best(
        COACH.entries.iter().zip(INDEX.iter()).filter_map(|(entry, index)| index.score(&query).map(|points| (points, entry))),
        MAX_RESULTS,
    );
    if ranked.is_empty() {
        return json!({
            "status": "no_match",
            "message": "That isn't in my riding-technique notes. Give general, conservative advice only if you're sure, and suggest an MSF or California Motorcyclist Safety Program course for hands-on practice.",
        });
    }
    let matches: Vec<Value> = ranked
        .iter()
        .map(|entry| {
            json!({
                "topic": entry.topic,
                "category": entry.category,
                "coaching": entry.coaching,
                "caution": entry.caution,
                "source_quote": entry.quote,
                "source_url": entry.source_url,
                "confidence": entry.confidence,
                "verified": entry.verified,
            })
        })
        .collect();
    json!({
        "status": "ok",
        "matches": matches,
        "note": "Coach in one or two short spoken sentences while riding; offer more when stopped. New techniques are best practised in a car park or a course first.",
    })
}

/// Number of entries, for startup logging.
pub fn entry_count() -> usize {
    COACH.entries.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn top_topic(question: &str) -> String {
        let result = lookup(&json!({"question": question}));
        assert_eq!(result["status"], "ok", "{question:?}: {result}");
        result["matches"][0]["topic"].as_str().unwrap().to_owned()
    }

    #[test]
    fn knowledge_file_is_valid_and_sourced() {
        assert!(COACH.entries.len() >= 50);
        for entry in &COACH.entries {
            assert!(entry.source_url.starts_with("https://"), "{}", entry.topic);
            assert!(matches!(entry.category.as_str(), "lane_splitting" | "machine_control" | "traffic_strategy" | "wheelies"), "{}", entry.topic);
        }
    }

    #[test]
    fn rider_questions_find_the_right_coaching() {
        assert!(top_topic("how do I rev match on a downshift").contains("Rev matching"));
        assert!(top_topic("how fast should I split lanes").contains("15 mph"));
        assert!(top_topic("traffic is doing 55, should I keep splitting").contains("50 mph"));
        assert!(top_topic("does engine braking turn on my brake light").contains("brake light"));
        assert!(top_topic("what gear should I be in for traffic").contains("Gear choice"));
        assert!(top_topic("a car is waiting to turn left ahead").contains("left-turning"));
        assert!(top_topic("how do I ride more aggressively through traffic").contains("Assertive"));
        assert!(top_topic("how do I pop a wheelie").contains("power wheelie"));
        assert!(top_topic("what if I'm about to loop it").contains("loop"));
        assert!(top_topic("what does lift control do on my bike").contains("Lift Control"));
        assert!(top_topic("is it legal to wheelie on the street").contains("legal"));
        assert!(top_topic("how do I clutch up").contains("Clutch-up"));
        // Plurals find singular keywords ("corners" -> "corner").
        assert!(top_topic("braking in corners").to_lowercase().contains("brak"));
    }

    #[test]
    fn splitting_coaching_states_the_evidence_limits() {
        let result = lookup(&json!({"question": "lane splitting speed difference"}));
        let text = result.to_string();
        assert!(text.contains("15"), "{text}");
    }

    #[test]
    fn unrelated_questions_get_no_match() {
        assert_eq!(lookup(&json!({"question": "who won the world series"}))["status"], "no_match");
    }
}
