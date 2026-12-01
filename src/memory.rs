//! What Marie remembers about each rider, so every conversation builds on
//! the ones before.
//!
//! Three kinds of input:
//! - facts the rider asked her to remember ("remember I prefer Shell"),
//!   through the `remember_about_rider` tool;
//! - facts learned after a call: Vapi extracts lasting preferences from the
//!   transcript (a structured output) and posts them in its end-of-call report;
//! - a log of recent requests (which tools, what was asked), from which the
//!   most frequent ones are summarised.
//!
//! The rider stays in control: `recall_rider_memory` reads it back and
//! `forget_about_rider` removes one fact or everything. Memory is stored per
//! account in one JSON file (`HUD_MEMORY_PATH`, default `data/rider_memory.json`),
//! written owner-only.

use serde::{Deserialize, Serialize};
use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};
use tokio::sync::RwLock;

/// Facts kept per rider; the oldest learned ones go first when full.
const MAX_FACTS: usize = 40;
/// Requests kept per rider for spotting habits.
const MAX_REQUESTS: usize = 200;
/// Longest single fact, in characters.
const MAX_FACT_CHARS: usize = 200;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FactSource {
    /// The rider asked Marie to remember it.
    Rider,
    /// Marie picked it up from a conversation.
    Learned,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Fact {
    pub text: String,
    pub source: FactSource,
    pub learned_at_unix: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Request {
    pub at_unix: i64,
    pub tool: String,
    /// Short description such as `gas station` or `home`; empty when not useful.
    pub subject: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct RiderProfile {
    #[serde(default)]
    pub facts: Vec<Fact>,
    #[serde(default)]
    pub requests: VecDeque<Request>,
}

pub struct RiderMemory {
    path: Option<PathBuf>,
    riders: RwLock<HashMap<String, RiderProfile>>,
}

fn now_unix() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|duration| duration.as_secs() as i64).unwrap_or(0)
}

/// Lower-case, single-spaced, without trailing punctuation: for duplicate checks.
fn normalize(text: &str) -> String {
    text.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .trim_end_matches(['.', '!', '?', ',', ';'])
        .to_lowercase()
}

/// Cleans a fact for storage: trimmed, one line, no control characters, capped.
fn clean_fact(text: &str) -> Option<String> {
    let single_line: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if single_line.is_empty() || single_line.chars().any(char::is_control) {
        return None;
    }
    Some(single_line.chars().take(MAX_FACT_CHARS).collect())
}

impl RiderMemory {
    /// Loads the memory file; a missing or unreadable file starts empty.
    pub async fn load(path: PathBuf) -> Self {
        let riders = match tokio::fs::read(&path).await {
            Ok(bytes) => serde_json::from_slice(&bytes).unwrap_or_else(|error| {
                eprintln!("Rider memory at {} is unreadable ({error}); starting empty.", path.display());
                HashMap::new()
            }),
            Err(_) => HashMap::new(),
        };
        Self { path: Some(path), riders: RwLock::new(riders) }
    }

    /// Memory that is never written to disk (tests).
    #[cfg(test)]
    pub fn in_memory() -> Self {
        Self { path: None, riders: RwLock::new(HashMap::new()) }
    }

    async fn save(&self) {
        let Some(path) = &self.path else { return };
        let snapshot = match serde_json::to_vec_pretty(&*self.riders.read().await) {
            Ok(bytes) => bytes,
            Err(_) => return,
        };
        if let Some(parent) = path.parent() {
            let _ = tokio::fs::create_dir_all(parent).await;
        }
        // Write a temporary file and rename it, so a crash never leaves half a file.
        let temporary = path.with_extension("json.tmp");
        if tokio::fs::write(&temporary, &snapshot).await.is_ok() {
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let _ = tokio::fs::set_permissions(&temporary, std::fs::Permissions::from_mode(0o600)).await;
            }
            let _ = tokio::fs::rename(&temporary, path).await;
        }
    }

    /// Adds a fact unless it is already known. Returns true when it was new.
    pub async fn remember(&self, email: &str, text: &str, source: FactSource) -> bool {
        let Some(text) = clean_fact(text) else { return false };
        let added = {
            let mut riders = self.riders.write().await;
            let profile = riders.entry(email.to_owned()).or_default();
            let key = normalize(&text);
            if profile.facts.iter().any(|fact| normalize(&fact.text) == key) {
                false
            } else {
                profile.facts.push(Fact { text, source, learned_at_unix: now_unix() });
                while profile.facts.len() > MAX_FACTS {
                    // Drop the oldest learned fact first; what the rider asked for stays longest.
                    let index = profile.facts.iter().position(|fact| fact.source == FactSource::Learned).unwrap_or(0);
                    profile.facts.remove(index);
                }
                true
            }
        };
        if added {
            self.save().await;
        }
        added
    }

    /// Removes facts mentioning `what` (case-insensitive), or every fact and
    /// the request history when `what` is "all"/"everything". Returns how many
    /// facts were removed.
    pub async fn forget(&self, email: &str, what: &str) -> usize {
        let what = normalize(what);
        let removed = {
            let mut riders = self.riders.write().await;
            let Some(profile) = riders.get_mut(email) else { return 0 };
            if matches!(what.as_str(), "all" | "everything" | "*") {
                let count = profile.facts.len();
                profile.facts.clear();
                profile.requests.clear();
                count
            } else if what.is_empty() {
                0
            } else {
                let before = profile.facts.len();
                profile.facts.retain(|fact| !normalize(&fact.text).contains(&what));
                before - profile.facts.len()
            }
        };
        self.save().await;
        removed
    }

    /// Removes exactly one fact (as listed in the app). Returns true if found.
    pub async fn forget_exact(&self, email: &str, text: &str) -> bool {
        let removed = {
            let mut riders = self.riders.write().await;
            let Some(profile) = riders.get_mut(email) else { return false };
            let before = profile.facts.len();
            profile.facts.retain(|fact| fact.text != text);
            before != profile.facts.len()
        };
        if removed {
            self.save().await;
        }
        removed
    }

    /// Notes one request (a tool call) for spotting habits.
    pub async fn record_request(&self, email: &str, tool: &str, subject: &str) {
        {
            let mut riders = self.riders.write().await;
            let profile = riders.entry(email.to_owned()).or_default();
            profile.requests.push_back(Request {
                at_unix: now_unix(),
                tool: tool.to_owned(),
                subject: clean_fact(subject).unwrap_or_default().chars().take(80).collect(),
            });
            while profile.requests.len() > MAX_REQUESTS {
                profile.requests.pop_front();
            }
        }
        self.save().await;
    }

    pub async fn profile(&self, email: &str) -> RiderProfile {
        self.riders.read().await.get(email).cloned().unwrap_or_default()
    }

    /// The rider's most frequent requests, e.g. `search_in_maps: gas station (4x)`.
    fn habits(profile: &RiderProfile, limit: usize) -> Vec<String> {
        let mut counts: HashMap<(String, String), usize> = HashMap::new();
        for request in &profile.requests {
            *counts.entry((request.tool.clone(), normalize(&request.subject))).or_default() += 1;
        }
        let mut ranked: Vec<_> = counts.into_iter().filter(|(_, count)| *count >= 2).collect();
        ranked.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        ranked
            .into_iter()
            .take(limit)
            .map(|((tool, subject), count)| {
                if subject.is_empty() {
                    format!("{tool} ({count}x)")
                } else {
                    format!("{tool}: {subject} ({count}x)")
                }
            })
            .collect()
    }

    /// Plain-text summary placed at the end of the assistant's instructions.
    pub async fn prompt_text(&self, email: &str) -> String {
        let profile = self.profile(email).await;
        let habits = Self::habits(&profile, 6);
        if profile.facts.is_empty() && habits.is_empty() {
            return "Nothing yet. This may be your first conversation with this rider.".to_owned();
        }
        let mut lines = Vec::new();
        for fact in &profile.facts {
            lines.push(format!("- {}", fact.text));
        }
        if !habits.is_empty() {
            lines.push(format!("- Frequent requests: {}", habits.join("; ")));
        }
        lines.join("\n")
    }

    /// What `recall_rider_memory` returns to the assistant.
    pub async fn recall(&self, email: &str) -> serde_json::Value {
        let profile = self.profile(email).await;
        serde_json::json!({
            "status": "ok",
            "facts": profile.facts.iter().map(|fact| serde_json::json!({"text": fact.text, "source": fact.source})).collect::<Vec<_>>(),
            "frequent_requests": Self::habits(&profile, 10),
            "requests_logged": profile.requests.len(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn remembers_without_duplicates_and_forgets() {
        let memory = RiderMemory::in_memory();
        assert!(memory.remember("a@x.com", "Prefers  Chevron stations.", FactSource::Rider).await);
        assert!(!memory.remember("a@x.com", "prefers   chevron stations", FactSource::Learned).await);
        assert!(memory.remember("a@x.com", "Rides a Yamaha MT-10", FactSource::Learned).await);
        assert_eq!(memory.profile("a@x.com").await.facts.len(), 2);
        assert_eq!(memory.forget("a@x.com", "chevron").await, 1);
        assert_eq!(memory.forget("a@x.com", "everything").await, 1);
        assert!(memory.profile("a@x.com").await.facts.is_empty());
        // Riders never see each other's memory.
        assert!(memory.profile("b@x.com").await.facts.is_empty());
    }

    #[tokio::test]
    async fn rejects_empty_or_control_character_facts() {
        let memory = RiderMemory::in_memory();
        assert!(!memory.remember("a@x.com", "   ", FactSource::Rider).await);
        assert!(!memory.remember("a@x.com", "bad\u{0007}fact", FactSource::Rider).await);
    }

    #[tokio::test]
    async fn rider_facts_outlive_learned_ones_when_full() {
        let memory = RiderMemory::in_memory();
        memory.remember("a@x.com", "Home is in Richmond, California 94803", FactSource::Rider).await;
        for index in 0..MAX_FACTS {
            memory.remember("a@x.com", &format!("learned fact {index}"), FactSource::Learned).await;
        }
        let facts = memory.profile("a@x.com").await.facts;
        assert_eq!(facts.len(), MAX_FACTS);
        assert!(facts.iter().any(|fact| fact.text == "Home is in Richmond, California 94803"));
    }

    #[tokio::test]
    async fn prompt_text_lists_facts_and_frequent_requests() {
        let memory = RiderMemory::in_memory();
        assert!(memory.prompt_text("a@x.com").await.starts_with("Nothing yet"));
        memory.remember("a@x.com", "Uses mph", FactSource::Rider).await;
        for _ in 0..3 {
            memory.record_request("a@x.com", "search_in_maps", "gas station").await;
        }
        memory.record_request("a@x.com", "get_weather", "").await;
        let text = memory.prompt_text("a@x.com").await;
        assert!(text.contains("- Uses mph"));
        assert!(text.contains("search_in_maps: gas station (3x)"));
        assert!(!text.contains("get_weather"), "one-off requests are not habits: {text}");
    }

    #[tokio::test]
    async fn survives_a_restart() {
        let dir = std::env::temp_dir().join(format!("surface-memory-test-{}", std::process::id()));
        let path = dir.join("rider_memory.json");
        {
            let memory = RiderMemory::load(path.clone()).await;
            memory.remember("a@x.com", "Commutes to San Francisco", FactSource::Learned).await;
        }
        let reloaded = RiderMemory::load(path).await;
        assert_eq!(reloaded.profile("a@x.com").await.facts[0].text, "Commutes to San Francisco");
        let _ = std::fs::remove_dir_all(dir);
    }
}
