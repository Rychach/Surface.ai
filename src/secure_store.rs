//! Every file of rider data goes through here: accounts, sessions, reset
//! codes, memory, garage, rides and the community board.
//!
//! **Encryption.** With a key in `SURFACE_DATA_KEY` (32 random bytes,
//! base64), files are encrypted with XChaCha20-Poly1305 and a fresh random
//! nonce on every write. A file starts with `MAGIC` so encrypted and plain
//! files can be told apart: plain files written before encryption was turned
//! on are still read, and become encrypted the next time they are written.
//!
//! **Writing.** Always a temporary file created owner-only (0600), synced,
//! then renamed over the real one, so a crash never leaves half a file and
//! the data is never briefly readable by other users. The previous version
//! is kept beside it as `<name>.bak`.
//!
//! **Failing closed.** A file that can't be decrypted or parsed is never
//! treated as "empty": `load_json_or_exit` stops the server instead, because
//! starting empty would overwrite every rider's data on the next save. With
//! `HUD_REQUIRE_DATA_KEY=true` (set in production) the server also refuses
//! to run without a key.
//!
//! Losing the key means losing the data. Keep a copy outside the server.

use base64::Engine;
use chacha20poly1305::aead::{Aead, KeyInit};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};
use rand::RngCore;
use serde::de::DeserializeOwned;
use std::fmt;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

/// First bytes of an encrypted file.
pub const MAGIC: &[u8] = b"SURFENC1\n";
const NONCE_BYTES: usize = 24;
const KEY_BYTES: usize = 32;

#[derive(Clone)]
pub struct DataKey([u8; KEY_BYTES]);

impl DataKey {
    /// A key from its base64 form (standard or URL-safe, padded or not).
    pub fn from_base64(text: &str) -> Result<Self, StoreError> {
        let text = text.trim();
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(text)
            .or_else(|_| base64::engine::general_purpose::STANDARD_NO_PAD.decode(text))
            .or_else(|_| base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(text.trim_end_matches('=')))
            .map_err(|_| StoreError::BadKey)?;
        let key: [u8; KEY_BYTES] = bytes.try_into().map_err(|_| StoreError::BadKey)?;
        Ok(Self(key))
    }

    #[cfg(test)]
    fn random() -> Self {
        let mut key = [0u8; KEY_BYTES];
        rand::rngs::OsRng.fill_bytes(&mut key);
        Self(key)
    }
}

#[derive(Debug)]
pub enum StoreError {
    /// `SURFACE_DATA_KEY` is not 32 bytes of base64.
    BadKey,
    /// The file is encrypted and no key is configured.
    KeyMissing,
    /// A key is required here (`HUD_REQUIRE_DATA_KEY`) and none is configured.
    KeyRequired,
    /// Wrong key, or the file was damaged or tampered with.
    Undecryptable,
    /// The contents aren't the JSON this store expects.
    Unreadable(String),
    Io(std::io::Error),
}

impl fmt::Display for StoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            StoreError::BadKey => write!(f, "SURFACE_DATA_KEY must be 32 random bytes in base64"),
            StoreError::KeyMissing => write!(f, "the file is encrypted but SURFACE_DATA_KEY is not set"),
            StoreError::KeyRequired => write!(f, "HUD_REQUIRE_DATA_KEY is on but SURFACE_DATA_KEY is not set"),
            StoreError::Undecryptable => write!(f, "the file can't be decrypted: wrong SURFACE_DATA_KEY, or the file is damaged"),
            StoreError::Unreadable(why) => write!(f, "the file's contents can't be read: {why}"),
            StoreError::Io(error) => write!(f, "{error}"),
        }
    }
}

impl std::error::Error for StoreError {}

fn env_flag(name: &str) -> bool {
    matches!(std::env::var(name).unwrap_or_default().trim().to_lowercase().as_str(), "1" | "true" | "yes" | "on")
}

/// The configured key, read from the environment once.
fn configured() -> &'static Result<Option<DataKey>, StoreError> {
    static KEY: OnceLock<Result<Option<DataKey>, StoreError>> = OnceLock::new();
    KEY.get_or_init(|| match std::env::var("SURFACE_DATA_KEY") {
        Ok(text) if !text.trim().is_empty() => DataKey::from_base64(&text).map(Some),
        _ if env_flag("HUD_REQUIRE_DATA_KEY") => Err(StoreError::KeyRequired),
        _ => Ok(None),
    })
}

fn key() -> Result<Option<&'static DataKey>, StoreError> {
    match configured() {
        Ok(key) => Ok(key.as_ref()),
        Err(StoreError::BadKey) => Err(StoreError::BadKey),
        Err(_) => Err(StoreError::KeyRequired),
    }
}

