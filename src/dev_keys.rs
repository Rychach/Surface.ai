//! Developer keys: what a rider gives their own AI agent so it can reach
//! their Surface data over the MCP endpoint (`mcp.rs`).
//!
//! A key is shown once, when it is made. Only its SHA-256 digest is kept, in
//! a file beside the accounts file, written through `secure_store` like every
//! other data file. A key is 32 random bytes, so a plain digest is enough: it
//! cannot be guessed the way a password can.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use rand::RngCore;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::sync::RwLock;

/// Every key starts with this, so one found in a file or a log is recognisable.
pub const KEY_PREFIX: &str = "sfk_";
pub const MAX_KEYS_PER_RIDER: usize = 5;
const MAX_LABEL_CHARS: usize = 40;
/// Tool calls one key may make: this many at once, then one more every two seconds (30 a minute).
const CALL_BURST: f64 = 30.0;
const CALL_SECONDS_PER_TOKEN: f64 = 2.0;

#[derive(Debug, Clone, Serialize, Deserialize)]
struct StoredKey {
    id: String,
    email: String,
    label: String,
    created_at_unix: i64,
    /// `YYYY-MM-DD` of the last day it was used; empty until then. A day, not
    /// a time, so using a key writes the file at most once a day.
    #[serde(default)]
    last_used_day: String,
}

/// What the rider sees about one of their keys. Never the key itself.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct KeyPublic {
    pub id: String,
    pub label: String,
    pub created_at_unix: i64,
    pub last_used_day: String,
}

impl From<&StoredKey> for KeyPublic {
    fn from(key: &StoredKey) -> Self {
        Self { id: key.id.clone(), label: key.label.clone(), created_at_unix: key.created_at_unix, last_used_day: key.last_used_day.clone() }
    }
}

/// Who a presented key belongs to.
#[derive(Debug, Clone, PartialEq)]
pub struct KeyOwner {
    pub email: String,
    pub key_id: String,
    pub label: String,
}

#[derive(Debug, PartialEq)]
pub enum KeyError {
    TooMany,
    /// The change could not be written, so it was not made.
    NotSaved,
}

impl KeyError {
    pub fn status_and_message(&self) -> (&'static str, &'static str) {
        match self {
            Self::TooMany => ("409 Conflict", "You already have 5 developer keys. Revoke one first."),
            Self::NotSaved => ("500 Internal Server Error", "That couldn't be saved. Please try again."),
        }
    }
}

struct Bucket {
    tokens: f64,
    updated: Instant,
}

pub struct DevKeyStore {
    path: Option<PathBuf>,
    /// Keyed by the SHA-256 digest of the key.
    keys: RwLock<HashMap<String, StoredKey>>,
    /// Tool-call allowance per key id, in memory.
    calls: Mutex<HashMap<String, Bucket>>,
}

/// `accounts.json` -> `accounts.dev-keys.json`.
pub fn path_beside(accounts_path: &Path) -> PathBuf {
    accounts_path.with_extension("dev-keys.json")
}

fn digest(key: &str) -> String {
    hex::encode(Sha256::digest(key.as_bytes()))
}

fn now_unix() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|elapsed| elapsed.as_secs() as i64).unwrap_or(0)
}

fn random_hex(bytes: usize) -> String {
    let mut buffer = vec![0u8; bytes];
    rand::rngs::OsRng.fill_bytes(&mut buffer);
    hex::encode(buffer)
}

fn clean_label(label: &str) -> String {
    let cleaned = label.chars().filter(|character| !character.is_control()).take(MAX_LABEL_CHARS).collect::<String>().trim().to_owned();
    if cleaned.is_empty() { "Developer key".to_owned() } else { cleaned }
}

impl DevKeyStore {
    /// Loads the store. A missing file starts empty; a damaged one stops the
    /// server, since loading it as "no keys" would silently revoke every key
    /// and then overwrite the file.
    pub async fn load(path: PathBuf) -> Self {
        let keys = crate::secure_store::load_json_or_exit(&path, "the developer keys file");
        Self { path: Some(path), keys: RwLock::new(keys), calls: Mutex::new(HashMap::new()) }
    }

    /// A store that is never written to disk (tests).
    #[cfg(test)]
    pub fn in_memory() -> Self {
        Self { path: None, keys: RwLock::new(HashMap::new()), calls: Mutex::new(HashMap::new()) }
    }

