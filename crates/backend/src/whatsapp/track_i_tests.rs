use whatsapp_rune_domain::domain::{
    AppSettings, EventRsvpStatus, MessageKind, autostart_desktop_entry, autostart_desktop_path,
    quote_desktop_exec_arg,
};

use crate::whatsapp::actions::{event_kind, normalized_event_extra_guests};

#[test]
fn autostart_desktop_path_and_entry_start_hidden_only_when_tray_is_on() {
    let path = autostart_desktop_path(std::path::Path::new("/tmp/fixture-config"));
    assert_eq!(
        path,
        std::path::PathBuf::from("/tmp/fixture-config/autostart/whatsapp-rune.desktop")
    );
    let hidden = autostart_desktop_entry("/usr/bin/whatsapp-rune", true);
    assert!(hidden.contains("Exec=\"/usr/bin/whatsapp-rune\" --hidden\n"));
    assert!(hidden.contains("Type=Application\n"));
    assert!(hidden.contains("X-GNOME-Autostart-enabled=true\n"));
    let shown = autostart_desktop_entry("/usr/bin/whatsapp-rune", false);
    assert!(shown.contains("Exec=\"/usr/bin/whatsapp-rune\"\n"));
    assert!(!shown.contains("--hidden"));
    assert_eq!(
        quote_desktop_exec_arg("/opt/my app/whatsapp%rune"),
        "\"/opt/my app/whatsapp%%rune\""
    );
    assert_eq!(quote_desktop_exec_arg("/bin/a\"b\\c$d`"), "\"/bin/a\\\"b\\\\c\\$d\\`\"");
}

#[test]
fn old_settings_json_keeps_new_small_feature_defaults() {
    let mut value = serde_json::to_value(AppSettings::default()).unwrap();
    let object = value.as_object_mut().unwrap();
    for key in ["start_at_login", "status_archive_enabled", "call_favorite_contacts"] {
        object.remove(key);
    }
    let old: AppSettings = serde_json::from_value(value).unwrap();
    assert!(!old.start_at_login);
    assert!(old.status_archive_enabled);
    assert!(old.call_favorite_contacts.is_empty());
}

#[test]
fn event_creation_and_rsvp_carry_the_plus_one_flag_and_count() {
    let kind = event_kind(
        "Launch".into(),
        None,
        1_700_000_000,
        None,
        None,
        None,
        true,
    );
    assert!(matches!(
        kind,
        MessageKind::Event {
            extra_guests_allowed: true,
            ..
        }
    ));
    let no_guests = event_kind(
        "Launch".into(),
        None,
        1_700_000_000,
        None,
        None,
        None,
        false,
    );
    assert_eq!(
        normalized_event_extra_guests(&kind, EventRsvpStatus::Going, 5),
        1
    );
    assert_eq!(
        normalized_event_extra_guests(&kind, EventRsvpStatus::Maybe, 1),
        1
    );
    assert_eq!(
        normalized_event_extra_guests(&kind, EventRsvpStatus::NotGoing, 1),
        0
    );
    assert_eq!(
        normalized_event_extra_guests(&no_guests, EventRsvpStatus::Going, 1),
        0
    );
    assert_eq!(
        normalized_event_extra_guests(&MessageKind::Text("hi".into()), EventRsvpStatus::Going, 1),
        0
    );
}

#[test]
fn call_favorites_toggle_and_round_trip_in_settings() {
    let mut settings = AppSettings::default();
    assert!(!settings.is_call_favorite("15550002222@s.whatsapp.net"));
    assert!(settings.toggle_call_favorite("15550002222@s.whatsapp.net"));
    assert!(settings.is_call_favorite("15550002222@s.whatsapp.net"));
    let round: AppSettings =
        serde_json::from_str(&serde_json::to_string(&settings).unwrap()).unwrap();
    assert!(round.is_call_favorite("15550002222@s.whatsapp.net"));
    assert!(!settings.toggle_call_favorite("15550002222@s.whatsapp.net"));
    assert!(!settings.is_call_favorite("15550002222@s.whatsapp.net"));
}

