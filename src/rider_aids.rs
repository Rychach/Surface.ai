//! Motorcycle rider aids Marie can explain: what each system does, how to
//! use it, its limits, the brand's own name for it, and which models have it
//! as standard or optional (model years 2016-2026, Japanese and European
//! brands), with sources.
//!
//! The knowledge lives in `src/knowledge/rider_aids.json`, compiled into the
//! server. Brand-neutral entries (brand "All brands") explain the technology;
//! brand entries give that brand's name, controls and fitment. When the rider
//! doesn't name a bike, the first bike in their garage is used, so "how do I
//! turn off traction control" answers for the bike they actually ride.

use crate::knowledge;
use serde::Deserialize;
use serde_json::{json, Value};
use std::sync::LazyLock;

const RIDER_AIDS_JSON: &str = include_str!("knowledge/rider_aids.json");
const MAX_RESULTS: usize = 4;
const GENERIC_BRAND: &str = "All brands";
const NOTE: &str = "Fitment varies by market, model year and trim; the rider's owner's manual and spec sheet are the final word.";

#[derive(Debug, Clone, Deserialize)]
pub struct AidEntry {
    pub name: String,
    pub brand: String,
    pub aid_type: String,
    #[serde(default)]
    pub keywords: Vec<String>,
    pub what_it_does: String,
    #[serde(default)]
    pub how_to_use: String,
    #[serde(default)]
    pub limits: String,
    #[serde(default)]
    pub standard_on: String,
    #[serde(default)]
    pub optional_on: String,
    pub source_url: String,
    #[serde(default)]
    pub confidence: String,
    pub verified: String,
}

#[derive(Debug, Deserialize)]
struct AidsFile {
    entries: Vec<AidEntry>,
}

static AIDS: LazyLock<AidsFile> =
    LazyLock::new(|| serde_json::from_str(RIDER_AIDS_JSON).expect("src/knowledge/rider_aids.json must be valid"));

/// Per entry, in file order and built once: its search index and its
/// fitment text (models it is standard or optional on), lower-case.
static INDEX: LazyLock<Vec<(knowledge::Indexed, String)>> = LazyLock::new(|| {
    AIDS.entries
        .iter()
        .map(|entry| {
            let body = format!("{} {} {}", entry.what_it_does, entry.how_to_use, entry.aid_type.replace('_', " "));
            let searchable = knowledge::Searchable { keywords: &entry.keywords, title: &entry.name, body: &body, exact: &[] };
            let fitment = format!("{} {}", entry.standard_on, entry.optional_on).to_lowercase();
            (knowledge::Indexed::new(&searchable, &AID_STOP_WORDS), fitment)
        })
        .collect()
});

/// Domain words that don't help tell one aid from another.
const AID_STOP_WORDS: [&str; 6] = ["bike", "motorcycle", "motorbike", "my", "mine", "work"];

/// Brands covered, with the words riders use for them.
const BRANDS: [(&str, &[&str]); 11] = [
    ("Honda", &["honda"]),
    ("Yamaha", &["yamaha"]),
    ("Kawasaki", &["kawasaki", "kawi"]),
    ("Suzuki", &["suzuki"]),
    ("BMW", &["bmw", "beemer", "motorrad"]),
    ("Ducati", &["ducati"]),
    ("KTM", &["ktm"]),
    ("Triumph", &["triumph"]),
    ("Aprilia", &["aprilia"]),
    ("Moto Guzzi", &["guzzi", "moto guzzi"]),
    ("MV Agusta", &["mv agusta", "agusta"]),
];

/// The brand a piece of text names ("my Ducati", "Kawasaki"), if any.
fn brand_in(text: &str) -> Option<&'static str> {
    let text = knowledge::normalize_spaces(text);
    let padded = format!(" {text} ");
    BRANDS
        .iter()
        .find(|(_, names)| names.iter().any(|name| padded.contains(&format!(" {name} "))))
        .map(|(brand, _)| *brand)
}

/// The `lookup_rider_aid` tool. `garage_bike` is the rider's first saved
/// motorcycle (make, model), used when the question names no brand.
pub fn lookup(args: &Value, garage_bike: Option<(String, String)>) -> Value {
    let question = args.get("question").and_then(Value::as_str).unwrap_or("").trim();
    if question.is_empty() {
        return json!({"error": "Say what you want to know, for example 'how do I change the traction control level'."});
    }
    let named_make = args.get("make").and_then(Value::as_str).filter(|make| !make.trim().is_empty());
    let named_model = args.get("model").and_then(Value::as_str).unwrap_or("").trim().to_owned();
    // Brand: as named in the call, else in the question, else the garage bike.
    let (brand, model, from_garage) = match named_make.and_then(brand_in).or_else(|| brand_in(question)) {
        Some(brand) => (Some(brand), named_model, false),
        None => match garage_bike.as_ref().and_then(|(make, model)| brand_in(make).map(|brand| (brand, model.clone()))) {
            Some((brand, model)) => (Some(brand), if named_model.is_empty() { model } else { named_model }, true),
            None => (None, named_model, false),
        },
    };

    let query = knowledge::Query::new(question, &AID_STOP_WORDS);
    let model_words = knowledge::words(&model, &AID_STOP_WORDS);
    let scored = AIDS.entries.iter().zip(INDEX.iter()).filter_map(|(entry, (index, fitment))| {
        let mut points = index.score(&query)?;
        match brand {
            // The rider's brand first, then the plain explanation of the technology.
            Some(brand) if entry.brand == brand => {
                points += 12;
                if model_words.iter().any(|word| word.len() > 1 && fitment.contains(word.as_str())) {
                    points += 6;
                }
            }
            Some(_) if entry.brand == GENERIC_BRAND => points += 4,
            // Another brand's system: only if nothing better fits.
            Some(_) => points = points.saturating_sub(10),
            None if entry.brand == GENERIC_BRAND => points += 6,
            None => {}
        }
        (points > 0).then_some((points, entry))
    });
    let ranked = knowledge::best(scored, MAX_RESULTS);
    if ranked.is_empty() {
        return json!({
            "status": "no_match",
            "message": "That isn't in my verified rider-aid notes. Don't guess: suggest the owner's manual or a dealer.",
        });
    }
    let matches: Vec<Value> = ranked
        .iter()
        .map(|entry| {
            json!({
                "name": entry.name,
                "brand": entry.brand,
                "what_it_does": entry.what_it_does,
                "how_to_use": entry.how_to_use,
                "limits": entry.limits,
                "standard_on": entry.standard_on,
                "optional_on": entry.optional_on,
                "source_url": entry.source_url,
                "confidence": entry.confidence,
                "verified": entry.verified,
            })
        })
        .collect();
    let mut result = json!({"status": "ok", "matches": matches, "note": NOTE});
    if let Some(brand) = brand {
        result["bike"] = json!({"brand": brand, "model": model, "from_garage": from_garage});
    }
    result
}

