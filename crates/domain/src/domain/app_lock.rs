use argon2::{Algorithm, Argon2, PasswordHash, PasswordHasher, PasswordVerifier};
use serde::{Deserialize, Serialize};

pub const APP_LOCK_MIN_PASSWORD_LEN: usize = 6;
pub const APP_LOCK_LOCKOUT_THRESHOLD: u32 = 5;
pub const APP_LOCK_BASE_BACKOFF_SECS: i64 = 30;
pub const APP_LOCK_MAX_BACKOFF_SECS: i64 = 15 * 60;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum AppLockTimeout {
    #[default]
    OneMinute,
    FifteenMinutes,
    OneHour,
    Never,
}

impl AppLockTimeout {
    pub const ALL: [Self; 4] = [
        Self::OneMinute,
        Self::FifteenMinutes,
        Self::OneHour,
        Self::Never,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::OneMinute => "1 minute",
            Self::FifteenMinutes => "15 minutes",
            Self::OneHour => "1 hour",
            Self::Never => "Never",
        }
    }

    pub fn secs(self) -> u32 {
        match self {
            Self::OneMinute => 60,
            Self::FifteenMinutes => 900,
            Self::OneHour => 3_600,
            Self::Never => 0,
        }
    }

    pub fn from_secs(secs: u32) -> Self {
        match secs {
            0 => Self::Never,
            61..=900 => Self::FifteenMinutes,
            901..=3_600 => Self::OneHour,
            _ => Self::OneMinute,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AppLockPasswordError {
    TooShort,
    Mismatch,
    HashFailed,
}

impl AppLockPasswordError {
    pub fn message(self) -> &'static str {
        match self {
            Self::TooShort => "Use at least 6 characters",
            Self::Mismatch => "Passwords do not match",
            Self::HashFailed => "Couldn't save the password. Try again.",
        }
    }
}

pub fn validate_new_app_lock_password(
    password: &str,
    confirm: &str,
) -> Result<(), AppLockPasswordError> {
    if password.chars().count() < APP_LOCK_MIN_PASSWORD_LEN {
        return Err(AppLockPasswordError::TooShort);
    }
    if password != confirm {
        return Err(AppLockPasswordError::Mismatch);
    }
    Ok(())
}

pub fn hash_app_lock_password(password: &str) -> Result<String, AppLockPasswordError> {
    let hash = Argon2::default()
        .hash_password(password.as_bytes())
        .map_err(|_| AppLockPasswordError::HashFailed)?;
    Ok(hash.to_string())
}

pub fn verify_app_lock_password(password: &str, encoded: &str) -> bool {
    let Ok(parsed) = PasswordHash::new(encoded) else {
        return false;
    };
    if parsed.algorithm.as_ref() != Algorithm::Argon2id.as_str() {
        return false;
    }
    Argon2::default()
        .verify_password(password.as_bytes(), &parsed)
        .is_ok()
}

pub fn app_lock_backoff_secs(failed_attempts: u32) -> i64 {
    if failed_attempts < APP_LOCK_LOCKOUT_THRESHOLD {
        return 0;
    }
    let exponent = (failed_attempts - APP_LOCK_LOCKOUT_THRESHOLD).min(20);
    APP_LOCK_BASE_BACKOFF_SECS
        .saturating_mul(1i64 << exponent)
        .min(APP_LOCK_MAX_BACKOFF_SECS)
}

pub fn app_lock_record_failure(failed_attempts: u32, now: i64) -> (u32, i64) {
    let next = failed_attempts.saturating_add(1);
    let wait = app_lock_backoff_secs(next);
    let until = if wait > 0 {
        now.saturating_add(wait)
    } else {
        0
    };
    (next, until)
}

pub fn app_lock_lockout_remaining(lockout_until: i64, now: i64) -> i64 {
    lockout_until
        .saturating_sub(now)
        .clamp(0, APP_LOCK_MAX_BACKOFF_SECS)
}

pub fn locked_notification_text(is_incoming_call: bool) -> (&'static str, &'static str) {
    if is_incoming_call {
        ("WhatsApp", "Incoming call")
    } else {
        ("WhatsApp", "New message")
    }
}
