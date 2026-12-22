use whatsapp_rune_domain::domain::{
    AppLockPasswordError, AppLockTimeout, AppSettings, app_lock_backoff_secs,
    app_lock_lockout_remaining, app_lock_record_failure, hash_app_lock_password,
    locked_notification_text, validate_new_app_lock_password, verify_app_lock_password,
};

#[test]
fn argon2id_hash_stores_salt_and_parameters_and_verifies_in_constant_time_path() {
    let hash = hash_app_lock_password("correct horse").unwrap();
    let hash2 = hash_app_lock_password("correct horse").unwrap();
    assert_ne!(hash, hash2);
    assert!(hash.starts_with("$argon2id$v=19$m=19456,t=2,p=1$"));
    let parts: Vec<&str> = hash.split('$').collect();
    assert_eq!(parts.len(), 6);
    assert!(!parts[4].is_empty());
    assert!(!parts[5].is_empty());
    assert!(verify_app_lock_password("correct horse", &hash));
    assert!(!verify_app_lock_password("wrong horse", &hash));
    assert!(verify_app_lock_password("correct horse", &hash2));
    assert!(!verify_app_lock_password("wrong horse", &hash2));
    assert!(!verify_app_lock_password("correct horse", "not-a-hash"));
    let downgraded = hash.replacen("$argon2id$", "$argon2i$", 1);
    assert!(!verify_app_lock_password("correct horse", &downgraded));
}

#[test]
fn password_policy_requires_six_characters_and_matching_confirmation() {
    assert_eq!(
        validate_new_app_lock_password("12345", "12345"),
        Err(AppLockPasswordError::TooShort)
    );
    assert_eq!(
        validate_new_app_lock_password("123456", "123457"),
        Err(AppLockPasswordError::Mismatch)
    );
    assert_eq!(validate_new_app_lock_password("123456", "123456"), Ok(()));
    assert_eq!(
        validate_new_app_lock_password("abcdef", "abcdef"),
        Ok(())
    );
}

#[test]
fn lockout_backs_off_from_thirty_seconds_to_fifteen_minutes() {
    assert_eq!(app_lock_backoff_secs(0), 0);
    assert_eq!(app_lock_backoff_secs(4), 0);
    assert_eq!(app_lock_backoff_secs(5), 30);
    assert_eq!(app_lock_backoff_secs(6), 60);
    assert_eq!(app_lock_backoff_secs(7), 120);
    assert_eq!(app_lock_backoff_secs(8), 240);
    assert_eq!(app_lock_backoff_secs(9), 480);
    assert_eq!(app_lock_backoff_secs(10), 900);
    assert_eq!(app_lock_backoff_secs(20), 900);
    assert_eq!(app_lock_record_failure(0, 100), (1, 0));
    assert_eq!(app_lock_record_failure(4, 100), (5, 130));
    assert_eq!(app_lock_record_failure(5, 200), (6, 260));
    assert_eq!(app_lock_lockout_remaining(130, 100), 30);
    assert_eq!(app_lock_lockout_remaining(130, 130), 0);
    assert_eq!(app_lock_lockout_remaining(0, 130), 0);
}

#[test]
fn locked_notifications_only_say_whatsapp() {
    assert_eq!(locked_notification_text(false), ("WhatsApp", "New message"));
    assert_eq!(
        locked_notification_text(true),
        ("WhatsApp", "Incoming call")
    );
}

#[test]
fn old_settings_json_keeps_app_lock_defaults() {
    let mut value = serde_json::to_value(AppSettings::default()).unwrap();
    let object = value.as_object_mut().unwrap();
    for key in [
        "app_lock_hash",
        "app_lock_timeout",
        "app_lock_failed_attempts",
        "app_lock_lockout_until",
    ] {
        object.remove(key);
    }
    let old: AppSettings = serde_json::from_value(value).unwrap();
    assert_eq!(old.app_lock_hash, None);
    assert_eq!(old.app_lock_timeout, AppLockTimeout::OneMinute);
    assert_eq!(old.app_lock_failed_attempts, 0);
    assert_eq!(old.app_lock_lockout_until, 0);
    assert_eq!(AppLockTimeout::OneMinute.secs(), 60);
    assert_eq!(AppLockTimeout::FifteenMinutes.secs(), 900);
    assert_eq!(AppLockTimeout::OneHour.secs(), 3600);
    assert_eq!(AppLockTimeout::Never.secs(), 0);
    let round: AppSettings =
        serde_json::from_str(&serde_json::to_string(&AppSettings::default()).unwrap()).unwrap();
    assert_eq!(round, AppSettings::default());
}