/// Number of entries, for startup logging.
pub fn entry_count() -> usize {
    AIDS.entries.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn knowledge_file_is_valid_and_every_entry_is_sourced() {
        assert!(!AIDS.entries.is_empty());
        for entry in &AIDS.entries {
            assert!(entry.source_url.starts_with("https://"), "{} needs an https source", entry.name);
            assert!(!entry.verified.trim().is_empty(), "{} needs a verified date", entry.name);
            assert!(
                entry.brand == GENERIC_BRAND || BRANDS.iter().any(|(brand, _)| *brand == entry.brand),
                "{} has unknown brand {}",
                entry.name,
                entry.brand
            );
        }
    }

    #[test]
    fn brands_are_recognised_in_everyday_words() {
        assert_eq!(brand_in("how do I set up my Kawi"), Some("Kawasaki"));
        assert_eq!(brand_in("Moto Guzzi Stelvio"), Some("Moto Guzzi"));
        assert_eq!(brand_in("a beemer"), Some("BMW"));
        assert_eq!(brand_in("my bike"), None);
    }

    fn first_match(question: &str, garage: Option<(&str, &str)>) -> Value {
        let garage = garage.map(|(make, model)| (make.to_owned(), model.to_owned()));
        let result = lookup(&json!({"question": question}), garage);
        assert_eq!(result["status"], "ok", "{question:?}: {result}");
        result["matches"][0].clone()
    }

    #[test]
    fn answers_for_the_riders_own_bike_from_the_garage() {
        let ktm = first_match("how do I turn off traction control", Some(("KTM", "1290 Super Adventure S")));
        assert_eq!(ktm["brand"], "KTM", "{ktm}");
        let ducati = first_match("does it have radar cruise", Some(("Ducati", "Multistrada V4 S")));
        assert_eq!(ducati["brand"], "Ducati", "{ducati}");
        assert!(ducati["name"].as_str().unwrap().contains("Cruise"), "{ducati}");
    }

    #[test]
    fn a_brand_named_in_the_question_beats_the_garage() {
        let bmw = first_match("how does the BMW ASA automatic work", Some(("KTM", "390 Duke")));
        assert_eq!(bmw["brand"], "BMW", "{bmw}");
    }

    #[test]
    fn japanese_brand_names_and_garage_bikes_work() {
        let honda = first_match("how does the dct work", Some(("Honda", "Africa Twin")));
        assert_eq!(honda["brand"], "Honda", "{honda}");
        assert!(honda["name"].as_str().unwrap().contains("DCT"), "{honda}");
        let yamaha = first_match("what is YRC", None);
        assert_eq!(yamaha["brand"], "Yamaha", "{yamaha}");
        let suzuki = first_match("how many traction control levels", Some(("Suzuki", "Hayabusa")));
        assert_eq!(suzuki["brand"], "Suzuki", "{suzuki}");
    }

    #[test]
    fn other_brands_drop_out_when_the_riders_brand_answers() {
        let result = lookup(&json!({"question": "how do I change riding modes"}), Some(("Yamaha".into(), "MT-10 SP".into())));
        let brands: Vec<&str> = result["matches"].as_array().unwrap().iter().map(|m| m["brand"].as_str().unwrap()).collect();
        assert_eq!(brands[0], "Yamaha", "{result}");
        assert!(brands.iter().all(|brand| *brand == "Yamaha" || *brand == GENERIC_BRAND), "{brands:?}");
    }

    #[test]
    fn general_questions_get_the_plain_explanation() {
        let generic = first_match("will adaptive cruise stop for a stopped car", None);
        assert_eq!(generic["brand"], GENERIC_BRAND, "{generic}");
        assert!(generic["limits"].as_str().unwrap().contains("stopped"), "{generic}");
    }

    #[test]
    fn the_garage_bike_is_reported_back() {
        let result = lookup(&json!({"question": "what riding modes are there"}), Some(("Triumph".into(), "Tiger 900".into())));
        assert_eq!(result["bike"]["brand"], "Triumph");
        assert_eq!(result["bike"]["from_garage"], true);
    }

    #[test]
    fn unrelated_questions_get_no_match() {
        assert_eq!(lookup(&json!({"question": "what's the weather tomorrow"}), None)["status"], "no_match");
    }

    #[test]
    fn empty_questions_are_rejected() {
        assert!(lookup(&json!({"question": " "}), None)["error"].is_string());
    }
}
