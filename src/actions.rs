//! "What Marie did": a short list, per rider, of what the assistant just did,
//! so the app can show each action and offer to undo it (DESIGN.md, Glass Box
//! Rule).
//!
//! Kept in memory only and never logged. An entry holds the tool's name and,
//! for a memory change, the rider's own fact; never the text of a notification,
//! a web page or a search.

use std::collections::{HashMap, VecDeque};
use std::sync::Mutex;

use serde_json::{json, Value};

use crate::memory::FactSource;

const KEPT_PER_RIDER: usize = 30;

/// How an action is reversed.
#[derive(Debug, Clone, PartialEq)]
pub enum Undo {
    /// She remembered something: forget exactly that.
    ForgetFact(String),
    /// She forgot things: remember them again, as they were.
    RememberFacts(Vec<(String, FactSource)>),
    /// She changed the music: the opposite control, carried out by the rider's own phone.
    Media(&'static str),
    /// A maintenance record was added (by a developer key): take it out again.
    RemoveRecord { bike_id: String, record_id: String },
}

#[derive(Debug, Clone)]
struct Entry {
    id: u64,
    tool: String,
    detail: String,
    at_unix: i64,
    undo: Option<Undo>,
    undone: bool,
}

#[derive(Default)]
pub struct ActionLog {
    riders: Mutex<HashMap<String, VecDeque<Entry>>>,
    next_id: std::sync::atomic::AtomicU64,
}

impl ActionLog {
    pub fn record(&self, email: &str, tool: &str, detail: &str, undo: Option<Undo>) {
        let id = self.next_id.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
        let at_unix = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0);
        let Ok(mut riders) = self.riders.lock() else { return };
        let entries = riders.entry(email.to_lowercase()).or_default();
        entries.push_front(Entry { id, tool: tool.to_owned(), detail: detail.chars().take(160).collect(), at_unix, undo, undone: false });
        entries.truncate(KEPT_PER_RIDER);
    }

    /// Records something that may happen many times in a row (a developer's
    /// agent reading the garage), unless the newest entry already says so:
    /// repeats must not push the entries that can be undone off the list.
    pub fn record_once(&self, email: &str, tool: &str, detail: &str) {
        let repeated = self.riders.lock().is_ok_and(|riders| {
            riders.get(&email.to_lowercase()).and_then(|entries| entries.front()).is_some_and(|newest| newest.tool == tool && newest.detail == detail)
        });
        if !repeated {
            self.record(email, tool, detail, None);
        }
    }

    /// Newest first.
    pub fn list(&self, email: &str) -> Value {
        let Ok(riders) = self.riders.lock() else { return json!([]) };
        let entries = riders.get(&email.to_lowercase());
        json!(entries.into_iter().flatten().map(|entry| json!({
            "id": entry.id.to_string(), "tool": entry.tool, "detail": entry.detail, "at_unix": entry.at_unix,
            "can_undo": entry.undo.is_some() && !entry.undone, "undone": entry.undone,
        })).collect::<Vec<_>>())
    }

    /// Takes the way to undo an entry, marking it undone; `None` if there is nothing to undo.
    pub fn take_undo(&self, email: &str, id: &str) -> Option<Undo> {
        let mut riders = self.riders.lock().ok()?;
        let entry = riders.get_mut(&email.to_lowercase())?.iter_mut().find(|entry| entry.id.to_string() == id && !entry.undone)?;
        let undo = entry.undo.clone()?;
        entry.undone = true;
        Some(undo)
    }
}

