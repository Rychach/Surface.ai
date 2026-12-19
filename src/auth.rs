//! Secure rider account registration and sign-in, with optional
//! Two-Factor Authentication (2FA) on every login.
#![allow(dead_code)]
//!
//! Security properties this module provides:
//! - Passwords are never stored or logged in plain text. Each password is
//!   hashed with Argon2id using a unique random salt per account
//!   (`argon2::password_hash`, OWASP's recommended password hash).
//! - Email addresses are normalized (trimmed, lowercased) before being used
//!   as the account key.
//! - Accounts can enroll in TOTP-based MFA (RFC 6238, compatible with
//!   Google Authenticator, Authy, 1Password, etc.) immediately after
//!   registering. **MFA enforcement is currently DISABLED by default** via
//!   the `HUD_MFA_REQUIRED` environment variable (set it to `true` or `1`
//!   to require a real 6-digit code again). This was turned off
//!   temporarily at the project owner's request; re-enable it before any
//!   real users rely on this server, since with it off a password alone is
//!   enough to sign in.
//! - **Every** login is two steps: password, then a 6-digit TOTP code (or a
//!   one-time recovery code) when `HUD_MFA_REQUIRED` is enabled. A session
//!   token is issued only after both steps succeed in that case; when MFA
//!   enforcement is off, the second step still exists but accepts any code.
//! - Session tokens are 256 bits of CSPRNG randomness (`rand::rngs::OsRng`),
//!   returned to the client once and stored server-side only as a SHA-256
//!   digest.
//! - Repeated failed password *or* MFA attempts share one lockout counter
//!   per account, with an increasing lockout window, to slow down brute
//!   force against either factor.
//! - Ten one-time recovery codes are issued when MFA enrollment completes,
//!   stored server-side only as SHA-256 digests, each usable exactly once,
//!   so a rider who loses their authenticator device is not permanently
//!   locked out.
//! - Account state is persisted to disk so registrations survive a server
//!   restart. The TOTP seed is stored alongside the password hash; treat
//!   the accounts file as sensitive and encrypt the volume/disk it lives on
//!   in production.

use argon2::{
    password_hash::{rand_core::OsRng as PasswordHashOsRng, PasswordHash, PasswordHasher, PasswordVerifier, SaltString},
    Argon2,
};
use rand::{Rng, RngCore};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};
use tokio::sync::RwLock;
use totp_rs::{Algorithm, Secret, TOTP};

const MIN_PASSWORD_LEN: usize = 12;
const MAX_FAILED_ATTEMPTS: u32 = 5;
const LOCKOUT_SECONDS: i64 = 60;
const SESSION_TOKEN_BYTES: usize = 32;
const PENDING_TOKEN_BYTES: usize = 32;
const PENDING_CHALLENGE_TTL_SECONDS: i64 = 300;
/// How long a sign-in is remembered on a device before the rider signs in again.
const SESSION_TTL_SECONDS: i64 = 30 * 24 * 60 * 60;
const MAX_PENDING_ATTEMPTS: u32 = 5;
const RECOVERY_CODE_COUNT: usize = 10;
const TOTP_ISSUER: &str = "Surface";
/// How long a support reset code (issued with `cloud_surf reset-code`) works.
const SUPPORT_RESET_CODE_TTL_SECONDS: i64 = 30 * 60;

#[derive(Debug, Clone, Serialize, Deserialize)]
struct StoredAccount {
    name: String,
    email: String,
    password_hash: String,
    totp_secret_base32: String,
    mfa_confirmed: bool,
    /// True once the rider has proved, with a real code, that their
    /// authenticator app is set up. Accounts created while 2FA enforcement
    /// was off may be `mfa_confirmed` without this; they set it up at their
    /// next sign-in instead of being locked out.
    #[serde(default)]
    totp_verified: bool,
    #[serde(default)]
    recovery_code_hashes: Vec<String>,
    created_at_unix: i64,
    #[serde(default)]
    failed_attempts: u32,
    #[serde(default)]
    locked_until_unix: i64,
}

/// A one-time code support issued for a rider who lost both their password
/// and their authenticator (`cloud_surf reset-code <email>`). Only its hash
/// is stored, in `<accounts>.reset-codes.json`, keyed by email.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct SupportResetCode {
    code_hash: String,
    expires_at_unix: i64,
}

/// "Forgot password": email, a second-factor code and the new password.
#[derive(Deserialize)]
pub struct ResetPasswordRequest {
    pub email: String,
    pub code: String,
    pub new_password: String,
}

#[derive(Debug, Serialize)]
pub struct ResetPasswordResponse {
    /// A new session, so the rider is signed in straight away. Absent when
    /// the authenticator must be set up again first (support code resets).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub token: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub account: Option<AccountPublic>,
    /// Sign in with the new password and set up the authenticator again.
    pub setup_required: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PendingPurpose {
    Enrollment,
    Login,
}

struct PendingChallenge {
    email: String,
    purpose: PendingPurpose,
    expires_at_unix: i64,
    attempts: u32,
}

#[derive(Debug, Clone, Serialize)]
pub struct AccountPublic {
    pub name: String,
    pub email: String,
}

#[derive(Debug)]
pub enum AuthError {
    InvalidEmail,
    WeakPassword,
    EmailAlreadyRegistered,
    InvalidCredentials,
    MfaNotConfirmed,
    InvalidOrExpiredChallenge,
    InvalidCode,
    /// A step that needs an authenticator code, on an account without one.
    SecondFactorNotSetUp,
    ResetRejected,
    AccountLocked { retry_after_seconds: i64 },
    Storage(String),
}

impl AuthError {
    pub fn status_and_message(&self) -> (&'static str, String) {
        match self {
            AuthError::InvalidEmail => ("400 Bad Request", "Enter a valid email address.".to_owned()),
            AuthError::WeakPassword => (
                "400 Bad Request",
                format!("Use a password with at least {MIN_PASSWORD_LEN} characters, including a letter and a number."),
            ),
            AuthError::EmailAlreadyRegistered => ("409 Conflict", "An account with that email already exists.".to_owned()),
            AuthError::InvalidCredentials => ("401 Unauthorized", "The email or password is incorrect.".to_owned()),
            AuthError::MfaNotConfirmed => (
                "403 Forbidden",
                "This account has not finished two-factor setup. Register again to restart setup.".to_owned(),
            ),
            AuthError::InvalidOrExpiredChallenge => (
                "401 Unauthorized",
                "This verification session has expired. Start again.".to_owned(),
            ),
            AuthError::InvalidCode => ("401 Unauthorized", "That code is incorrect.".to_owned()),
            AuthError::SecondFactorNotSetUp => (
                "403 Forbidden",
                "Set up two-factor sign-in first: sign out, sign in again and follow the authenticator setup. Then you can download your data.".to_owned(),
            ),
            AuthError::ResetRejected => (
                "401 Unauthorized",
                "That email and code don't match. Use the 6-digit code from your authenticator app or one of your recovery codes.".to_owned(),
            ),
            AuthError::AccountLocked { retry_after_seconds } => (
                "423 Locked",
                format!("Too many failed attempts. Try again in {retry_after_seconds} seconds."),
            ),
            // The detail (a file path, an I/O error) stays in the server log.
            AuthError::Storage(message) => {
                tracing::error!(error = %message, "auth_storage_error");
                ("500 Internal Server Error", "Something went wrong on our side. Please try again.".to_owned())
            }
        }
    }
}

#[derive(Deserialize)]
pub struct RegisterRequest {
    pub name: String,
    pub email: String,
    pub password: String,
}

#[derive(Serialize)]
pub struct RegisterResponse {
    pub pending_token: String,
    pub totp_secret: String,
    pub totp_uri: String,
    pub account: AccountPublic,
    /// Whether the client actually needs to collect and submit a real
    /// 6-digit code for the steps that follow. Mirrors `HUD_MFA_REQUIRED`.
    pub mfa_required: bool,
}

#[derive(Deserialize)]
pub struct ConfirmEnrollmentRequest {
    pub pending_token: String,
    pub code: String,
}

#[derive(Serialize)]
pub struct EnrollmentCompleteResponse {
    pub token: String,
    pub account: AccountPublic,
    pub recovery_codes: Vec<String>,
}

#[derive(Deserialize)]
pub struct LoginRequest {
    pub email: String,
    pub password: String,
}

#[derive(Serialize)]
pub struct LoginChallengeResponse {
    pub pending_token: String,
    pub mfa_required: bool,
    /// The rider has never set up their authenticator: show `totp_secret` /
    /// `totp_uri` and ask for the first code instead of an existing one.
    pub setup_required: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub totp_secret: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub totp_uri: Option<String>,
}

/// A remembered sign-in: whose it is and when it lapses. Stored under a
/// SHA-256 digest of the token; the token itself is never stored.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct StoredSession {
    email: String,
    expires_at_unix: i64,
}

