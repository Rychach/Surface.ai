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
//! encrypted through `secure_store`. It is read once at startup and held in
//! memory, so a turn never touches the disk to read it.
//!
//! Facts are saved before the tool that changed them answers. The request
//! log is saved in the background instead: it changes on nearly every tool
//! call, and an encrypted, synced write there sat in the middle of Marie's
//! reply.

use serde::{Deserialize, Serialize};
use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};
use tokio::sync::{Mutex, RwLock};

/// Facts kept per rider; the oldest learned ones go first when full.
const MAX_FACTS: usize = 40;
/// Requests kept per rider for spotting habits.
const MAX_REQUESTS: usize = 200;
/// Longest single fact, in characters.
const MAX_FACT_CHARS: usize = 200;
/// Habits in Marie's instructions count only requests at least this old, so
/// the notes don't change in the middle of a call (each change makes the
/// model re-read the whole conversation instead of using its prompt cache).
/// Habits are about weeks of riding, so nothing is lost by the delay.
const HABIT_SETTLE_SECS: i64 = 3 * 60 * 60;
/// How the habits line of the rider notes begins. The model proxy keeps this
/// line fixed for a whole call, so it must be able to recognise it.
pub const HABITS_PREFIX: &str = "- Frequent requests:";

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

type Riders = Arc<RwLock<HashMap<String, RiderProfile>>>;

pub struct RiderMemory {
    path: Option<PathBuf>,
    riders: Riders,
    /// Held from snapshot to finished write, so saves land in the order their
    /// snapshots were taken and an older one never overwrites a newer one.
    save_lock: Arc<Mutex<()>>,
    /// A background save is queued and hasn't taken its snapshot yet.
    save_queued: Arc<AtomicBool>,
}

