use std::sync::atomic::{AtomicU64, Ordering};

use sha2::{Digest, Sha256};

use super::app_lock::{
    APP_LOCK_BASE_BACKOFF_SECS, APP_LOCK_LOCKOUT_THRESHOLD, APP_LOCK_MAX_BACKOFF_SECS,
    AppLockPasswordError, app_lock_backoff_secs, app_lock_lockout_remaining,
    app_lock_record_failure, hash_app_lock_password, verify_app_lock_password,
};

pub const CHAT_LOCK_MIN_PASSCODE_LEN: usize = 4;
pub const CHAT_LOCK_LOCKOUT_THRESHOLD: u32 = APP_LOCK_LOCKOUT_THRESHOLD;
pub const CHAT_LOCK_BASE_BACKOFF_SECS: i64 = APP_LOCK_BASE_BACKOFF_SECS;
pub const CHAT_LOCK_MAX_BACKOFF_SECS: i64 = APP_LOCK_MAX_BACKOFF_SECS;

static PASSCODE_SALT_COUNTER: AtomicU64 = AtomicU64::new(0);

fn hex_encode(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &byte in bytes {
        out.push(HEX[(byte >> 4) as usize] as char);
        out.push(HEX[(byte & 0x0f) as usize] as char);
    }
    out
}

pub fn new_chat_lock_salt() -> String {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |duration| duration.as_nanos());
    let counter = PASSCODE_SALT_COUNTER.fetch_add(1, Ordering::Relaxed);
    let mut hasher = Sha256::new();
    hasher.update(b"chat-lock-salt:");
    hasher.update(nanos.to_le_bytes());
    hasher.update(std::process::id().to_le_bytes());
    hasher.update(counter.to_le_bytes());
    hex_encode(&hasher.finalize())
}

pub fn hash_chat_lock_passcode(passcode: &str, salt: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(b"chat-lock-passcode:");
    hasher.update((salt.len() as u64).to_le_bytes());
    hasher.update(salt.as_bytes());
    hasher.update((passcode.len() as u64).to_le_bytes());
    hasher.update(passcode.as_bytes());
    hex_encode(&hasher.finalize())
}

pub fn is_legacy_chat_lock_hash(hash: &str) -> bool {
    !hash.starts_with("$argon2id$")
}

pub fn make_chat_lock_passcode_checked(
    passcode: &str,
) -> Result<(String, String), AppLockPasswordError> {
    let hash = hash_app_lock_password(passcode)?;
    Ok((hash, String::new()))
}

pub fn validate_new_chat_lock_passcode(
    passcode: &str,
    confirm: &str,
) -> Result<(), AppLockPasswordError> {
    if passcode.chars().count() < CHAT_LOCK_MIN_PASSCODE_LEN {
        return Err(AppLockPasswordError::TooShort);
    }
    if passcode != confirm {
        return Err(AppLockPasswordError::Mismatch);
    }
    Ok(())
}

pub fn chat_lock_passcode_error_message(error: AppLockPasswordError) -> &'static str {
    match error {
        AppLockPasswordError::TooShort => "Use at least 4 characters",
        AppLockPasswordError::Mismatch => "Passcodes do not match",
        AppLockPasswordError::HashFailed => "Couldn't save the passcode. Try again.",
    }
}

pub fn make_chat_lock_passcode(passcode: &str) -> (String, String) {
    make_chat_lock_passcode_checked(passcode).expect("argon2id hashing failed")
}

pub fn verify_chat_lock_passcode(passcode: &str, hash: &str, salt: &str) -> bool {
    if !is_legacy_chat_lock_hash(hash) {
        return verify_app_lock_password(passcode, hash);
    }
    if hash.starts_with('$') {
        return false;
    }
    let candidate = hash_chat_lock_passcode(passcode, salt);
    let (a, b) = (candidate.as_bytes(), hash.as_bytes());
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

pub fn chat_lock_backoff_secs(failed_attempts: u32) -> i64 {
    app_lock_backoff_secs(failed_attempts)
}

pub fn chat_lock_record_failure(failed_attempts: u32, now: i64) -> (u32, i64) {
    app_lock_record_failure(failed_attempts, now)
}

pub fn chat_lock_lockout_remaining(lockout_until: i64, now: i64) -> i64 {
    app_lock_lockout_remaining(lockout_until, now)
}