#[derive(Deserialize)]
pub struct VerifyMfaRequest {
    pub pending_token: String,
    pub code: String,
}

#[derive(Serialize)]
pub struct AuthResponse {
    pub token: String,
    pub account: AccountPublic,
}

pub struct AccountStore {
    accounts: RwLock<HashMap<String, StoredAccount>>,
    /// Maps a SHA-256 digest of a session token to the account it
    /// authenticates and when it lapses. Raw tokens are never stored. Saved
    /// next to the accounts file so restarts and deploys don't sign riders out.
    sessions: RwLock<HashMap<String, StoredSession>>,
    /// Short-lived challenges for the second step of enrollment or login.
    /// Keyed by a SHA-256 digest of the pending token.
    pending: RwLock<HashMap<String, PendingChallenge>>,
    storage_path: PathBuf,
    /// Read once at startup from `HUD_MFA_REQUIRED`. Defaults to `false`
    /// (MFA disabled) — see the module-level doc comment for why, and how
    /// to turn it back on.
    mfa_required: bool,
}

impl AccountStore {
    pub async fn load(storage_path: PathBuf) -> Self {
        let mfa_required = std::env::var("HUD_MFA_REQUIRED")
            .map(|value| matches!(value.trim(), "1" | "true" | "TRUE" | "True"))
            .unwrap_or(false);
        if !mfa_required {
            tracing::warn!("HUD_MFA_REQUIRED is not set: two-factor codes are NOT being enforced. Set HUD_MFA_REQUIRED=true to re-enable.");
        }
        Self::load_with_mfa_required(storage_path, mfa_required).await
    }

    /// Same as [`Self::load`] but with an explicit MFA-enforcement flag
    /// instead of reading it from the environment. Exists so tests can
    /// deterministically exercise both policies without racing on a
    /// process-wide environment variable across parallel test threads.
    pub async fn load_with_mfa_required(storage_path: PathBuf, mfa_required: bool) -> Self {
        // A damaged or undecryptable accounts file stops the server: loading
        // it as "no accounts" would erase every rider on the next save.
        let accounts: HashMap<String, StoredAccount> = crate::secure_store::load_json_or_exit(&storage_path, "the accounts file");
        let now = now_unix();
        // Remembered sign-ins are replaceable: if they can't be read, riders
        // sign in again.
        let sessions: HashMap<String, StoredSession> = crate::secure_store::load_json::<HashMap<String, StoredSession>>(&sessions_path(&storage_path))
            .unwrap_or_else(|error| {
                eprintln!("Remembered sign-ins could not be loaded ({error}); riders will sign in again.");
                HashMap::new()
            })
            .into_iter()
            .filter(|(_, session)| session.expires_at_unix > now)
            .collect();
        Self {
            accounts: RwLock::new(accounts),
            sessions: RwLock::new(sessions),
            pending: RwLock::new(HashMap::new()),
            storage_path,
            mfa_required,
        }
    }

    /// Step 1 of registration: create the account and a pending TOTP
    /// enrollment challenge. No session token is issued yet.
    pub async fn register(&self, request: RegisterRequest) -> Result<RegisterResponse, AuthError> {
        let email = normalize_email(&request.email).ok_or(AuthError::InvalidEmail)?;
        validate_password_strength(&request.password)?;

        let mut accounts = self.accounts.write().await;
        if let Some(existing) = accounts.get(&email) {
            if existing.mfa_confirmed {
                return Err(AuthError::EmailAlreadyRegistered);
            }
            // An incomplete enrollment exists; let the rider restart setup
            // rather than being stuck forever if they abandoned it.
        }

        let password_hash = hash_password(&request.password);
        let name = request.name.trim().to_owned();
        let name = if name.is_empty() { "Rider".to_owned() } else { name };

        let secret = Secret::generate_secret();
        let totp_secret_base32 = match secret.to_encoded() {
            Secret::Encoded(value) => value,
            Secret::Raw(_) => unreachable!("to_encoded always returns Secret::Encoded"),
        };
        let totp = build_totp(&totp_secret_base32, &email).map_err(|error| AuthError::Storage(error.to_string()))?;
        let totp_uri = totp.get_url();

        let stored = StoredAccount {
            name: name.clone(),
            email: email.clone(),
            password_hash,
            totp_secret_base32: totp_secret_base32.clone(),
            mfa_confirmed: false,
            totp_verified: false,
            recovery_code_hashes: Vec::new(),
            created_at_unix: now_unix(),
            failed_attempts: 0,
            locked_until_unix: 0,
        };
        accounts.insert(email.clone(), stored);
        self.persist(&accounts).await?;
        drop(accounts);

        let pending_token = self.create_pending(email.clone(), PendingPurpose::Enrollment).await;

        Ok(RegisterResponse {
            pending_token,
            totp_secret: totp_secret_base32,
            totp_uri,
            account: AccountPublic { name, email },
            mfa_required: self.mfa_required,
        })
    }

    /// Step 2 of registration: confirm the rider's authenticator app is set
    /// up correctly, activate the account, and issue recovery codes and a
    /// session token.
    pub async fn confirm_enrollment(&self, request: ConfirmEnrollmentRequest) -> Result<EnrollmentCompleteResponse, AuthError> {
        let email = self.consume_pending(&request.pending_token, PendingPurpose::Enrollment).await?;

        let mut accounts = self.accounts.write().await;
        let account = accounts.get_mut(&email).ok_or(AuthError::InvalidOrExpiredChallenge)?;

        // When HUD_MFA_REQUIRED is off, any code (including an empty one
        // the client never actually asked the user for) completes setup.
        let totp = build_totp(&account.totp_secret_base32, &email).map_err(|error| AuthError::Storage(error.to_string()))?;
        let code_ok = totp.check_current(request.code.trim()).unwrap_or(false);
        if self.mfa_required && !code_ok {
            return Err(AuthError::InvalidCode);
        }
        // Only a real code proves the authenticator app is set up.
        account.totp_verified = code_ok;

        let recovery_codes = generate_recovery_codes();
        account.recovery_code_hashes = recovery_codes.iter().map(|code| sha256_hex(code)).collect();
        account.mfa_confirmed = true;
        account.failed_attempts = 0;
        account.locked_until_unix = 0;
        let name = account.name.clone();
        self.persist(&accounts).await?;
        drop(accounts);

        let token = self.issue_session(&email).await;
        Ok(EnrollmentCompleteResponse {
            token,
            account: AccountPublic { name, email },
            recovery_codes,
        })
    }

