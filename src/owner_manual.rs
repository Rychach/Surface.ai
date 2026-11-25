//! Owner's manuals Marie can read from, for the rider's own motorcycle.
//!
//! Manuals are loaded at startup from `HUD_MANUALS_DIR` (default
//! `data/manuals`, which is git-ignored): each file is one manual as JSON,
//! built from a manual the rider supplied, with one record per page (the
//! manual's own page number, chapter, sections and text). Manual text is the
//! manufacturer's copyrighted material, so it stays on this server, is never
//! compiled into the code, and is only used for riders whose garage bike the
//! manual is for.
//!
//! Search ranks pages by how often the question's distinctive words appear
//! (rarer words count more), boosts section titles, and returns the most
//! relevant passage of each page with its page number, so Marie can say
//! "page 5-5 of your manual says...".

use crate::knowledge;
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::Path;

const MAX_PAGES: usize = 3;
/// Characters of each page returned around the best-matching words.
const SNIPPET_CHARS: usize = 900;
const MANUAL_STOP_WORDS: [&str; 10] =
    ["bike", "motorcycle", "vehicle", "manual", "page", "yamaha", "mine", "should", "need", "tell"];

#[derive(Debug, Clone, Deserialize)]
pub struct ManualPage {
    pub page: String,
    #[serde(default)]
    pub chapter: String,
    #[serde(default)]
    pub sections: Vec<String>,
    pub text: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Manual {
    pub make: String,
    pub model: String,
    #[serde(default)]
    pub document: String,
    #[serde(default)]
    pub edition: String,
    pub title: String,
    /// Lower-case fragments that identify the model in a garage entry ("mt-10").
    #[serde(default)]
    pub match_words: Vec<String>,
    /// Everyday phrase -> the manual's own term, e.g. ["traction control", "tcs"].
    #[serde(default)]
    pub aliases: Vec<(String, String)>,
    pub pages: Vec<ManualPage>,
}

/// A manual with its search index.
struct Indexed {
    manual: Manual,
    /// Per page: word -> count.
    page_terms: Vec<HashMap<String, u32>>,
    /// Per page: words in its chapter and section titles.
    page_titles: Vec<Vec<String>>,
    /// Per page: its meaningful words joined by single spaces, for phrase matches.
    page_text: Vec<String>,
    page_title_text: Vec<String>,
    /// False for the index and front matter, which mention everything.
    searchable: Vec<bool>,
    /// Word -> number of pages containing it.
    document_frequency: HashMap<String, u32>,
}

impl Indexed {
    /// Adds the manual's own terms for everyday phrases ("traction control"
    /// also searches "TCS") and spells "tyre" the way the manual does.
    fn expand(&self, question: &str) -> String {
        let lower = knowledge::normalize_spaces(question).replace("tyre", "tire");
        let mut expanded = lower.clone();
        for (phrase, term) in &self.manual.aliases {
            if format!(" {lower} ").contains(&format!(" {} ", phrase.to_lowercase())) {
                expanded.push(' ');
                expanded.push_str(&term.to_lowercase());
            }
        }
        expanded
    }
}

#[derive(Default)]
pub struct OwnerManuals {
    manuals: Vec<Indexed>,
}

fn words(text: &str) -> Vec<String> {
    knowledge::words(text, &MANUAL_STOP_WORDS).into_iter().map(singular).collect()
}

/// Simple plural folding so "fuse box" finds "fuse boxes" and "fuses".
fn singular(word: String) -> String {
    if word.len() > 4 && word.ends_with("es") && (word.ends_with("xes") || word.ends_with("ches") || word.ends_with("shes")) {
        word[..word.len() - 2].to_owned()
    } else if word.len() > 3 && word.ends_with('s') && !word.ends_with("ss") && !word.ends_with("us") {
        word[..word.len() - 1].to_owned()
    } else {
        word
    }
}

impl OwnerManuals {
    /// Loads every `*.json` manual in `dir`; unreadable files are reported and skipped.
    pub fn load_dir(dir: &Path) -> Self {
        let mut manuals = Vec::new();
        let Ok(entries) = std::fs::read_dir(dir) else { return Self::default() };
        let mut paths: Vec<_> = entries.filter_map(Result::ok).map(|entry| entry.path()).collect();
        paths.sort();
        for path in paths.into_iter().filter(|path| path.extension().is_some_and(|ext| ext == "json")) {
            match std::fs::read(&path).map_err(|e| e.to_string()).and_then(|bytes| serde_json::from_slice::<Manual>(&bytes).map_err(|e| e.to_string())) {
                Ok(manual) => manuals.push(Self::index(manual)),
                Err(error) => eprintln!("Skipping owner's manual {}: {error}", path.display()),
            }
        }
        Self { manuals }
    }