    async fn persist(&self, keys: &HashMap<String, StoredKey>) -> Result<(), KeyError> {
        let Some(path) = &self.path else { return Ok(()) };
        let snapshot = serde_json::to_vec_pretty(keys).map_err(|_| KeyError::NotSaved)?;
        crate::secure_store::write_async(path, snapshot).await.map_err(|error| {
            tracing::error!(error = %error, "developer_keys_not_saved");
            KeyError::NotSaved
        })
    }

    /// Makes a key for the rider. The returned text is the only time the key
    /// itself exists outside the developer's hands.
    pub async fn create(&self, email: &str, label: &str) -> Result<(String, KeyPublic), KeyError> {
        let mut keys = self.keys.write().await;
        if keys.values().filter(|key| key.email == email).count() >= MAX_KEYS_PER_RIDER {
            return Err(KeyError::TooMany);
        }
        let key = format!("{KEY_PREFIX}{}", random_hex(32));
        let stored = StoredKey { id: random_hex(6), email: email.to_owned(), label: clean_label(label), created_at_unix: now_unix(), last_used_day: String::new() };
        let public = KeyPublic::from(&stored);
        let key_digest = digest(&key);
        keys.insert(key_digest.clone(), stored);
        if let Err(error) = self.persist(&keys).await {
            // Not saved: a key that would stop working at the next restart is not handed out.
            keys.remove(&key_digest);
            return Err(error);
        }
        Ok((key, public))
    }

    /// The rider's keys, oldest first.
    pub async fn list(&self, email: &str) -> Vec<KeyPublic> {
        let keys = self.keys.read().await;
        let mut listed: Vec<KeyPublic> = keys.values().filter(|key| key.email == email).map(KeyPublic::from).collect();
        listed.sort_by(|a, b| a.created_at_unix.cmp(&b.created_at_unix).then(a.id.cmp(&b.id)));
        listed
    }

    /// Revokes one of the rider's keys. `Ok(false)` when they have no such key.
    pub async fn revoke(&self, email: &str, id: &str) -> Result<bool, KeyError> {
        let mut keys = self.keys.write().await;
        let Some(key_digest) = keys.iter().find(|(_, key)| key.email == email && key.id == id).map(|(key_digest, _)| key_digest.clone()) else {
            return Ok(false);
        };
        let Some(removed) = keys.remove(&key_digest) else { return Ok(false) };
        if let Err(error) = self.persist(&keys).await {
            // Still in the file, so it would work again after a restart: don't claim it is gone.
            keys.insert(key_digest, removed);
            return Err(error);
        }
        Ok(true)
    }

    /// Revokes every key the rider has (after a password reset). Returns how many.
    pub async fn revoke_all(&self, email: &str) -> Result<usize, KeyError> {
        let mut keys = self.keys.write().await;
        let before = keys.clone();
        keys.retain(|_, key| key.email != email);
        let removed = before.len() - keys.len();
        if removed > 0 {
            if let Err(error) = self.persist(&keys).await {
                *keys = before;
                return Err(error);
            }
        }
        Ok(removed)
    }

    /// Who a presented key belongs to, if it is a live key.
    pub async fn authenticate(&self, key: &str) -> Option<KeyOwner> {
        if !key.starts_with(KEY_PREFIX) || key.len() > 128 {
            return None;
        }
        let key_digest = digest(key);
        let today = crate::garage::today();
        {
            let keys = self.keys.read().await;
            let stored = keys.get(&key_digest)?;
            if stored.last_used_day == today {
                return Some(KeyOwner { email: stored.email.clone(), key_id: stored.id.clone(), label: stored.label.clone() });
            }
        }
        // First use today: note the day. If that can't be saved the key still works.
        let mut keys = self.keys.write().await;
        let stored = keys.get_mut(&key_digest)?;
        stored.last_used_day = today;
        let owner = KeyOwner { email: stored.email.clone(), key_id: stored.id.clone(), label: stored.label.clone() };
        let _ = self.persist(&keys).await;
        Some(owner)
    }

    /// Whether this key may make one more tool call now.
    pub fn allow_call(&self, key_id: &str) -> bool {
        self.allow_call_at(key_id, Instant::now())
    }