    /// Step 1 of login: verify the password. On success, issues a pending
    /// challenge for step 2 (TOTP code) instead of a session token.
    pub async fn login(&self, request: LoginRequest) -> Result<LoginChallengeResponse, AuthError> {
        let email = normalize_email(&request.email).ok_or(AuthError::InvalidCredentials)?;

        let mut accounts = self.accounts.write().await;
        let Some(account) = accounts.get_mut(&email) else {
            // Do not reveal whether the email exists: spend the same time a
            // real password check takes, then give the same answer.
            drop(accounts);
            verify_password(&request.password, dummy_password_hash());
            return Err(AuthError::InvalidCredentials);
        };

        let now = now_unix();
        if account.locked_until_unix > now {
            return Err(AuthError::AccountLocked { retry_after_seconds: account.locked_until_unix - now });
        }

        if !verify_password(&request.password, &account.password_hash) {
            self.register_failure(account, now);
            let locked_until = account.locked_until_unix;
            self.persist(&accounts).await?;
            if locked_until > now {
                return Err(AuthError::AccountLocked { retry_after_seconds: locked_until - now });
            }
            return Err(AuthError::InvalidCredentials);
        }

        if !account.mfa_confirmed {
            return Err(AuthError::MfaNotConfirmed);
        }

        // Riders who never set up an authenticator (accounts made while 2FA
        // was off) set it up now rather than being asked for a code they
        // can't produce.
        let setup_required = self.mfa_required && !account.totp_verified;
        let (totp_secret, totp_uri) = if setup_required {
            let totp = build_totp(&account.totp_secret_base32, &email).map_err(|error| AuthError::Storage(error.to_string()))?;
            (Some(account.totp_secret_base32.clone()), Some(totp.get_url()))
        } else {
            (None, None)
        };
        drop(accounts);
        let pending_token = self.create_pending(email, PendingPurpose::Login).await;
        Ok(LoginChallengeResponse { pending_token, mfa_required: self.mfa_required, setup_required, totp_secret, totp_uri })
    }

    /// Step 2 of login: verify the rider's 6-digit TOTP code, or a one-time
    /// recovery code, and issue the real session token.
    pub async fn verify_login_mfa(&self, request: VerifyMfaRequest) -> Result<AuthResponse, AuthError> {
        let email = self.peek_pending(&request.pending_token, PendingPurpose::Login).await?;

        let mut accounts = self.accounts.write().await;
        let account = accounts.get_mut(&email).ok_or(AuthError::InvalidOrExpiredChallenge)?;

        let now = now_unix();
        if account.locked_until_unix > now {
            self.discard_pending(&request.pending_token).await;
            return Err(AuthError::AccountLocked { retry_after_seconds: account.locked_until_unix - now });
        }

        let totp = build_totp(&account.totp_secret_base32, &email).map_err(|error| AuthError::Storage(error.to_string()))?;
        let totp_valid = totp.check_current(request.code.trim()).unwrap_or(false);
        // Recovery codes are upper-case; accept them typed in any case.
        let recovery_hash = sha256_hex(&request.code.trim().to_uppercase());
        let recovery_index = account.recovery_code_hashes.iter().position(|hash| hash == &recovery_hash);

        // When HUD_MFA_REQUIRED is off, the second factor is not enforced:
        // any code (or none) passes this check.
        if self.mfa_required && !totp_valid && recovery_index.is_none() {
            self.register_failure(account, now);
            let locked_until = account.locked_until_unix;
            self.persist(&accounts).await?;
            let attempts_exhausted = self.record_pending_attempt(&request.pending_token).await;
            if attempts_exhausted {
                self.discard_pending(&request.pending_token).await;
                return Err(AuthError::InvalidOrExpiredChallenge);
            }
            if locked_until > now {
                self.discard_pending(&request.pending_token).await;
                return Err(AuthError::AccountLocked { retry_after_seconds: locked_until - now });
            }
            return Err(AuthError::InvalidCode);
        }

        if let Some(index) = recovery_index {
            // Recovery codes are single-use.
            account.recovery_code_hashes.remove(index);
        }
        if totp_valid {
            account.totp_verified = true;
        }
        account.failed_attempts = 0;
        account.locked_until_unix = 0;
        let name = account.name.clone();
        self.persist(&accounts).await?;
        drop(accounts);

        self.discard_pending(&request.pending_token).await;
        let token = self.issue_session(&email).await;
        Ok(AuthResponse { token, account: AccountPublic { name, email } })
    }

    /// "Forgot password". The rider proves it's them with what they still
    /// hold: the authenticator code, a recovery code (used up), or a support
    /// reset code. Failures count towards the same lockout as sign-in, and
    /// the reply never reveals whether the email has an account. On success
    /// every other device is signed out.
    pub async fn reset_password(&self, request: ResetPasswordRequest) -> Result<ResetPasswordResponse, AuthError> {
        validate_password_strength(&request.new_password)?;
        let email = normalize_email(&request.email).ok_or(AuthError::ResetRejected)?;
        let code = request.code.trim().to_owned();

        let mut accounts = self.accounts.write().await;
        let Some(account) = accounts.get_mut(&email) else {
            return Err(AuthError::ResetRejected);
        };
        let now = now_unix();
        if account.locked_until_unix > now {
            return Err(AuthError::AccountLocked { retry_after_seconds: account.locked_until_unix - now });
        }
        if !account.mfa_confirmed {
            // Unfinished sign-ups just register again.
            return Err(AuthError::ResetRejected);
        }

        let totp_valid = account.totp_verified
            && !code.is_empty()
            && build_totp(&account.totp_secret_base32, &email)
                .map_err(|error| AuthError::Storage(error.to_string()))?
                .check_current(&code)
                .unwrap_or(false);
        let recovery_index = (!code.is_empty())
            .then(|| sha256_hex(&code.to_uppercase()))
            .and_then(|hash| account.recovery_code_hashes.iter().position(|stored| stored == &hash));
        let support_code = !totp_valid && recovery_index.is_none() && self.take_support_reset_code(&email, &code, now);

        if !totp_valid && recovery_index.is_none() && !support_code {
            self.register_failure(account, now);
            let locked_until = account.locked_until_unix;
            self.persist(&accounts).await?;
            if locked_until > now {
                return Err(AuthError::AccountLocked { retry_after_seconds: locked_until - now });
            }
            return Err(AuthError::ResetRejected);
        }

        if let Some(index) = recovery_index {
            account.recovery_code_hashes.remove(index);
        }
        account.password_hash = hash_password(&request.new_password);
        account.failed_attempts = 0;
        account.locked_until_unix = 0;
        if support_code {
            // They lost their authenticator: a fresh key, set up at next sign-in.
            account.totp_secret_base32 = match Secret::generate_secret().to_encoded() {
                Secret::Encoded(value) => value,
                Secret::Raw(_) => unreachable!("to_encoded always returns Secret::Encoded"),
            };
            account.totp_verified = false;
        }
        let name = account.name.clone();
        self.persist(&accounts).await?;
        drop(accounts);

        self.revoke_sessions(&email).await?;
        if support_code && self.mfa_required {
            return Ok(ResetPasswordResponse { token: None, account: None, setup_required: true });
        }
        let token = self.issue_session(&email).await;
        Ok(ResetPasswordResponse { token: Some(token), account: Some(AccountPublic { name, email }), setup_required: false })
    }