/// Writes the current memory, encrypted. See `save_lock`. `queued` is the
/// background save's flag, cleared once its turn comes and before its
/// snapshot, so a change after that point queues another save.
async fn save_now(path: &std::path::Path, riders: &Riders, save_lock: &Mutex<()>, queued: Option<&AtomicBool>) {
    let _in_order = save_lock.lock().await;
    if let Some(queued) = queued {
        queued.store(false, Ordering::SeqCst);
    }
    let Ok(snapshot) = serde_json::to_vec_pretty(&*riders.read().await) else { return };
    if let Err(error) = crate::secure_store::write_async(path, snapshot).await {
        tracing::error!(error = %error, "rider_memory_not_saved");
    }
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
        let riders = crate::secure_store::load_json_or_exit(&path, "rider memory");
        Self::with(Some(path), riders)
    }

    fn with(path: Option<PathBuf>, riders: HashMap<String, RiderProfile>) -> Self {
        Self {
            path,
            riders: Arc::new(RwLock::new(riders)),
            save_lock: Arc::new(Mutex::new(())),
            save_queued: Arc::new(AtomicBool::new(false)),
        }
    }

    /// Memory that is never written to disk (tests).
    #[cfg(test)]
    pub fn in_memory() -> Self {
        Self::with(None, HashMap::new())
    }

    /// Saves before returning: for changes the rider asked for.
    async fn save(&self) {
        let Some(path) = &self.path else { return };
        save_now(path, &self.riders, &self.save_lock, None).await;
    }

    /// Saves in the background, folding a burst of changes into one write.
    fn save_soon(&self) {
        let Some(path) = self.path.clone() else { return };
        if self.save_queued.swap(true, Ordering::SeqCst) {
            return; // the queued save hasn't taken its snapshot yet, so it will include this
        }
        let (riders, save_lock, queued) = (Arc::clone(&self.riders), Arc::clone(&self.save_lock), Arc::clone(&self.save_queued));
        tokio::spawn(async move { save_now(&path, &riders, &save_lock, Some(&queued)).await });
    }

    /// Waits until every background save so far has been written (tests).
    #[cfg(test)]
    async fn flush(&self) {
        loop {
            drop(self.save_lock.lock().await);
            if !self.save_queued.load(Ordering::SeqCst) {
                // Taking the lock once more waits out a save that already took its snapshot.
                drop(self.save_lock.lock().await);
                return;
            }
            tokio::task::yield_now().await;
        }
    }

    /// Adds a fact unless it is already known. Returns the exact stored text
    /// when inserted, so callers never need a racy follow-up profile read.
    pub async fn remember_fact(&self, email: &str, text: &str, source: FactSource) -> Option<String> {
        let text = clean_fact(text)?;
        let added = {
            let mut riders = self.riders.write().await;
            let profile = riders.entry(email.to_owned()).or_default();
            let key = normalize(&text);
            if profile.facts.iter().any(|fact| normalize(&fact.text) == key) {
                None
            } else {
                profile.facts.push(Fact { text: text.clone(), source, learned_at_unix: now_unix() });
                while profile.facts.len() > MAX_FACTS {
                    // Drop the oldest learned fact first; what the rider asked for stays longest.
                    let index = profile.facts.iter().position(|fact| fact.source == FactSource::Learned).unwrap_or(0);
                    profile.facts.remove(index);
                }
                Some(text)
            }
        };
        if added.is_some() {
            self.save().await;
        }
        added
    }

    /// Adds a fact unless it is already known. Returns true when it was new.
    pub async fn remember(&self, email: &str, text: &str, source: FactSource) -> bool {
        self.remember_fact(email, text, source).await.is_some()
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

    /// Notes one request (a tool call) for spotting habits. Saved in the
    /// background: this runs inside Marie's tool calls.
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
        self.save_soon();
    }

    pub async fn profile(&self, email: &str) -> RiderProfile {
        self.riders.read().await.get(email).cloned().unwrap_or_default()
    }

    /// The rider's most frequent requests made before `before_unix`, e.g.
    /// `search_in_maps: gas station (4x)`.
    fn habits(profile: &RiderProfile, limit: usize, before_unix: i64) -> Vec<String> {
        let mut counts: HashMap<(&str, String), usize> = HashMap::new();
        for request in profile.requests.iter().filter(|request| request.at_unix < before_unix) {
            *counts.entry((request.tool.as_str(), normalize(&request.subject))).or_default() += 1;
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

    /// Plain-text summary placed at the end of the assistant's instructions,
    /// fenced there as `<rider_notes>`. Every fact is included, not only those
    /// that look relevant to the question: the notes are small (at most
    /// `MAX_FACTS` short lines), and text that stays the same for the whole
    /// call is read from the prompt cache, where a per-question selection
    /// would make each turn re-read the conversation.
    pub async fn prompt_text(&self, email: &str) -> String {
        let riders = self.riders.read().await;
        let empty = RiderProfile::default();
        let profile = riders.get(email).unwrap_or(&empty);
        let habits = Self::habits(profile, 6, now_unix() - HABIT_SETTLE_SECS);
        if profile.facts.is_empty() && habits.is_empty() {
            return "Nothing yet. This may be your first conversation with this rider.".to_owned();
        }
        let mut lines = Vec::new();
        for fact in &profile.facts {
            lines.push(format!("- {}", fact.text));
        }
        if !habits.is_empty() {
            lines.push(format!("{HABITS_PREFIX} {}", habits.join("; ")));
        }
        lines.join("\n")
    }

    /// What `recall_rider_memory` returns to the assistant.
    pub async fn recall(&self, email: &str) -> serde_json::Value {
        let profile = self.profile(email).await;
        serde_json::json!({
            "status": "ok",
            "facts": profile.facts.iter().map(|fact| serde_json::json!({"text": fact.text, "source": fact.source})).collect::<Vec<_>>(),
            "frequent_requests": Self::habits(&profile, 10, i64::MAX),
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
        memory.remember("a@x.com", "Home is in Fresno", FactSource::Rider).await;
        for index in 0..MAX_FACTS {
            memory.remember("a@x.com", &format!("learned fact {index}"), FactSource::Learned).await;
        }
        let facts = memory.profile("a@x.com").await.facts;
        assert_eq!(facts.len(), MAX_FACTS);
        assert!(facts.iter().any(|fact| fact.text == "Home is in Fresno"));
    }

    /// Moves every logged request back in time, as if made on an earlier ride.
    async fn age_requests(memory: &RiderMemory, email: &str, seconds: i64) {
        for request in memory.riders.write().await.get_mut(email).unwrap().requests.iter_mut() {
            request.at_unix -= seconds;
        }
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
        age_requests(&memory, "a@x.com", HABIT_SETTLE_SECS + 60).await;
        let text = memory.prompt_text("a@x.com").await;
        assert!(text.contains("- Uses mph"));
        assert!(text.contains("search_in_maps: gas station (3x)"));
        assert!(!text.contains("get_weather"), "one-off requests are not habits: {text}");
    }

    #[tokio::test]
    async fn requests_during_a_call_leave_the_notes_unchanged() {
        // The notes sit before the conversation in Marie's request; if they
        // changed between turns, the conversation's prompt cache would be lost.
        let memory = RiderMemory::in_memory();
        memory.remember("a@x.com", "Rides a Yamaha MT-10", FactSource::Rider).await;
        for _ in 0..2 {
            memory.record_request("a@x.com", "search_in_maps", "gas station").await;
        }
        age_requests(&memory, "a@x.com", HABIT_SETTLE_SECS + 60).await;
        let first_turn = memory.prompt_text("a@x.com").await;
        assert!(first_turn.contains("gas station (2x)"), "{first_turn}");
        for _ in 0..3 {
            memory.record_request("a@x.com", "search_in_maps", "gas station").await;
            memory.record_request("a@x.com", "start_navigation", "Half Moon Bay").await;
        }
        assert_eq!(memory.prompt_text("a@x.com").await, first_turn);
        // Asking Marie what she knows still shows everything, today's included.
        let recalled = memory.recall("a@x.com").await;
        assert!(recalled["frequent_requests"].to_string().contains("gas station (5x)"), "{recalled}");
    }

    #[tokio::test]
    async fn background_saves_reach_the_disk_in_order() {
        let dir = std::env::temp_dir().join(format!("surface-memory-bg-{}", std::process::id()));
        let path = dir.join("rider_memory.json");
        {
            let memory = RiderMemory::load(path.clone()).await;
            for index in 0..25 {
                memory.record_request("a@x.com", "search_in_maps", &format!("place {index}")).await;
            }
            memory.remember("a@x.com", "Prefers Shell stations", FactSource::Rider).await;
            memory.record_request("a@x.com", "open_screen", "garage").await;
            memory.flush().await;
        }
        let reloaded = RiderMemory::load(path).await;
        let profile = reloaded.profile("a@x.com").await;
        assert_eq!(profile.requests.len(), 26, "no request lost to an out-of-order write");
        assert_eq!(profile.requests.back().unwrap().subject, "garage");
        assert_eq!(profile.facts[0].text, "Prefers Shell stations");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn survives_a_restart() {
        let dir = std::env::temp_dir().join(format!("surface-memory-test-{}", std::process::id()));
        let path = dir.join("rider_memory.json");
        {
            let memory = RiderMemory::load(path.clone()).await;
            memory.remember("a@x.com", "Commutes to Bakersfield", FactSource::Learned).await;
        }
        let reloaded = RiderMemory::load(path).await;
        assert_eq!(reloaded.profile("a@x.com").await.facts[0].text, "Commutes to Bakersfield");
        let _ = std::fs::remove_dir_all(dir);
    }
}