/// Checks the key configuration at startup. `Ok(true)` when data will be encrypted.
pub fn check() -> Result<bool, StoreError> {
    key().map(|key| key.is_some())
}

fn seal(key: &DataKey, plaintext: &[u8]) -> Vec<u8> {
    let mut nonce = [0u8; NONCE_BYTES];
    rand::rngs::OsRng.fill_bytes(&mut nonce);
    let cipher = XChaCha20Poly1305::new((&key.0).into());
    // Encryption only fails for absurd lengths; these are small JSON files.
    let sealed = cipher.encrypt(XNonce::from_slice(&nonce), plaintext).expect("encrypt");
    let mut out = Vec::with_capacity(MAGIC.len() + NONCE_BYTES + sealed.len());
    out.extend_from_slice(MAGIC);
    out.extend_from_slice(&nonce);
    out.extend_from_slice(&sealed);
    out
}

/// The plaintext of a stored file: decrypted when it carries `MAGIC`,
/// otherwise returned as it is (a file from before encryption).
fn open(key: Option<&DataKey>, stored: &[u8]) -> Result<Vec<u8>, StoreError> {
    let Some(rest) = stored.strip_prefix(MAGIC) else { return Ok(stored.to_vec()) };
    let key = key.ok_or(StoreError::KeyMissing)?;
    if rest.len() < NONCE_BYTES {
        return Err(StoreError::Undecryptable);
    }
    let (nonce, sealed) = rest.split_at(NONCE_BYTES);
    XChaCha20Poly1305::new((&key.0).into()).decrypt(XNonce::from_slice(nonce), sealed).map_err(|_| StoreError::Undecryptable)
}

fn sibling(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.file_name().map(|name| name.to_os_string()).unwrap_or_default();
    name.push(suffix);
    path.with_file_name(name)
}

fn create_private(path: &Path) -> std::io::Result<std::fs::File> {
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let file = options.open(path)?;
    // `mode` only applies to a new file; make sure a leftover one is private too.
    #[cfg(unix)]
    {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        file.set_permissions(std::fs::Permissions::from_mode(0o600))?;
        // Support commands run as root over SSH while the server runs as its
        // own user: give the file to whoever owns the data directory. A no-op
        // (or a harmless refusal) when already running as that user.
        if let Some(owner) = path.parent().and_then(|dir| std::fs::metadata(dir).ok()) {
            let _ = std::os::unix::fs::chown(path, Some(owner.uid()), Some(owner.gid()));
        }
    }
    Ok(file)
}

/// One lock per data file. Saves of the same file run one at a time, so two
/// overlapping saves can never interleave their bytes into one file.
fn file_lock(path: &Path) -> std::sync::Arc<std::sync::Mutex<()>> {
    static LOCKS: OnceLock<std::sync::Mutex<std::collections::HashMap<PathBuf, std::sync::Arc<std::sync::Mutex<()>>>>> = OnceLock::new();
    let mut locks = LOCKS.get_or_init(Default::default).lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    std::sync::Arc::clone(locks.entry(path.to_owned()).or_default())
}

/// Makes a rename durable: until its directory is synced, a crash can undo it.
fn sync_directory(path: &Path) {
    #[cfg(unix)]
    if let Some(parent) = path.parent().filter(|parent| !parent.as_os_str().is_empty()) {
        if let Ok(directory) = std::fs::File::open(parent) {
            let _ = directory.sync_all();
        }
    }
}

fn write_with(key: Option<&DataKey>, path: &Path, plaintext: &[u8]) -> std::io::Result<()> {
    if let Some(parent) = path.parent().filter(|parent| !parent.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent)?;
    }
    let lock = file_lock(path);
    let _one_writer = lock.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let stored = match key {
        Some(key) => seal(key, plaintext),
        None => plaintext.to_vec(),
    };
    // A name of its own, so even writers in different processes (the server
    // and a support command) never share a temporary file.
    let mut unique = [0u8; 6];
    rand::rngs::OsRng.fill_bytes(&mut unique);
    let temporary = sibling(path, &format!(".{}.tmp", unique.iter().map(|byte| format!("{byte:02x}")).collect::<String>()));
    let mut file = create_private(&temporary)?;
    file.write_all(&stored)?;
    file.sync_all()?;
    drop(file);
    // Keep the version being replaced. Copied through a private file so the
    // backup is never readable by others either.
    if let Ok(previous) = std::fs::read(path) {
        // A plain file from before encryption must not live on as a plain backup.
        let previous = match key {
            Some(key) if !previous.starts_with(MAGIC) => seal(key, &previous),
            _ => previous,
        };
        let backup = sibling(path, ".bak");
        if let Ok(mut file) = create_private(&backup) {
            let _ = file.write_all(&previous);
        }
    }
    if let Err(error) = std::fs::rename(&temporary, path) {
        let _ = std::fs::remove_file(&temporary);
        return Err(error);
    }
    sync_directory(path);
    Ok(())
}