    /// Uses up a matching, unexpired support reset code for `email`.
    fn take_support_reset_code(&self, email: &str, code: &str, now: i64) -> bool {
        if code.is_empty() {
            return false;
        }
        let path = support_codes_path(&self.storage_path);
        let mut codes = read_support_codes(&path);
        let matched = codes
            .get(email)
            .is_some_and(|entry| entry.expires_at_unix > now && entry.code_hash == sha256_hex(&code.to_uppercase()));
        if matched {
            codes.remove(email);
            let _ = write_support_codes(&path, &codes);
        }
        matched
    }

    /// Signs the rider out everywhere: after a password reset, or when they
    /// ask to. Returns how many sign-ins were ended.
    ///
    /// The sign-ins stop working at once. `Err` means the removal could not
    /// be saved: after a restart the old sign-ins would be read back from
    /// disk, so the caller must not tell the rider it is done.
    pub async fn revoke_sessions(&self, email: &str) -> Result<usize, AuthError> {
        let ended = {
            let mut sessions = self.sessions.write().await;
            let before = sessions.len();
            sessions.retain(|_, session| session.email != email);
            before - sessions.len()
        };
        self.persist_sessions().await.map_err(|error| AuthError::Storage(error.to_string()))?;
        Ok(ended)
    }

    /// Checks a current authenticator code for a signed-in rider, before
    /// something sensitive such as downloading their data. Wrong codes count
    /// towards the account lockout, like wrong codes at sign-in.
    pub async fn confirm_code(&self, email: &str, code: &str) -> Result<(), AuthError> {
        let mut accounts = self.accounts.write().await;
        let account = accounts.get_mut(email).ok_or(AuthError::InvalidCredentials)?;
        let now = now_unix();
        if account.locked_until_unix > now {
            return Err(AuthError::AccountLocked { retry_after_seconds: account.locked_until_unix - now });
        }
        // A sign-in token alone is never enough here, whatever the sign-in
        // policy is: a rider with an authenticator must give its current
        // code, and a rider without one sets it up before taking their data.
        if !account.totp_verified {
            return Err(AuthError::SecondFactorNotSetUp);
        }
        let totp = build_totp(&account.totp_secret_base32, email).map_err(|error| AuthError::Storage(error.to_string()))?;
        if totp.check_current(code.trim()).unwrap_or(false) {
            return Ok(());
        }
        self.register_failure(account, now);
        self.persist(&accounts).await?;
        Err(AuthError::InvalidCode)
    }

    /// What the account itself holds about a rider, for "Download my data".
    /// Never includes the password hash, authenticator secret or recovery codes.
    pub async fn export_profile(&self, email: &str) -> serde_json::Value {
        let active_sessions = self.sessions.read().await.values().filter(|session| session.email == email && session.expires_at_unix > now_unix()).count();
        let accounts = self.accounts.read().await;
        match accounts.get(email) {
            Some(account) => serde_json::json!({
                "name": account.name, "email": account.email,
                "two_factor_set_up": account.totp_verified,
                "recovery_codes_left": account.recovery_code_hashes.len(),
                "devices_signed_in": active_sessions,
            }),
            None => serde_json::Value::Null,
        }
    }

    pub async fn authenticate(&self, token: &str) -> Option<AccountPublic> {
        let digest = sha256_hex(token);
        let sessions = self.sessions.read().await;
        let session = sessions.get(&digest)?;
        if session.expires_at_unix <= now_unix() {
            return None;
        }
        let email = session.email.clone();
        drop(sessions);
        let accounts = self.accounts.read().await;
        let account = accounts.get(&email)?;
        Some(AccountPublic { name: account.name.clone(), email: account.email.clone() })
    }

    pub async fn logout(&self, token: &str) {
        let digest = sha256_hex(token);
        let removed = self.sessions.write().await.remove(&digest).is_some();
        if removed {
            let _ = self.persist_sessions().await;
        }
    }

    fn register_failure(&self, account: &mut StoredAccount, now: i64) {
        account.failed_attempts += 1;
        if account.failed_attempts >= MAX_FAILED_ATTEMPTS {
            let multiplier = 1 + (account.failed_attempts - MAX_FAILED_ATTEMPTS);
            account.locked_until_unix = now + LOCKOUT_SECONDS * multiplier as i64;
        }
    }

    async fn issue_session(&self, email: &str) -> String {
        let mut bytes = [0_u8; SESSION_TOKEN_BYTES];
        rand::rngs::OsRng.fill_bytes(&mut bytes);
        let token = hex::encode(bytes);
        let digest = sha256_hex(&token);
        {
            let now = now_unix();
            let mut sessions = self.sessions.write().await;
            sessions.retain(|_, session| session.expires_at_unix > now);
            sessions.insert(digest, StoredSession { email: email.to_owned(), expires_at_unix: now + SESSION_TTL_SECONDS });
        }
        // A sign-in that couldn't be saved still works until a restart.
        let _ = self.persist_sessions().await;
        token
    }

    /// Saves remembered sign-ins (token digests only) next to the accounts
    /// file, owner-readable only, via a temporary file and rename.
    async fn persist_sessions(&self) -> std::io::Result<()> {
        let snapshot = serde_json::to_vec(&*self.sessions.read().await)?;
        let saved = crate::secure_store::write_async(&sessions_path(&self.storage_path), snapshot).await;
        if let Err(error) = &saved {
            tracing::error!(error = %error, "sessions_not_saved");
        }
        saved
    }

    async fn create_pending(&self, email: String, purpose: PendingPurpose) -> String {
        let mut bytes = [0_u8; PENDING_TOKEN_BYTES];
        rand::rngs::OsRng.fill_bytes(&mut bytes);
        let token = hex::encode(bytes);
        let digest = sha256_hex(&token);
        let challenge = PendingChallenge {
            email,
            purpose,
            expires_at_unix: now_unix() + PENDING_CHALLENGE_TTL_SECONDS,
            attempts: 0,
        };
        let mut pending = self.pending.write().await;
        // Opportunistically sweep out abandoned challenges (enrollments or
        // logins started but never finished) so the map cannot grow
        // without bound under normal use or a deliberate flood of
        // never-completed login attempts.
        let now = now_unix();
        pending.retain(|_, existing| existing.expires_at_unix >= now);
        pending.insert(digest, challenge);
        token
    }

