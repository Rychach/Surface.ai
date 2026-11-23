package com.cloudsurf.mobile

// Superseded by `AuthClient` + `SessionTokenStore`, which authenticate
// against the Rust backend with Argon2 password hashing and mandatory
// TOTP-based two-factor authentication. This local-only, no-MFA account
// store is no longer used and is kept only as a reference; it can be
// safely deleted.