    fn allow_call_at(&self, key_id: &str, now: Instant) -> bool {
        let mut calls = self.calls.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        if calls.len() > 10_000 {
            // Only buckets that would be full again are forgotten.
            calls.retain(|_, bucket| now.duration_since(bucket.updated).as_secs_f64() < CALL_BURST * CALL_SECONDS_PER_TOKEN);
        }
        let bucket = calls.entry(key_id.to_owned()).or_insert(Bucket { tokens: CALL_BURST, updated: now });
        let earned = now.duration_since(bucket.updated).as_secs_f64() / CALL_SECONDS_PER_TOKEN;
        bucket.tokens = (bucket.tokens + earned).min(CALL_BURST);
        bucket.updated = now;
        if bucket.tokens >= 1.0 {
            bucket.tokens -= 1.0;
            true
        } else {
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[tokio::test]
    async fn a_key_is_shown_once_and_only_its_digest_is_kept() {
        let store = DevKeyStore::in_memory();
        let (key, public) = store.create("rider@example.com", "  My agent  ").await.unwrap();
        assert!(key.starts_with(KEY_PREFIX));
        assert_eq!(key.len(), KEY_PREFIX.len() + 64);
        assert_eq!(public.label, "My agent");
        let stored = serde_json::to_string(&*store.keys.read().await).unwrap();
        assert!(!stored.contains(&key), "the key itself must not be stored");
        assert!(stored.contains(&digest(&key)));
        let owner = store.authenticate(&key).await.unwrap();
        assert_eq!(owner.email, "rider@example.com");
        assert_eq!(owner.key_id, public.id);
        assert_eq!(store.list("rider@example.com").await[0].last_used_day, crate::garage::today());
    }

    #[tokio::test]
    async fn wrong_and_revoked_keys_are_refused() {
        let store = DevKeyStore::in_memory();
        let (key, public) = store.create("rider@example.com", "one").await.unwrap();
        assert_eq!(store.authenticate("sfk_0000").await, None);
        assert_eq!(store.authenticate("").await, None);
        assert_eq!(store.authenticate(&key.replace("sfk_", "")).await, None);
        // Another rider can't revoke it.
        assert_eq!(store.revoke("other@example.com", &public.id).await, Ok(false));
        assert!(store.authenticate(&key).await.is_some());
        assert_eq!(store.revoke("rider@example.com", &public.id).await, Ok(true));
        assert_eq!(store.authenticate(&key).await, None);
        assert_eq!(store.revoke("rider@example.com", &public.id).await, Ok(false));
    }

    #[tokio::test]
    async fn a_rider_has_at_most_five_keys_and_sees_only_their_own() {
        let store = DevKeyStore::in_memory();
        for index in 0..MAX_KEYS_PER_RIDER {
            store.create("rider@example.com", &format!("key {index}")).await.unwrap();
        }
        assert_eq!(store.create("rider@example.com", "one more").await.unwrap_err(), KeyError::TooMany);
        let (other_key, _) = store.create("other@example.com", "theirs").await.unwrap();
        assert_eq!(store.list("rider@example.com").await.len(), MAX_KEYS_PER_RIDER);
        assert_eq!(store.list("other@example.com").await.len(), 1);
        assert_eq!(store.revoke_all("rider@example.com").await, Ok(MAX_KEYS_PER_RIDER));
        assert!(store.list("rider@example.com").await.is_empty());
        assert!(store.authenticate(&other_key).await.is_some(), "another rider's key is untouched");
    }

    #[tokio::test]
    async fn keys_survive_a_restart_and_the_file_never_holds_one() {
        let path = std::env::temp_dir().join(format!("cloud_surf_dev_keys_test_{}.json", random_hex(6)));
        let key = {
            let store = DevKeyStore::load(path.clone()).await;
            store.create("rider@example.com", "agent").await.unwrap().0
        };
        let on_disk = String::from_utf8_lossy(&std::fs::read(&path).unwrap()).into_owned();
        assert!(!on_disk.contains(&key));
        let store = DevKeyStore::load(path.clone()).await;
        assert_eq!(store.authenticate(&key).await.unwrap().email, "rider@example.com");
        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_file(path.with_extension("json.bak"));
    }

    #[test]
    fn each_key_gets_thirty_calls_then_one_every_two_seconds() {
        let store = DevKeyStore::in_memory();
        let start = Instant::now();
        for _ in 0..30 {
            assert!(store.allow_call_at("a", start));
        }
        assert!(!store.allow_call_at("a", start));
        assert!(store.allow_call_at("b", start), "another key has its own allowance");
        assert!(!store.allow_call_at("a", start + Duration::from_secs(1)));
        assert!(store.allow_call_at("a", start + Duration::from_secs(3)));
    }
}