    /// Validate a pending token without consuming it (used for MFA login
    /// verification, where the token may need to be retried on a bad code).
    async fn peek_pending(&self, token: &str, purpose: PendingPurpose) -> Result<String, AuthError> {
        let digest = sha256_hex(token);
        let pending = self.pending.read().await;
        let challenge = pending.get(&digest).ok_or(AuthError::InvalidOrExpiredChallenge)?;
        if challenge.purpose != purpose || challenge.expires_at_unix < now_unix() {
            return Err(AuthError::InvalidOrExpiredChallenge);
        }
        Ok(challenge.email.clone())
    }

    /// Validate and remove a pending token in one step (used for enrollment,
    /// which is always a single attempt per issued token).
    async fn consume_pending(&self, token: &str, purpose: PendingPurpose) -> Result<String, AuthError> {
        let digest = sha256_hex(token);
        let mut pending = self.pending.write().await;
        let challenge = pending.remove(&digest).ok_or(AuthError::InvalidOrExpiredChallenge)?;
        if challenge.purpose != purpose || challenge.expires_at_unix < now_unix() {
            return Err(AuthError::InvalidOrExpiredChallenge);
        }
        Ok(challenge.email)
    }

    async fn discard_pending(&self, token: &str) {
        let digest = sha256_hex(token);
        self.pending.write().await.remove(&digest);
    }

    /// Returns `true` if the pending challenge has now exceeded its retry
    /// budget and should be discarded.
    async fn record_pending_attempt(&self, token: &str) -> bool {
        let digest = sha256_hex(token);
        let mut pending = self.pending.write().await;
        if let Some(challenge) = pending.get_mut(&digest) {
            challenge.attempts += 1;
            return challenge.attempts >= MAX_PENDING_ATTEMPTS;
        }
        true
    }

    /// Saves the accounts: encrypted when a key is set, owner-only, atomic.
    async fn persist(&self, accounts: &HashMap<String, StoredAccount>) -> Result<(), AuthError> {
        let json = serde_json::to_vec_pretty(accounts).map_err(|error| AuthError::Storage(error.to_string()))?;
        crate::secure_store::write_async(&self.storage_path, json).await.map_err(|error| AuthError::Storage(error.to_string()))
    }
}

/// Remembered sign-ins live beside the accounts file (`accounts.json` ->
/// `accounts.sessions.json`).
fn support_codes_path(accounts_path: &std::path::Path) -> PathBuf {
    accounts_path.with_extension("reset-codes.json")
}

/// Support codes are short-lived, so an unreadable file is treated as "none".
fn read_support_codes(path: &std::path::Path) -> HashMap<String, SupportResetCode> {
    crate::secure_store::load_json(path).unwrap_or_default()
}

/// Writes the support codes through the secure store, which also hands the
/// file to the data directory's owner (the `reset-code` command runs as root
/// over SSH; the server runs as appuser).
fn write_support_codes(path: &std::path::Path, codes: &HashMap<String, SupportResetCode>) -> std::io::Result<()> {
    crate::secure_store::write(path, &serde_json::to_vec_pretty(codes)?)
}

/// Support's last resort for a rider who lost their password *and* their
/// authenticator and recovery codes: a one-time code (30 minutes) they type
/// into "Forgot password" instead of an authenticator code. Run on the
/// server: `fly ssh console -C "/bin/server reset-code <email>"`.
pub fn issue_support_reset_code(accounts_path: &std::path::Path, email: &str) -> Result<String, String> {
    let email = normalize_email(email).ok_or("That isn't a valid email address.")?;
    // In production the accounts are encrypted, so this command needs the
    // same SURFACE_DATA_KEY in its environment as the server has.
    let accounts: HashMap<String, StoredAccount> = match crate::secure_store::read(accounts_path) {
        Ok(Some(bytes)) => serde_json::from_slice(&bytes).map_err(|_| "Couldn't read the accounts file.")?,
        Ok(None) => return Err("There is no accounts file yet.".to_owned()),
        Err(error) => return Err(format!("Couldn't read the accounts file: {error}.")),
    };
    if !accounts.contains_key(&email) {
        return Err("No account has that email.".to_owned());
    }
    const CHARSET: &[u8] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";
    let mut rng = rand::rngs::OsRng;
    let code: String = (0..12).map(|_| CHARSET[rng.gen_range(0..CHARSET.len())] as char).collect();
    let path = support_codes_path(accounts_path);
    let mut codes = read_support_codes(&path);
    codes.retain(|_, entry| entry.expires_at_unix > now_unix());
    codes.insert(
        email,
        SupportResetCode { code_hash: sha256_hex(&code), expires_at_unix: now_unix() + SUPPORT_RESET_CODE_TTL_SECONDS },
    );
    write_support_codes(&path, &codes).map_err(|error| format!("Couldn't save the code: {error}"))?;
    Ok(code)
}

fn sessions_path(accounts_path: &std::path::Path) -> PathBuf {
    accounts_path.with_extension("sessions.json")
}

fn build_totp(secret_base32: &str, email: &str) -> Result<TOTP, totp_rs::TotpUrlError> {
    let secret = Secret::Encoded(secret_base32.to_owned());
    TOTP::new(
        Algorithm::SHA1,
        6,
        1,
        30,
        secret.to_bytes().expect("stored secret is valid base32"),
        Some(TOTP_ISSUER.to_owned()),
        email.to_owned(),
    )
}

fn generate_recovery_codes() -> Vec<String> {
    const CHARSET: &[u8] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";
    let mut rng = rand::rngs::OsRng;
    (0..RECOVERY_CODE_COUNT)
        .map(|_| {
            (0..10)
                .map(|_| {
                    let index = rng.gen_range(0..CHARSET.len());
                    CHARSET[index] as char
                })
                .collect::<String>()
        })
        .collect()
}

pub(crate) fn normalize_email(raw: &str) -> Option<String> {
    let trimmed = raw.trim().to_lowercase();
    let at_index = trimmed.find('@')?;
    let domain = &trimmed[at_index + 1..];
    if trimmed.is_empty() || at_index == 0 || !domain.contains('.') || domain.len() < 3 {
        return None;
    }
    Some(trimmed)
}

fn validate_password_strength(password: &str) -> Result<(), AuthError> {
    if password.chars().count() < MIN_PASSWORD_LEN {
        return Err(AuthError::WeakPassword);
    }
    let has_letter = password.chars().any(|c| c.is_alphabetic());
    let has_digit = password.chars().any(|c| c.is_ascii_digit());
    if !has_letter || !has_digit {
        return Err(AuthError::WeakPassword);
    }
    Ok(())
}

fn hash_password(password: &str) -> String {
    let salt = SaltString::generate(&mut PasswordHashOsRng);
    Argon2::default()
        .hash_password(password.as_bytes(), &salt)
        .expect("argon2 hashing with a fresh salt does not fail")
        .to_string()
}

fn verify_password(password: &str, stored_hash: &str) -> bool {
    let Ok(parsed_hash) = PasswordHash::new(stored_hash) else {
        return false;
    };
    Argon2::default().verify_password(password.as_bytes(), &parsed_hash).is_ok()
}

/// A real Argon2 hash of a throwaway password, checked when the email is
/// unknown so that sign-in takes the same time either way.
fn dummy_password_hash() -> &'static str {
    static HASH: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    HASH.get_or_init(|| hash_password("not a real account"))
}

fn sha256_hex(value: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(value.as_bytes());
    hex::encode(hasher.finalize())
}