    #[cfg(test)]
    fn from_manuals(manuals: Vec<Manual>) -> Self {
        Self { manuals: manuals.into_iter().map(Self::index).collect() }
    }

    fn index(manual: Manual) -> Indexed {
        let mut document_frequency: HashMap<String, u32> = HashMap::new();
        let mut page_terms = Vec::with_capacity(manual.pages.len());
        let mut page_titles = Vec::with_capacity(manual.pages.len());
        let mut page_text = Vec::with_capacity(manual.pages.len());
        let mut page_title_text = Vec::with_capacity(manual.pages.len());
        let mut searchable = Vec::with_capacity(manual.pages.len());
        for page in &manual.pages {
            let page_words = words(&page.text);
            let mut counts: HashMap<String, u32> = HashMap::new();
            for word in &page_words {
                *counts.entry(word.clone()).or_default() += 1;
            }
            for word in counts.keys() {
                *document_frequency.entry(word.clone()).or_default() += 1;
            }
            page_terms.push(counts);
            let titles = words(&format!("{} {}", page.chapter, page.sections.join(" ")));
            page_title_text.push(format!(" {} ", titles.join(" ")));
            page_titles.push(titles);
            page_text.push(format!(" {} ", page_words.join(" ")));
            let front_matter = page.page.starts_with("pdf");
            searchable.push(!front_matter && !page.chapter.eq_ignore_ascii_case("Index"));
        }
        Indexed { manual, page_terms, page_titles, page_text, page_title_text, searchable, document_frequency }
    }

    pub fn len(&self) -> usize {
        self.manuals.len()
    }

    /// Titles of the loaded manuals, for startup logging.
    pub fn titles(&self) -> Vec<String> {
        self.manuals.iter().map(|indexed| indexed.manual.title.clone()).collect()
    }

    /// The manual for a bike, matched on make and a model fragment.
    fn manual_for(&self, make: &str, model: &str) -> Option<&Indexed> {
        let bike = format!("{} {}", make, model).to_lowercase();
        let compact: String = bike.chars().filter(|c| c.is_alphanumeric()).collect();
        self.manuals.iter().find(|indexed| {
            let manual = &indexed.manual;
            bike.contains(&manual.make.to_lowercase())
                && manual.match_words.iter().any(|word| {
                    let word_compact: String = word.chars().filter(|c| c.is_alphanumeric()).collect();
                    bike.contains(word.as_str()) || (!word_compact.is_empty() && compact.contains(&word_compact))
                })
        })
    }