#[tokio::test]
async fn delete_for_everyone_window_accepts_past_48h_and_rejects_past_60h() {
    use crate::domain::{ChatId, MessageId, MessageItem, MessageKind, ReceiptState, UserId};
    use crate::storage::ChatStore;
    use crate::whatsapp::actions::{REVOKE_WINDOW_SECS, delete_remote};
    use crate::whatsapp::core::now;
    use crate::whatsapp::test_support::Rig;

    let rig = Rig::new();
    let chat = ChatId::new(crate::whatsapp::test_support::ANA);
    let sender = UserId::new(crate::whatsapp::test_support::ANA);
    let message = |id: &str, timestamp: i64| MessageItem {
        id: MessageId::new(id),
        chat_id: chat.clone(),
        sender_id: sender.clone(),
        sender_name: "Ana".into(),
        outgoing: true,
        timestamp,
        kind: MessageKind::Text("hi".into()),
        reply_to: None,
        reactions: Vec::new(),
        receipt: ReceiptState::Sent,
        edited: false,
        deleted: false,
        starred: false,
        forwarded: false,
        mentions: Vec::new(),
        view_once: false,
        view_once_opened: false,
        kept: false,
        ephemeral_expiration: 0,
        ephemeral_start: 0,
        link_preview: None,
        label_ids: Vec::new(),
    };
    let too_old = message("too-old", now() - REVOKE_WINDOW_SECS - 60);
    rig.store.upsert_message(&too_old).unwrap();
    rig.events();
    delete_remote(
        rig.core.clone(),
        None,
        chat.clone(),
        too_old.id.clone(),
        too_old.clone(),
        true,
    )
    .await;
    let events = rig.events();
    assert!(events.iter().any(|event| matches!(
        event,
        crate::bridge::BackendEvent::Error { message, .. } if message.contains("2 days and 12 hours")
    )));
    assert!(rig.store.get_message(&chat, &too_old.id).unwrap().is_some());

    let accepted = message("past-48h", now() - 2 * 86_400 - 3_600);
    rig.store.upsert_message(&accepted).unwrap();
    rig.events();
    delete_remote(
        rig.core.clone(),
        None,
        chat.clone(),
        accepted.id.clone(),
        accepted.clone(),
        true,
    )
    .await;
    let events = rig.events();
    assert!(!events.iter().any(|event| matches!(
        event,
        crate::bridge::BackendEvent::Error { message, .. } if message.contains("2 days and 12 hours")
    )));
}

#[test]
fn logout_wipe_removes_the_app_lock_hash_with_the_data_wipe() {
    use crate::domain::AppLockTimeout;
    use crate::storage::ChatStore;
    use crate::whatsapp::test_support::Rig;
    let rig = Rig::new();
    let settings = AppSettings {
        app_lock_hash: Some("$argon2id$fixture".to_owned()),
        app_lock_failed_attempts: 3,
        app_lock_lockout_until: 123,
        app_lock_timeout: AppLockTimeout::OneHour,
        ..AppSettings::default()
    };
    rig.core.set_settings(settings);
    rig.events();
    let stored = rig.store.load_settings().unwrap();
    assert_eq!(stored.app_lock_hash.as_deref(), Some("$argon2id$fixture"));
    rig.core.wipe();
    let stored = rig.store.load_settings().unwrap();
    assert_eq!(stored.app_lock_hash, None);
    assert_eq!(stored.app_lock_failed_attempts, 0);
    assert_eq!(stored.app_lock_lockout_until, 0);
    assert_eq!(stored.app_lock_timeout, AppLockTimeout::default());
    assert_eq!(rig.core.settings().app_lock_hash, None);
    let events = rig.events();
    assert!(events.iter().any(|event| matches!(
        event,
        crate::bridge::BackendEvent::SettingsLoaded(settings) if settings.app_lock_hash.is_none()
    )));
}