fn read_with(key: Option<&DataKey>, path: &Path) -> Result<Option<Vec<u8>>, StoreError> {
    match std::fs::read(path) {
        Ok(stored) => open(key, &stored).map(Some),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(StoreError::Io(error)),
    }
}

/// Reads a data file. `Ok(None)` when it doesn't exist yet.
pub fn read(path: &Path) -> Result<Option<Vec<u8>>, StoreError> {
    read_with(key()?, path)
}

/// Writes a data file: encrypted when a key is configured, always owner-only,
/// atomic, with the previous version kept as `.bak`.
pub fn write(path: &Path, plaintext: &[u8]) -> std::io::Result<()> {
    let key = key().map_err(|error| std::io::Error::other(error.to_string()))?;
    write_with(key, path, plaintext)
}

/// Encrypts a data file that was written before encryption was turned on,
/// so nothing waits in plain form for its next change. Does nothing when no
/// key is set, the file is missing, or it is already encrypted.
pub fn encrypt_existing(path: &Path) -> Result<bool, StoreError> {
    let Some(key) = key()? else { return Ok(false) };
    match std::fs::read(path) {
        Ok(stored) if !stored.starts_with(MAGIC) => write_with(Some(key), path, &stored).map(|()| true).map_err(StoreError::Io),
        Ok(_) => Ok(false),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(StoreError::Io(error)),
    }
}

/// `write` for async callers. These files are a few kilobytes, so the
/// blocking pool handles them without holding up the server.
pub async fn write_async(path: &Path, plaintext: Vec<u8>) -> std::io::Result<()> {
    let path = path.to_owned();
    tokio::task::spawn_blocking(move || write(&path, &plaintext)).await.unwrap_or_else(|error| Err(std::io::Error::other(error.to_string())))
}

fn parse<T: DeserializeOwned + Default>(bytes: Option<Vec<u8>>) -> Result<T, StoreError> {
    match bytes {
        None => Ok(T::default()),
        // A file that exists but is empty was never written properly.
        Some(bytes) if bytes.iter().all(u8::is_ascii_whitespace) => Err(StoreError::Unreadable("the file is empty".to_owned())),
        Some(bytes) => serde_json::from_slice(&bytes).map_err(|error| StoreError::Unreadable(error.to_string())),
    }
}

/// Loads a JSON store. A missing file is an empty store; anything else that
/// goes wrong is an error, never an empty store.
pub fn load_json<T: DeserializeOwned + Default>(path: &Path) -> Result<T, StoreError> {
    parse(read(path)?)
}