    /// The `lookup_owner_manual` tool. The bike comes from the call's make and
    /// model, else from the rider's garage.
    pub fn lookup(&self, args: &Value, garage_bike: Option<(String, String)>) -> Value {
        let question = args.get("question").and_then(Value::as_str).unwrap_or("").trim();
        if question.is_empty() {
            return json!({"error": "Say what you want to look up, for example 'tyre pressures' or 'how do I change riding modes'."});
        }
        let named = match (args.get("make").and_then(Value::as_str), args.get("model").and_then(Value::as_str)) {
            (Some(make), Some(model)) if !make.trim().is_empty() => Some((make.to_owned(), model.to_owned())),
            _ => None,
        };
        let Some((make, model)) = named.or(garage_bike) else {
            return json!({"status": "no_bike", "message": "I don't know which motorcycle you ride. Add it to your garage and I can use its owner's manual."});
        };
        let Some(indexed) = self.manual_for(&make, &model) else {
            return json!({
                "status": "no_manual",
                "message": format!("I don't have the owner's manual for the {make} {model} yet."),
                "manuals_available": self.titles(),
            });
        };
        let expanded = indexed.expand(question);
        let question_words = words(&expanded);
        // Adjacent word pairs ("traction control", "warning light") are strong evidence.
        let pairs: Vec<String> = question_words.windows(2).map(|pair| format!("{} {}", pair[0], pair[1])).collect();
        let pages = indexed.manual.pages.len().max(1) as f64;
        let idf = |word: &str| {
            let df = indexed.document_frequency.get(word).copied().unwrap_or(0) as f64;
            (pages / (1.0 + df)).ln().max(0.1) + 1.0
        };
        let mut ranked: Vec<(f64, usize)> = indexed
            .page_terms
            .iter()
            .enumerate()
            .filter(|(index, _)| indexed.searchable[*index])
            .filter_map(|(index, counts)| {
                let mut score = 0.0;
                let mut matched = 0;
                let mut title_hit = false;
                for word in &question_words {
                    let in_title = indexed.page_titles[index].contains(word);
                    let count = counts.get(word).copied().unwrap_or(0);
                    if count == 0 && !in_title {
                        continue;
                    }
                    matched += 1;
                    score += idf(word) * (1.0 + (count as f64).ln_1p());
                    if in_title {
                        score += 3.0 * idf(word);
                        title_hit = true;
                    }
                }
                for pair in &pairs {
                    let pair_idf: f64 = pair.split(' ').map(|word| idf(word)).sum();
                    if indexed.page_title_text[index].contains(pair.as_str()) {
                        score += 3.0 * pair_idf;
                    } else if indexed.page_text[index].contains(pair.as_str()) {
                        score += 1.5 * pair_idf;
                    }
                }
                // One shared word is not enough evidence, unless it's in a section title.
                let enough = matched >= 2 || (matched == 1 && (title_hit || question_words.len() == 1));
                (enough && score > 0.0).then_some((score, index))
            })
            .collect();
        ranked.sort_by(|a, b| b.0.total_cmp(&a.0));
        if ranked.is_empty() {
            return json!({
                "status": "no_match",
                "manual": indexed.manual.title,
                "message": "Nothing in the owner's manual matched that. Suggest checking the manual's index or asking a dealer.",
            });
        }
        let results: Vec<Value> = ranked
            .iter()
            .take(MAX_PAGES)
            .map(|(_, index)| {
                let page = &indexed.manual.pages[*index];
                json!({
                    "page": page.page,
                    "chapter": page.chapter,
                    "sections": page.sections,
                    "text": snippet(&page.text, &question_words),
                })
            })
            .collect();
        json!({
            "status": "ok",
            "manual": indexed.manual.title,
            "model": indexed.manual.model,
            "document": indexed.manual.document,
            "edition": indexed.manual.edition,
            "results": results,
            "note": "Quote the manual's instructions and warnings faithfully and say the page number. Never improvise maintenance or torque values that aren't in the text.",
        })
    }
}

/// The part of a page around the densest cluster of question words.
fn snippet(text: &str, question_words: &[String]) -> String {
    let chars: Vec<char> = text.chars().collect();
    if chars.len() <= SNIPPET_CHARS {
        return text.to_owned();
    }
    let lower = text.to_lowercase();
    let lower_chars: Vec<char> = lower.chars().collect();
    // Positions (in chars) where any question word starts.
    let mut hits = Vec::new();
    for word in question_words {
        let mut from = 0;
        while let Some(found) = lower[from..].find(word.as_str()) {
            let byte = from + found;
            hits.push(lower[..byte].chars().count());
            from = byte + word.len().max(1);
        }
    }
    let start = if hits.is_empty() {
        0
    } else {
        hits.sort_unstable();
        // Window start (a bit before a hit) that covers the most hits.
        let mut best = (0, hits[0]);
        for &hit in &hits {
            let window_start = hit.saturating_sub(120);
            let covered = hits.iter().filter(|&&h| h >= window_start && h < window_start + SNIPPET_CHARS).count();
            if covered > best.0 {
                best = (covered, window_start);
            }
        }
        best.1.min(lower_chars.len().saturating_sub(SNIPPET_CHARS))
    };
    let end = (start + SNIPPET_CHARS).min(chars.len());
    let mut out: String = chars[start..end].iter().collect();
    if start > 0 {
        out = format!("…{out}");
    }
    if end < chars.len() {
        out.push('…');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn manual() -> Manual {
        Manual {
            make: "Yamaha".into(),
            model: "MT-10 SP".into(),
            document: "TEST".into(),
            edition: "2022-09".into(),
            title: "Test MT-10 SP manual".into(),
            match_words: vec!["mt-10".into(), "mt10".into()],
            aliases: vec![("traction control".into(), "tcs".into())],
            pages: vec![
                ManualPage { page: "5-5".into(), chapter: "Instrument and control functions".into(), sections: vec!["Traction control system".into()], text: "To turn the traction control system off, push the MODE switch until TCS OFF is displayed. When the traction control system has been turned off, the SCS and LIF systems are also turned off.".into() },
                ManualPage { page: "8-20".into(), chapter: "Periodic maintenance and adjustment".into(), sections: vec!["Tires".into()], text: "Tire air pressure (measured on cold tires): front 250 kPa, rear 290 kPa. Check the tire pressure before each ride.".into() },
                ManualPage { page: "7-5".into(), chapter: "Operation and important riding points".into(), sections: vec!["Parking".into()], text: "When parking, stop the engine and remove the key.".into() },
            ],
        }
    }

    #[test]
    fn finds_the_right_page_for_the_riders_bike() {
        let manuals = OwnerManuals::from_manuals(vec![manual()]);
        let garage = Some(("Yamaha".to_owned(), "MT-10 SP".to_owned()));
        let result = manuals.lookup(&json!({"question": "how do I turn off traction control"}), garage.clone());
        assert_eq!(result["status"], "ok", "{result}");
        assert_eq!(result["results"][0]["page"], "5-5");
        let tyres = manuals.lookup(&json!({"question": "what tire pressure should I run"}), garage);
        assert_eq!(tyres["results"][0]["page"], "8-20", "{tyres}");
    }

    #[test]
    fn other_bikes_do_not_get_this_manual() {
        let manuals = OwnerManuals::from_manuals(vec![manual()]);
        let result = manuals.lookup(&json!({"question": "tire pressure"}), Some(("Honda".into(), "Africa Twin".into())));
        assert_eq!(result["status"], "no_manual");
        let none = manuals.lookup(&json!({"question": "tire pressure"}), None);
        assert_eq!(none["status"], "no_bike");
    }

    #[test]
    fn model_names_match_with_or_without_the_dash() {
        let manuals = OwnerManuals::from_manuals(vec![manual()]);
        assert!(manuals.manual_for("Yamaha", "MT10 SP").is_some());
        assert!(manuals.manual_for("yamaha", "Mt-10 SP (2025)").is_some());
        assert!(manuals.manual_for("Yamaha", "MT-07").is_none());
    }

    #[test]
    fn unrelated_questions_get_no_match() {
        let manuals = OwnerManuals::from_manuals(vec![manual()]);
        let result = manuals.lookup(&json!({"question": "best pizza downtown"}), Some(("Yamaha".into(), "MT-10 SP".into())));
        assert_eq!(result["status"], "no_match", "{result}");
    }

    #[test]
    fn plurals_fold_to_the_same_word() {
        assert_eq!(singular("boxes".into()), "box");
        assert_eq!(singular("fuses".into()), "fuse");
        assert_eq!(singular("tires".into()), "tire");
        assert_eq!(singular("brakes".into()), "brake");
        assert_eq!(singular("abs".into()), "abs");
        assert_eq!(singular("pass".into()), "pass");
        assert_eq!(singular("status".into()), "status");
    }

    #[test]
    fn snippets_centre_on_the_question_words() {
        let long = format!("{} The fuse box is under the seat. {}", "x ".repeat(800), "y ".repeat(800));
        let cut = snippet(&long, &["fuse".to_owned()]);
        assert!(cut.contains("fuse box"));
        assert!(cut.chars().count() <= SNIPPET_CHARS + 2);
    }
}