#[test]
fn unreadable_settings_are_an_error_not_disabled_lock_and_reload_recovers() {
    use crate::bridge;
    use crate::storage::SqliteChatStore;
    use crate::whatsapp::core::Core;
    let dir = std::env::temp_dir().join(format!(
        "whatsapp-rune-settings-fail-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("app.db");
    let store = std::sync::Arc::new(SqliteChatStore::open(&path).unwrap());
    let external = rusqlite::Connection::open(&path).unwrap();
    external
        .execute(
            "INSERT OR REPLACE INTO settings (id, json) VALUES (1, ?1)",
            ["{not-json"],
        )
        .unwrap();
    let (app, worker) = bridge::channel(None);
    let core = Core::new(store.clone(), worker.sink(), dir.clone());
    assert!(core.settings_load_error().is_some());
    assert_eq!(core.settings().app_lock_hash, None);
    assert!(core.reload_settings().is_err());
    let settings = AppSettings {
        app_lock_hash: Some("$argon2id$fixture".to_owned()),
        ..AppSettings::default()
    };
    external
        .execute(
            "INSERT OR REPLACE INTO settings (id, json) VALUES (1, ?1)",
            [serde_json::to_string(&settings).unwrap()],
        )
        .unwrap();
    assert!(core.reload_settings().is_ok());
    assert!(core.settings_load_error().is_none());
    assert_eq!(
        core.settings().app_lock_hash.as_deref(),
        Some("$argon2id$fixture")
    );
    let mut events = Vec::new();
    app.drain_events(&mut events);
    assert!(events.iter().any(|event| matches!(
        event,
        crate::bridge::BackendEvent::SettingsLoaded(settings)
            if settings.app_lock_hash.as_deref() == Some("$argon2id$fixture")
    )));
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn worker_logout_removes_app_lock_hash_with_the_data_wipe() {
    use crate::bridge;
    use crate::storage::ChatStore;
    use crate::whatsapp::test_support::MemStore;
    use crate::whatsapp::{WorkerConfig, run_worker};
    let store = std::sync::Arc::new(MemStore::default());
    let settings = AppSettings {
        app_lock_hash: Some("$argon2id$fixture".to_owned()),
        ..AppSettings::default()
    };
    store.save_settings(&settings).unwrap();
    let (app, worker) = bridge::channel(None);
    assert!(app.send(crate::bridge::UiCommand::Logout));
    assert!(app.send(crate::bridge::UiCommand::Shutdown));
    let config = WorkerConfig {
        session_db_path: std::path::PathBuf::from("/nonexistent/never-opened.db"),
        media_cache_dir: std::env::temp_dir().join("whatsapp-rune-track-i-logout"),
        voip_audio: crate::media::unavailable_voip_audio(),
        voip_video: crate::media::unavailable_voip_video(),
        screen_share: crate::media::unavailable_screen_share(),
    };
    run_worker(config, store.clone(), worker).await;
    let stored = store.load_settings().unwrap();
    assert_eq!(stored.app_lock_hash, None);
    let mut events = Vec::new();
    app.drain_events(&mut events);
    let locked_before = events.iter().position(|event| matches!(
        event,
        crate::bridge::BackendEvent::SettingsLoaded(settings) if settings.app_lock_hash.is_some()
    ));
    let cleared = events.iter().position(|event| matches!(
        event,
        crate::bridge::BackendEvent::SettingsLoaded(settings) if settings.app_lock_hash.is_none()
    ));
    let logged_out = events.iter().position(|event| matches!(
        event,
        crate::bridge::BackendEvent::LoggedOut
    ));
    let locked_before = locked_before.expect("initial settings with app lock");
    let cleared = cleared.expect("settings cleared with wipe");
    let logged_out = logged_out.expect("logged out event");
    assert!(locked_before < cleared);
    assert!(cleared < logged_out);
}