/// What to record for a tool that has just run: `None` when nothing happened
/// (an error, or a repeat the tool refused). `detail` is shown to the rider.
pub fn describe(tool: &str, args: &Value, result: &Value) -> Option<(String, Option<Undo>)> {
    if result.get("error").is_some() {
        return None;
    }
    let status = result.get("status").and_then(Value::as_str).unwrap_or("");
    let text = |key: &str| args.get(key).and_then(Value::as_str).unwrap_or("").trim().to_owned();
    match tool {
        "remember_about_rider" => (status == "remembered").then(|| (text("fact"), Some(Undo::ForgetFact(text("fact"))))),
        // The facts it removed are added by the caller, which saw the memory before and after.
        "forget_about_rider" => (result.get("facts_removed").and_then(Value::as_u64).unwrap_or(0) > 0).then(|| (String::new(), None)),
        "media_control" => {
            let action = result.get("action").and_then(Value::as_str).unwrap_or("");
            let opposite = match action {
                "pause" => "play",
                "play" => "pause",
                "next" => "previous",
                "previous" => "next",
                _ => return None,
            };
            matches!(status, "ok" | "sent_key").then(|| (action.to_owned(), Some(Undo::Media(opposite))))
        }
        // Private or other people's text is never kept, only that the tool ran.
        "read_notifications" | "web_search" | "read_webpage" | "get_now_playing" | "identify_song" => Some((String::new(), None)),
        "start_navigation" => Some((text("destination"), None)),
        "search_in_maps" => Some((text("query"), None)),
        "get_weather" => Some((text("place"), None)),
        // Looking at the rider's own profile or settings is not worth a line.
        "get_profile" | "get_device_settings" | "recall_rider_memory" => None,
        _ => Some((String::new(), None)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn records_newest_first_and_undoes_once() {
        let log = ActionLog::default();
        log.record("Rider@Example.com", "get_weather", "Bay Area", None);
        log.record("rider@example.com", "remember_about_rider", "Prefers back roads", Some(Undo::ForgetFact("Prefers back roads".into())));
        let list = log.list("rider@example.com");
        assert_eq!(list[0]["tool"], "remember_about_rider");
        assert_eq!(list[0]["can_undo"], true);
        assert_eq!(list[1]["can_undo"], false);
        let id = list[0]["id"].as_str().unwrap().to_owned();
        assert_eq!(log.take_undo("rider@example.com", &id), Some(Undo::ForgetFact("Prefers back roads".into())));
        assert_eq!(log.take_undo("rider@example.com", &id), None, "an action is undone once");
        assert_eq!(log.list("rider@example.com")[0]["undone"], true);
        // Another rider sees nothing and can undo nothing.
        assert_eq!(log.list("other@example.com"), json!([]));
        assert_eq!(log.take_undo("other@example.com", &id), None);
    }

    #[test]
    fn keeps_a_bounded_list_and_no_private_text() {
        let log = ActionLog::default();
        for n in 0..(KEPT_PER_RIDER + 5) {
            log.record("r@example.com", "get_weather", &n.to_string(), None);
        }
        assert_eq!(log.list("r@example.com").as_array().unwrap().len(), KEPT_PER_RIDER);
        let secret = json!({"status": "ok", "notifications": [{"text": "code 482913"}]});
        assert_eq!(describe("read_notifications", &json!({}), &secret), Some((String::new(), None)));
        assert_eq!(describe("web_search", &json!({"query": "private thing"}), &json!({"results": []})), Some((String::new(), None)));
    }

    #[test]
    fn describes_only_what_happened() {
        assert_eq!(describe("media_control", &json!({}), &json!({"status": "ok", "action": "pause"})), Some(("pause".into(), Some(Undo::Media("play")))));
        assert_eq!(describe("media_control", &json!({}), &json!({"status": "already_done", "action": "next"})), None);
        assert_eq!(describe("media_control", &json!({}), &json!({"status": "no_player"})), None);
        assert_eq!(describe("remember_about_rider", &json!({"fact": "x"}), &json!({"status": "already_known"})), None);
        assert_eq!(describe("save_place", &json!({}), &json!({"error": "no"})), None);
        assert_eq!(describe("get_profile", &json!({}), &json!({})), None);
    }
}