fn now_unix() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs() as i64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_path(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!("cloud_surf_auth_test_{name}_{}.json", now_unix()))
    }

    #[test]
    fn passwords_need_at_least_twelve_characters() {
        assert!(validate_password_strength("abcdefghij1").is_err()); // 11
        assert!(validate_password_strength("abcdefghijk1").is_ok()); // 12
    }

    async fn register_and_confirm(store: &AccountStore, email: &str, password: &str) -> EnrollmentCompleteResponse {
        let registered = store
            .register(RegisterRequest { name: "Rider".into(), email: email.into(), password: password.into() })
            .await
            .expect("registration should succeed");
        let totp = build_totp(&registered.totp_secret, &normalize_email(email).unwrap()).unwrap();
        let code = totp.generate_current().unwrap();
        store
            .confirm_enrollment(ConfirmEnrollmentRequest { pending_token: registered.pending_token, code })
            .await
            .expect("enrollment confirmation should succeed")
    }

    #[tokio::test]
    async fn registration_does_not_issue_a_session_until_mfa_is_confirmed() {
        let store = AccountStore::load(temp_path("register")).await;
        let registered = store
            .register(RegisterRequest { name: "Rider".into(), email: "rider@example.com".into(), password: "SafeRider123".into() })
            .await
            .expect("registration should succeed");
        assert!(!registered.totp_secret.is_empty());
        assert!(registered.totp_uri.starts_with("otpauth://totp/"));
    }

    #[tokio::test]
    async fn full_enrollment_issues_recovery_codes_and_a_session() {
        let store = AccountStore::load(temp_path("enroll")).await;
        let completed = register_and_confirm(&store, "enroll@example.com", "SafeRider123").await;
        assert_eq!(completed.recovery_codes.len(), RECOVERY_CODE_COUNT);
        assert!(store.authenticate(&completed.token).await.is_some());
    }

    #[tokio::test]
    async fn login_requires_password_then_totp_code() {
        let store = AccountStore::load_with_mfa_required(temp_path("login"), true).await;
        register_and_confirm(&store, "login@example.com", "SafeRider123").await;

        let challenge = store
            .login(LoginRequest { email: "login@example.com".into(), password: "SafeRider123".into() })
            .await
            .expect("password step should succeed");
        assert!(challenge.mfa_required);

        let bad = store
            .verify_login_mfa(VerifyMfaRequest { pending_token: challenge.pending_token.clone(), code: "000000".into() })
            .await;
        assert!(matches!(bad, Err(AuthError::InvalidCode)));

        let accounts = store.accounts.read().await;
        let secret = accounts.get("login@example.com").unwrap().totp_secret_base32.clone();
        drop(accounts);
        let totp = build_totp(&secret, "login@example.com").unwrap();
        let code = totp.generate_current().unwrap();

        let authenticated = store
            .verify_login_mfa(VerifyMfaRequest { pending_token: challenge.pending_token, code })
            .await
            .expect("correct TOTP code should succeed");
        assert_eq!(authenticated.account.email, "login@example.com");
    }

    #[tokio::test]
    async fn login_fails_without_password_match() {
        let store = AccountStore::load(temp_path("badpw")).await;
        register_and_confirm(&store, "badpw@example.com", "SafeRider123").await;
        let result = store
            .login(LoginRequest { email: "badpw@example.com".into(), password: "WrongPassword1".into() })
            .await;
        assert!(matches!(result, Err(AuthError::InvalidCredentials)));
    }

    #[tokio::test]
    async fn recovery_code_can_complete_login_once() {
        let store = AccountStore::load_with_mfa_required(temp_path("recovery"), true).await;
        let completed = register_and_confirm(&store, "recovery@example.com", "SafeRider123").await;
        let recovery_code = completed.recovery_codes[0].clone();

        let challenge = store
            .login(LoginRequest { email: "recovery@example.com".into(), password: "SafeRider123".into() })
            .await
            .unwrap();
        let authenticated = store
            .verify_login_mfa(VerifyMfaRequest { pending_token: challenge.pending_token, code: recovery_code.clone() })
            .await
            .expect("recovery code should work once");
        assert_eq!(authenticated.account.email, "recovery@example.com");

        // The same recovery code must not work a second time.
        let challenge2 = store
            .login(LoginRequest { email: "recovery@example.com".into(), password: "SafeRider123".into() })
            .await
            .unwrap();
        let reused = store
            .verify_login_mfa(VerifyMfaRequest { pending_token: challenge2.pending_token, code: recovery_code })
            .await;
        assert!(matches!(reused, Err(AuthError::InvalidCode)));
    }

    #[tokio::test]
    async fn login_succeeds_without_a_real_code_when_mfa_is_disabled() {
        // HUD_MFA_REQUIRED=false (the current default, see the module doc
        // comment): password alone should be enough, and whatever code the
        // client happens to send — even empty, even wrong — must not block
        // sign-in. This is intentionally weaker than the enforced path
        // tested in `login_requires_password_then_totp_code`.
        let store = AccountStore::load_with_mfa_required(temp_path("mfa_disabled"), false).await;
        let registered = store
            .register(RegisterRequest { name: "Rider".into(), email: "nomfa@example.com".into(), password: "SafeRider123".into() })
            .await
            .expect("registration should succeed");
        assert!(!registered.mfa_required);

        let completed = store
            .confirm_enrollment(ConfirmEnrollmentRequest { pending_token: registered.pending_token, code: String::new() })
            .await
            .expect("enrollment should complete even with an empty code when MFA is disabled");
        assert!(store.authenticate(&completed.token).await.is_some());

        let challenge = store
            .login(LoginRequest { email: "nomfa@example.com".into(), password: "SafeRider123".into() })
            .await
            .expect("password step should succeed");
        assert!(!challenge.mfa_required);

        let authenticated = store
            .verify_login_mfa(VerifyMfaRequest { pending_token: challenge.pending_token, code: "not-a-real-code".into() })
            .await
            .expect("any code should be accepted while MFA enforcement is off");
        assert_eq!(authenticated.account.email, "nomfa@example.com");
    }

    #[tokio::test]
    async fn locks_account_after_repeated_password_failures() {
        let store = AccountStore::load(temp_path("lockout")).await;
        register_and_confirm(&store, "lockout@example.com", "SafeRider123").await;

        for _ in 0..MAX_FAILED_ATTEMPTS {
            let _ = store
                .login(LoginRequest { email: "lockout@example.com".into(), password: "WrongPassword1".into() })
                .await;
        }

        let result = store
            .login(LoginRequest { email: "lockout@example.com".into(), password: "SafeRider123".into() })
            .await;
        assert!(matches!(result, Err(AuthError::AccountLocked { .. })));
    }

    #[tokio::test]
    async fn abandoned_pending_challenges_do_not_grow_without_bound() {
        let store = AccountStore::load(temp_path("sweep")).await;

        // Simulate a rider who completed step 1 of login (or registration)
        // and then abandoned the flow: insert a pending challenge that has
        // already expired, without ever consuming or discarding it.
        let abandoned_digest = sha256_hex("abandoned-token");
        store.pending.write().await.insert(
            abandoned_digest,
            PendingChallenge {
                email: "ghost@example.com".into(),
                purpose: PendingPurpose::Login,
                expires_at_unix: now_unix() - 10,
                attempts: 0,
            },
        );
        assert_eq!(store.pending.read().await.len(), 1);

        // Creating any new pending challenge must sweep out the expired
        // one instead of letting the map grow forever.
        let _ = store.create_pending("rider@example.com".into(), PendingPurpose::Enrollment).await;
        assert_eq!(store.pending.read().await.len(), 1);
    }

    #[tokio::test]
    async fn accounts_made_while_2fa_was_off_set_up_their_authenticator_at_next_sign_in() {
        let path = temp_path("late_setup");
        let email = "late@example.com";
        {
            // Created while enforcement was off: setup completed with no real code.
            let relaxed = AccountStore::load_with_mfa_required(path.clone(), false).await;
            let registered = relaxed
                .register(RegisterRequest { name: "Late".into(), email: email.into(), password: "SafeRider123".into() })
                .await
                .unwrap();
            relaxed.confirm_enrollment(ConfirmEnrollmentRequest { pending_token: registered.pending_token, code: String::new() }).await.unwrap();
        }
        let strict = AccountStore::load_with_mfa_required(path.clone(), true).await;
        let challenge = strict.login(LoginRequest { email: email.into(), password: "SafeRider123".into() }).await.unwrap();
        assert!(challenge.setup_required, "the rider must be offered setup, not locked out");
        let secret = challenge.totp_secret.clone().expect("setup shows the key");
        assert!(challenge.totp_uri.as_deref().unwrap().starts_with("otpauth://totp/"));

        // A wrong code is still refused.
        let wrong = strict.verify_login_mfa(VerifyMfaRequest { pending_token: challenge.pending_token.clone(), code: "000000".into() }).await;
        assert!(wrong.is_err());
        // The first real code completes setup and signs in.
        let code = build_totp(&secret, email).unwrap().generate_current().unwrap();
        let signed_in = strict.verify_login_mfa(VerifyMfaRequest { pending_token: challenge.pending_token, code }).await.unwrap();
        assert!(strict.authenticate(&signed_in.token).await.is_some());

        let next = strict.login(LoginRequest { email: email.into(), password: "SafeRider123".into() }).await.unwrap();
        assert!(!next.setup_required && next.totp_secret.is_none(), "after setup, sign-in just asks for a code");
        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_file(sessions_path(&path));
    }

    #[tokio::test]
    async fn sign_ins_survive_a_restart_and_logout_removes_them() {
        let path = temp_path("remembered");
        let token = {
            let store = AccountStore::load_with_mfa_required(path.clone(), true).await;
            register_and_confirm(&store, "keep@example.com", "SafeRider123").await.token
        };
        let restarted = AccountStore::load_with_mfa_required(path.clone(), true).await;
        assert!(restarted.authenticate(&token).await.is_some(), "a deploy must not sign riders out");
        restarted.logout(&token).await;
        let again = AccountStore::load_with_mfa_required(path.clone(), true).await;
        assert!(again.authenticate(&token).await.is_none());
        let stored = std::fs::read_to_string(sessions_path(&path)).unwrap_or_default();
        assert!(!stored.contains(&token), "raw tokens are never written to disk");
        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_file(sessions_path(&path));
    }

    #[tokio::test]
    async fn expired_sign_ins_are_refused() {
        let path = temp_path("expired");
        let store = AccountStore::load_with_mfa_required(path.clone(), true).await;
        let token = register_and_confirm(&store, "old@example.com", "SafeRider123").await.token;
        for session in store.sessions.write().await.values_mut() {
            session.expires_at_unix = now_unix() - 1;
        }
        assert!(store.authenticate(&token).await.is_none());
        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_file(sessions_path(&path));
    }

    #[tokio::test]
    async fn logout_invalidates_the_session_token() {
        let store = AccountStore::load(temp_path("logout")).await;
        let completed = register_and_confirm(&store, "logout@example.com", "SafeRider123").await;
        store.logout(&completed.token).await;
        assert!(store.authenticate(&completed.token).await.is_none());
    }

    #[test]
    fn normalizes_email_case_and_whitespace() {
        assert_eq!(normalize_email("  Rider@Example.COM  "), Some("rider@example.com".to_owned()));
        assert_eq!(normalize_email("not-an-email"), None);
        assert_eq!(normalize_email("@example.com"), None);
    }

    async fn current_code(store: &AccountStore, email: &str) -> String {
        let secret = store.accounts.read().await.get(email).unwrap().totp_secret_base32.clone();
        build_totp(&secret, email).unwrap().generate_current().unwrap()
    }

    fn reset(email: &str, code: &str, new_password: &str) -> ResetPasswordRequest {
        ResetPasswordRequest { email: email.into(), code: code.into(), new_password: new_password.into() }
    }

    #[tokio::test]
    async fn authenticator_code_resets_the_password_and_signs_out_other_devices() {
        let store = AccountStore::load_with_mfa_required(temp_path("reset_totp"), true).await;
        let completed = register_and_confirm(&store, "reset@example.com", "old-password-1").await;
        let old_session = completed.token.clone();
        let code = current_code(&store, "reset@example.com").await;
        let reply = store.reset_password(reset("Reset@Example.com", &code, "new-password-2")).await.unwrap();
        assert!(!reply.setup_required);
        let token = reply.token.expect("signed in after reset");
        assert!(store.authenticate(&token).await.is_some());
        assert!(store.authenticate(&old_session).await.is_none(), "other devices are signed out");
        let old = store.login(LoginRequest { email: "reset@example.com".into(), password: "old-password-1".into() }).await;
        assert!(matches!(old, Err(AuthError::InvalidCredentials)));
        assert!(store.login(LoginRequest { email: "reset@example.com".into(), password: "new-password-2".into() }).await.is_ok());
    }

    #[tokio::test]
    async fn signing_out_everywhere_ends_every_session_for_that_rider_only() {
        let store = AccountStore::load_with_mfa_required(temp_path("revoke_all"), true).await;
        let first = register_and_confirm(&store, "many@example.com", "old-password-1").await.token;
        let second = store.issue_session("many@example.com").await;
        let other = register_and_confirm(&store, "other@example.com", "old-password-1").await.token;
        assert_eq!(store.revoke_sessions("many@example.com").await.unwrap(), 2);
        assert!(store.authenticate(&first).await.is_none() && store.authenticate(&second).await.is_none());
        assert!(store.authenticate(&other).await.is_some(), "other riders stay signed in");
        // And it holds after a restart.
        let reloaded = AccountStore::load_with_mfa_required(temp_path("revoke_all"), true).await;
        assert!(reloaded.authenticate(&first).await.is_none());
    }

    #[tokio::test]
    async fn downloading_data_needs_a_current_code_and_wrong_codes_lock_the_account() {
        let store = AccountStore::load_with_mfa_required(temp_path("confirm_code"), true).await;
        register_and_confirm(&store, "export@example.com", "old-password-1").await;
        let code = current_code(&store, "export@example.com").await;
        assert!(store.confirm_code("export@example.com", &format!(" {code} ")).await.is_ok());
        for _ in 0..MAX_FAILED_ATTEMPTS {
            assert!(store.confirm_code("export@example.com", "000000").await.is_err());
        }
        let locked = store.confirm_code("export@example.com", &code).await;
        assert!(matches!(locked, Err(AuthError::AccountLocked { .. })), "guessing codes locks the account");
        assert!(matches!(store.confirm_code("nobody@example.com", &code).await, Err(AuthError::InvalidCredentials)));
    }

    #[tokio::test]
    async fn the_code_check_does_not_depend_on_the_sign_in_policy() {
        // 2FA not enforced at sign-in: a rider who has an authenticator must still give its code.
        let relaxed = AccountStore::load_with_mfa_required(temp_path("confirm_relaxed"), false).await;
        register_and_confirm(&relaxed, "has@example.com", "old-password-1").await;
        relaxed.accounts.write().await.get_mut("has@example.com").unwrap().totp_verified = true;
        assert!(matches!(relaxed.confirm_code("has@example.com", "").await, Err(AuthError::InvalidCode)), "an empty code must not pass");
        let code = current_code(&relaxed, "has@example.com").await;
        assert!(relaxed.confirm_code("has@example.com", &code).await.is_ok());
        // No authenticator at all: refused, under either policy.
        for enforced in [false, true] {
            let store = AccountStore::load_with_mfa_required(temp_path(&format!("confirm_none_{enforced}")), enforced).await;
            register_and_confirm(&store, "none@example.com", "old-password-1").await;
            store.accounts.write().await.get_mut("none@example.com").unwrap().totp_verified = false;
            assert!(matches!(store.confirm_code("none@example.com", "123456").await, Err(AuthError::SecondFactorNotSetUp)));
        }
    }

    #[tokio::test]
    async fn sign_out_everywhere_reports_failure_when_it_cannot_be_saved() {
        // The sessions file's directory is replaced by a plain file, so saving must fail.
        let dir = std::env::temp_dir().join(format!("cloud_surf_revoke_fail_{}", now_unix()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let store = AccountStore::load_with_mfa_required(dir.join("accounts.json"), true).await;
        let token = register_and_confirm(&store, "fail@example.com", "old-password-1").await.token;
        std::fs::remove_dir_all(&dir).unwrap();
        std::fs::write(&dir, b"not a directory").unwrap();
        assert!(matches!(store.revoke_sessions("fail@example.com").await, Err(AuthError::Storage(_))), "the caller must learn it wasn't saved");
        assert!(store.authenticate(&token).await.is_none(), "the sign-in is still ended in memory");
        let _ = std::fs::remove_file(&dir);
    }

    #[tokio::test]
    async fn the_account_export_never_contains_secrets() {
        let store = AccountStore::load_with_mfa_required(temp_path("export_profile"), true).await;
        let completed = register_and_confirm(&store, "data@example.com", "old-password-1").await;
        let profile = store.export_profile("data@example.com").await;
        assert_eq!(profile["email"], "data@example.com");
        assert_eq!(profile["devices_signed_in"], 1);
        let text = profile.to_string();
        let stored = store.accounts.read().await.get("data@example.com").unwrap().clone();
        for secret in [stored.password_hash.as_str(), stored.totp_secret_base32.as_str(), completed.recovery_codes[0].as_str(), completed.token.as_str()] {
            assert!(!text.contains(secret), "the export must not contain secrets");
        }
        assert!(store.export_profile("nobody@example.com").await.is_null());
    }

    #[tokio::test]
    async fn the_accounts_file_is_owner_only_and_a_damaged_one_is_not_treated_as_empty() {
        let path = temp_path("private_file");
        let store = AccountStore::load_with_mfa_required(path.clone(), true).await;
        register_and_confirm(&store, "file@example.com", "old-password-1").await;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            for file in [path.clone(), sessions_path(&path)] {
                assert_eq!(std::fs::metadata(&file).unwrap().permissions().mode() & 0o777, 0o600, "{}", file.display());
            }
        }
        // What the loader does with a damaged file: an error, not an empty store.
        std::fs::write(&path, b"{ not json").unwrap();
        assert!(crate::secure_store::load_json::<HashMap<String, StoredAccount>>(&path).is_err());
    }

    #[tokio::test]
    async fn recovery_codes_work_at_sign_in_in_any_letter_case() {
        let store = AccountStore::load_with_mfa_required(temp_path("recovery_case"), true).await;
        let completed = register_and_confirm(&store, "case@example.com", "old-password-1").await;
        let challenge = store.login(LoginRequest { email: "case@example.com".into(), password: "old-password-1".into() }).await.unwrap();
        let signed_in = store.verify_login_mfa(VerifyMfaRequest { pending_token: challenge.pending_token, code: completed.recovery_codes[0].to_lowercase() }).await;
        assert!(signed_in.is_ok());
    }

    #[tokio::test]
    async fn a_recovery_code_resets_the_password_once() {
        let store = AccountStore::load_with_mfa_required(temp_path("reset_recovery"), true).await;
        let completed = register_and_confirm(&store, "rec@example.com", "old-password-1").await;
        let recovery = completed.recovery_codes[0].clone();
        assert!(store.reset_password(reset("rec@example.com", &recovery.to_lowercase(), "new-password-2")).await.is_ok());
        let again = store.reset_password(reset("rec@example.com", &recovery, "new-password-3")).await;
        assert!(matches!(again, Err(AuthError::ResetRejected)));
    }

    #[tokio::test]
    async fn wrong_codes_and_unknown_emails_get_the_same_answer_and_lock_out() {
        let store = AccountStore::load_with_mfa_required(temp_path("reset_wrong"), true).await;
        register_and_confirm(&store, "lock@example.com", "old-password-1").await;
        let unknown = store.reset_password(reset("nobody@example.com", "123456", "new-password-2")).await;
        assert!(matches!(unknown, Err(AuthError::ResetRejected)));
        let empty = store.reset_password(reset("lock@example.com", "", "new-password-2")).await;
        assert!(matches!(empty, Err(AuthError::ResetRejected)));
        let mut last = None;
        for _ in 0..MAX_FAILED_ATTEMPTS {
            last = Some(store.reset_password(reset("lock@example.com", "000000", "new-password-2")).await);
        }
        assert!(matches!(last, Some(Err(AuthError::AccountLocked { .. }))));
        let weak = store.reset_password(reset("lock@example.com", "000000", "short")).await;
        assert!(matches!(weak, Err(AuthError::WeakPassword)));
    }

    #[tokio::test]
    async fn a_support_code_resets_the_password_and_requires_a_new_authenticator() {
        let path = temp_path("reset_support");
        let store = AccountStore::load_with_mfa_required(path.clone(), true).await;
        register_and_confirm(&store, "lost@example.com", "old-password-1").await;
        let old_secret = store.accounts.read().await["lost@example.com"].totp_secret_base32.clone();
        assert!(issue_support_reset_code(&path, "missing@example.com").is_err());
        let code = issue_support_reset_code(&path, "lost@example.com").unwrap();
        let reply = store.reset_password(reset("lost@example.com", &code, "new-password-2")).await.unwrap();
        assert!(reply.setup_required);
        assert!(reply.token.is_none());
        let login = store.login(LoginRequest { email: "lost@example.com".into(), password: "new-password-2".into() }).await.unwrap();
        assert!(login.setup_required);
        assert_ne!(login.totp_secret.as_deref(), Some(old_secret.as_str()), "a fresh authenticator key");
        let reused = store.reset_password(reset("lost@example.com", &code, "new-password-3")).await;
        assert!(matches!(reused, Err(AuthError::ResetRejected)), "support codes work once");
    }

}
