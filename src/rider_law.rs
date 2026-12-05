//! Traffic and motorcycle law Marie can look up, with sources.
//!
//! The knowledge lives in `src/knowledge/california_rider_law.json`, compiled
//! into the server. Every entry was checked against an official source
//! (California Vehicle Code on leginfo.legislature.ca.gov, CHP, DMV, the
//! courts) and carries its citation, a short quote, the source link and the
//! date it was verified, so Marie answers from the law as written instead of
//! from memory, and can say where it comes from.
//!
//! Lookup is a small keyword ranking: entries are short and few, and a
//! rider's question ("can I split lanes?") shares words with an entry's
//! keywords. It runs locally in microseconds.

use crate::knowledge;
use serde::Deserialize;
use serde_json::{json, Value};
use std::sync::LazyLock;

const CALIFORNIA_JSON: &str = include_str!("knowledge/california_rider_law.json");
const MAX_RESULTS: usize = 3;
const DISCLAIMER: &str = "General information from official sources, not legal advice. Laws change; check the source for the current text.";

#[derive(Debug, Clone, Deserialize)]
pub struct LawEntry {
    pub topic: String,
    #[serde(default)]
    pub keywords: Vec<String>,
    pub rule: String,
    pub citation: String,
    #[serde(default)]
    pub quote: String,
    pub source_url: String,
    #[serde(default)]
    pub rider_tip: String,
    #[serde(default)]
    pub confidence: String,
    pub verified: String,
}

#[derive(Debug, Deserialize)]
struct LawFile {
    jurisdiction: String,
    entries: Vec<LawEntry>,
}

static CALIFORNIA: LazyLock<LawFile> = LazyLock::new(|| {
    serde_json::from_str(CALIFORNIA_JSON).expect("src/knowledge/california_rider_law.json must be valid")
});

/// Domain words that don't help tell one law entry from another.
const LAW_STOP_WORDS: [&str; 4] = ["law", "legal", "california", "ca"];

/// The search index, one per entry in file order, built once. A code
/// section named in the question ("27400") wins outright.
static INDEX: LazyLock<Vec<knowledge::Indexed>> = LazyLock::new(|| {
    CALIFORNIA
        .entries
        .iter()
        .map(|entry| {
            let sections = knowledge::section_numbers(&entry.citation);
            let searchable =
                knowledge::Searchable { keywords: &entry.keywords, title: &entry.topic, body: &entry.rule, exact: &sections };
            knowledge::Indexed::new(&searchable, &LAW_STOP_WORDS)
        })
        .collect()
});

/// The `lookup_traffic_law` tool.
pub fn lookup(args: &Value) -> Value {
    let question = args.get("question").and_then(Value::as_str).unwrap_or("").trim();
    if question.is_empty() {
        return json!({"error": "Say what you want to know, for example 'is lane splitting legal'."});
    }
    let state = args.get("state").and_then(Value::as_str).unwrap_or("California").trim().to_lowercase();
    if !state.is_empty() && !matches!(state.as_str(), "california" | "ca" | "calif") {
        return json!({
            "status": "not_covered",
            "message": "I only have verified law for California so far. For other states, check that state's DMV or vehicle code.",
        });
    }
    let file = &*CALIFORNIA;
    let query = knowledge::Query::new(question, &LAW_STOP_WORDS);
    let ranked = knowledge::best(
        file.entries.iter().zip(INDEX.iter()).filter_map(|(entry, index)| index.score(&query).map(|points| (points, entry))),
        MAX_RESULTS,
    );
    if ranked.is_empty() {
        return json!({
            "status": "no_match",
            "jurisdiction": file.jurisdiction,
            "message": "That isn't in my verified California law notes. Don't guess: suggest the rider check the California Vehicle Code, the DMV, or the CHP.",
            "topics_covered": file.entries.iter().map(|entry| entry.topic.as_str()).collect::<Vec<_>>(),
        });
    }
    let matches: Vec<Value> = ranked
        .iter()
        .map(|entry| {
            json!({
                "topic": entry.topic,
                "rule": entry.rule,
                "citation": entry.citation,
                "quote": entry.quote,
                "rider_tip": entry.rider_tip,
                "source_url": entry.source_url,
                "verified": entry.verified,
                "confidence": entry.confidence,
            })
        })
        .collect();
    json!({"status": "ok", "jurisdiction": file.jurisdiction, "matches": matches, "note": DISCLAIMER})
}