/// `load_json`, stopping the server when the file can't be trusted. Starting
/// with an empty store would overwrite the real data on the next save.
pub fn load_json_or_exit<T: DeserializeOwned + Default>(path: &Path, what: &str) -> T {
    load_json(path).unwrap_or_else(|error| {
        eprintln!("Refusing to start: {what} at {} could not be loaded ({error}).", path.display());
        eprintln!("Nothing was changed. Fix the key or restore the file (a previous version is kept beside it as .bak), then start again.");
        std::process::exit(78)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("surface-store-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir.join("riders.json")
    }

    fn done(path: &Path) {
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn an_encrypted_file_reads_back_and_holds_no_plaintext() {
        let (key, path) = (DataKey::random(), scratch("roundtrip"));
        write_with(Some(&key), &path, br#"{"rider@example.com":"secret seed"}"#).unwrap();
        let stored = std::fs::read(&path).unwrap();
        assert!(stored.starts_with(MAGIC));
        assert!(!String::from_utf8_lossy(&stored).contains("rider@example.com"));
        assert_eq!(read_with(Some(&key), &path).unwrap().unwrap(), br#"{"rider@example.com":"secret seed"}"#);
        // Each write uses a new nonce, so the same data never encrypts the same way twice.
        write_with(Some(&key), &path, br#"{"rider@example.com":"secret seed"}"#).unwrap();
        assert_ne!(std::fs::read(&path).unwrap(), stored);
        done(&path);
    }

    #[test]
    fn the_wrong_key_a_missing_key_and_tampering_are_all_refused() {
        let (key, path) = (DataKey::random(), scratch("refuse"));
        write_with(Some(&key), &path, b"{}").unwrap();
        assert!(matches!(read_with(Some(&DataKey::random()), &path), Err(StoreError::Undecryptable)));
        assert!(matches!(read_with(None, &path), Err(StoreError::KeyMissing)));
        let mut stored = std::fs::read(&path).unwrap();
        let last = stored.len() - 1;
        stored[last] ^= 1;
        std::fs::write(&path, &stored).unwrap();
        assert!(matches!(read_with(Some(&key), &path), Err(StoreError::Undecryptable)));
        std::fs::write(&path, MAGIC).unwrap();
        assert!(matches!(read_with(Some(&key), &path), Err(StoreError::Undecryptable)));
        done(&path);
    }

    #[test]
    fn a_plain_file_from_before_encryption_is_read_then_encrypted_on_the_next_write() {
        let (key, path) = (DataKey::random(), scratch("migrate"));
        std::fs::write(&path, br#"{"a":1}"#).unwrap();
        let plain = read_with(Some(&key), &path).unwrap().unwrap();
        assert_eq!(plain, br#"{"a":1}"#);
        write_with(Some(&key), &path, &plain).unwrap();
        assert!(std::fs::read(&path).unwrap().starts_with(MAGIC));
        // The replaced version is kept, and it is encrypted too: the plain
        // text must not survive anywhere on disk.
        let backup = std::fs::read(sibling(&path, ".bak")).unwrap();
        assert!(backup.starts_with(MAGIC));
        assert_eq!(open(Some(&key), &backup).unwrap(), br#"{"a":1}"#);
        done(&path);
    }

    #[cfg(unix)]
    #[test]
    fn files_and_their_backups_are_owner_only() {
        use std::os::unix::fs::PermissionsExt;
        let path = scratch("modes");
        // A leftover world-readable file, as accounts.json used to be.
        std::fs::write(&path, b"{}").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        write_with(None, &path, br#"{"b":2}"#).unwrap();
        for file in [path.clone(), sibling(&path, ".bak")] {
            assert_eq!(std::fs::metadata(&file).unwrap().permissions().mode() & 0o777, 0o600, "{}", file.display());
        }
        let leftovers = std::fs::read_dir(path.parent().unwrap()).unwrap().filter_map(Result::ok).filter(|entry| entry.file_name().to_string_lossy().ends_with(".tmp")).count();
        assert_eq!(leftovers, 0, "no temporary files are left behind");
        done(&path);
    }

    #[test]
    fn overlapping_saves_never_produce_a_mixed_file() {
        let (key, path) = (DataKey::random(), scratch("concurrent"));
        // Sixteen writers, each saving a different large document many times.
        let writers: Vec<_> = (0..16u8)
            .map(|n| {
                let (key, path) = (key.clone(), path.clone());
                std::thread::spawn(move || {
                    let document = vec![b'a' + n; 200_000];
                    for _ in 0..12 {
                        write_with(Some(&key), &path, &document).unwrap();
                    }
                })
            })
            .collect();
        for writer in writers {
            writer.join().unwrap();
        }
        // Whatever was saved last, the file is one whole document from one writer.
        let saved = read_with(Some(&key), &path).unwrap().unwrap();
        assert_eq!(saved.len(), 200_000);
        assert!(saved.iter().all(|byte| *byte == saved[0]), "the file mixes bytes from different saves");
        let backup = open(Some(&key), &std::fs::read(sibling(&path, ".bak")).unwrap()).unwrap();
        assert!(backup.iter().all(|byte| *byte == backup[0]), "the backup is whole too");
        done(&path);
    }

    #[test]
    fn a_missing_file_is_an_empty_store_but_a_damaged_one_is_an_error() {
        let path = scratch("load");
        let empty: HashMap<String, u32> = parse(read_with(None, &path).unwrap()).unwrap();
        assert!(empty.is_empty());
        std::fs::write(&path, br#"{"a": 1"#).unwrap();
        assert!(matches!(parse::<HashMap<String, u32>>(read_with(None, &path).unwrap()), Err(StoreError::Unreadable(_))));
        std::fs::write(&path, b"").unwrap();
        assert!(matches!(parse::<HashMap<String, u32>>(read_with(None, &path).unwrap()), Err(StoreError::Unreadable(_))), "a truncated file is not an empty store");
        std::fs::write(&path, br#"{"a": 1}"#).unwrap();
        assert_eq!(parse::<HashMap<String, u32>>(read_with(None, &path).unwrap()).unwrap()["a"], 1);
        done(&path);
    }

    #[test]
    fn keys_must_be_32_bytes_of_base64() {
        let good = base64::engine::general_purpose::STANDARD.encode([7u8; 32]);
        assert!(DataKey::from_base64(&format!("  {good}\n")).is_ok());
        assert!(DataKey::from_base64(&base64::engine::general_purpose::URL_SAFE_NO_PAD.encode([7u8; 32])).is_ok());
        assert!(matches!(DataKey::from_base64("too-short"), Err(StoreError::BadKey)));
        assert!(matches!(DataKey::from_base64(&base64::engine::general_purpose::STANDARD.encode([7u8; 16])), Err(StoreError::BadKey)));
    }
}