/// Number of verified entries, for startup logging.
pub fn entry_count() -> usize {
    CALIFORNIA.entries.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn knowledge_file_is_valid_and_every_entry_is_sourced() {
        assert!(!CALIFORNIA.entries.is_empty());
        for entry in &CALIFORNIA.entries {
            assert!(entry.source_url.starts_with("https://"), "{} needs an https source", entry.topic);
            assert!(!entry.citation.trim().is_empty(), "{} needs a citation", entry.topic);
            assert!(!entry.verified.trim().is_empty(), "{} needs a verified date", entry.topic);
            assert!(entry.quote.split_whitespace().count() <= 60, "{} quote too long", entry.topic);
        }
    }

    #[test]
    fn common_rider_questions_find_the_right_law() {
        let cases = [
            ("is lane splitting legal", "CVC 21658.1"),
            ("do I have to wear a helmet", "CVC 27803"),
            ("can I use the carpool lane on my bike", "CVC 21655.5"),
            ("what do I do if a cop pulls me over", "DMV California Driver Handbook, Law Enforcement Stops"),
            ("how many points for going over 100", "CVC 22348(b)"),
            ("are motorcycle only checkpoints legal", "CVC 2814.1(d), 2814.2"),
            ("are my ape hangers too tall", "CVC 27801"),
            ("can I wear earbuds or helmet speakers while riding", "CVC 27400"),
            ("can I use my phone on the handlebars", "CVC 23123.5"),
            ("what is the move over law", "CVC 21809 (AB 390)"),
            ("what do I do after a crash", "CVC 20001, 20002, 16000"),
            ("do I have to consent to a search when CHP pulls me over", "DMV California Driver Handbook, Your Rights During the Enforcement Stop"),
            // Plurals find singular entries.
            ("are helmets required", "CVC 27803"),
            // A section number finds its entry, even in a citation naming several.
            ("what does section 27803 say", "CVC 27803"),
            ("what does 27800 cover", "CVC 27800 and 27803; DMV Motorcycle Handbook, Child Passengers"),
        ];
        for (question, citation) in cases {
            let result = lookup(&json!({"question": question}));
            let matches = result["matches"].as_array().unwrap_or_else(|| panic!("no match for {question:?}: {result}"));
            let citations: Vec<&str> = matches.iter().filter_map(|m| m["citation"].as_str()).collect();
            assert!(citations.contains(&citation), "{question:?} -> {citations:?}");
        }
    }

    #[test]
    fn unrelated_questions_get_no_match_instead_of_a_guess() {
        assert_eq!(lookup(&json!({"question": "what's the best pizza in town"}))["status"], "no_match");
        assert_eq!(lookup(&json!({"question": "best pizza near me"}))["status"], "no_match");
        assert_eq!(lookup(&json!({"question": "what time is it"}))["status"], "no_match");
    }

    #[test]
    fn weak_matches_are_left_out() {
        // Only entries scoring near the best one are sent to Marie.
        let result = lookup(&json!({"question": "what happens if I get pulled over"}));
        let matches = result["matches"].as_array().unwrap();
        assert_eq!(matches[0]["topic"], "What to do when pulled over", "{result}");
        assert_eq!(matches.len(), 1, "{result}");
    }

    #[test]
    fn other_states_are_not_answered_from_california_law() {
        assert_eq!(lookup(&json!({"question": "lane splitting", "state": "Texas"}))["status"], "not_covered");
    }

    #[test]
    fn empty_questions_are_rejected() {
        assert!(lookup(&json!({"question": "  "}))["error"].is_string());
    }
}
