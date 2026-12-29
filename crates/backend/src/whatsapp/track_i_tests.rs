use whatsapp_rune_domain::domain::{
    AppSettings, ChatId, EventRsvpStatus, MediaMeta, MediaStatus, MessageId, MessageItem,
    MessageKind, ReceiptState, StatusItem, UserId, autostart_desktop_entry, autostart_desktop_path,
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
        seq: 0,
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
        updates: crate::updates::UpdatePolicy::Never,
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

#[test]
fn failed_wipe_keeps_app_lock_hash_and_reports_error() {
    use crate::bridge;
    use crate::domain::{AppLockTimeout, StatusContent};
    use crate::storage::{ChatStore, SqliteChatStore};
    use crate::whatsapp::core::Core;
    let dir = std::env::temp_dir().join(format!(
        "whatsapp-rune-wipe-failure-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("app.db");
    let store = std::sync::Arc::new(SqliteChatStore::open(&path).unwrap());
    let settings = AppSettings {
        app_lock_hash: Some("$argon2id$fixture".to_owned()),
        app_lock_failed_attempts: 2,
        app_lock_lockout_until: 55,
        app_lock_timeout: AppLockTimeout::OneHour,
        ..AppSettings::default()
    };
    store.save_settings(&settings).unwrap();
    let status = StatusItem {
        id: MessageId::new("status-1"),
        author: UserId::new("15550001111@s.whatsapp.net"),
        author_name: "Ana".into(),
        wire_author: None,
        outgoing: true,
        timestamp: 100,
        content: StatusContent::Text {
            text: "fixture".into(),
            background_argb: 0,
            font: 0,
        },
        viewed: false,
        raw_proto: None,
        audience: None,
    };
    store.upsert_status(&status, None).unwrap();
    let external = rusqlite::Connection::open(&path).unwrap();
    external
        .execute(
            "CREATE TRIGGER fail_status_delete BEFORE DELETE ON status_items
             BEGIN SELECT RAISE(ABORT, 'disk full'); END",
            [],
        )
        .unwrap();
    drop(external);
    let (app, worker) = bridge::channel(None);
    let core = Core::new(store.clone(), worker.sink(), dir.join("cache"));
    std::fs::create_dir_all(&core.media_dir).unwrap();
    let cached = core.media_dir.join("cached.bin");
    std::fs::write(&cached, b"fixture").unwrap();
    assert!(!core.wipe());
    let stored = store.load_settings().unwrap();
    assert_eq!(stored.app_lock_hash.as_deref(), Some("$argon2id$fixture"));
    assert_eq!(stored.app_lock_failed_attempts, 2);
    assert_eq!(stored.app_lock_lockout_until, 55);
    assert_eq!(stored.app_lock_timeout, AppLockTimeout::OneHour);
    assert_eq!(
        core.settings().app_lock_hash.as_deref(),
        Some("$argon2id$fixture")
    );
    assert!(store.get_status(&MessageId::new("status-1")).unwrap().is_some());
    assert!(cached.exists());
    let mut events = Vec::new();
    app.drain_events(&mut events);
    assert!(events.iter().any(|event| matches!(
        event,
        crate::bridge::BackendEvent::Error { message, .. }
            if message == "Couldn't erase local data. Try again."
    )));
    assert!(!events.iter().any(|event| matches!(
        event,
        crate::bridge::BackendEvent::SettingsLoaded(settings)
            if settings.app_lock_hash.is_none()
    )));
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn worker_logout_cancels_a_running_export() {
    use crate::bridge;
    use crate::storage::{ChatStore, SqliteChatStore};
    use crate::whatsapp::{WorkerConfig, run_worker};
    let dir = std::env::temp_dir().join(format!(
        "whatsapp-rune-logout-export-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    let media_dir = dir.join("cache");
    let wa_dir = media_dir.join("wa");
    std::fs::create_dir_all(&wa_dir).unwrap();
    let big = wa_dir.join("big.bin");
    let file = std::fs::File::create(&big).unwrap();
    file.set_len(32 * 1024 * 1024).unwrap();
    drop(file);
    let store = std::sync::Arc::new(SqliteChatStore::open_in_memory().unwrap());
    let chat = ChatId::new("15550001111@s.whatsapp.net");
    store
        .upsert_message(&MessageItem {
            id: MessageId::new("m1"),
            chat_id: chat.clone(),
            sender_id: UserId::new("15550001111@s.whatsapp.net"),
            sender_name: "Ana".into(),
            outgoing: false,
            timestamp: 10,
            seq: 0,
            kind: MessageKind::Image {
                media: MediaMeta {
                    mime_type: "application/octet-stream".into(),
                    local_path: Some(big.clone()),
                    status: MediaStatus::Ready,
                    ..MediaMeta::default()
                },
                caption: None,
            },
            reply_to: None,
            reactions: Vec::new(),
            receipt: ReceiptState::Read,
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
        })
        .unwrap();
    let target = dir.join("export.zip");
    let (app, worker) = bridge::channel(None);
    let config = WorkerConfig {
        session_db_path: dir.join("session.db"),
        media_cache_dir: media_dir.clone(),
        voip_audio: crate::media::unavailable_voip_audio(),
        voip_video: crate::media::unavailable_voip_video(),
        screen_share: crate::media::unavailable_screen_share(),
        updates: crate::updates::UpdatePolicy::Never,
    };
    let handle = tokio::task::spawn_blocking(move || {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(run_worker(config, store, worker));
    });
    assert!(app.send(crate::bridge::UiCommand::ExportChat {
        export_id: 7,
        chat,
        include_media: true,
        path: target.clone(),
    }));
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(5);
    let mut events = Vec::new();
    let mut started = false;
    let mut cancelled = false;
    let mut logout_sent = false;
    while tokio::time::Instant::now() < deadline {
        app.drain_events(&mut events);
        for event in events.drain(..) {
            match event {
                crate::bridge::BackendEvent::ExportProgress { export_id: 7, .. } => {
                    if !logout_sent {
                        started = true;
                        assert!(app.send(crate::bridge::UiCommand::Logout));
                        logout_sent = true;
                    }
                }
                crate::bridge::BackendEvent::ExportFinished {
                    export_id: 7,
                    outcome: crate::domain::ExportOutcome::Cancelled,
                    ..
                } => cancelled = true,
                _ => {}
            }
        }
        if cancelled {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(2)).await;
    }
    assert!(started, "export never reported progress");
    assert!(cancelled, "logout did not cancel the running export");
    assert!(!target.exists());
    assert!(app.send(crate::bridge::UiCommand::Shutdown));
    handle.await.unwrap();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn wipe_clears_sticker_catalog_and_removes_files_on_disk() {
    use crate::bridge;
    use crate::media::stickers::{STICKERS_DIR, StickerCatalog};
    use crate::storage::SqliteChatStore;
    use crate::whatsapp::core::Core;

    let dir = std::env::temp_dir().join(format!(
        "whatsapp-rune-sticker-wipe-{}-{}",
        std::process::id(),
        crate::whatsapp::core::now()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    let cache_dir = dir.join("cache");
    let stickers_dir = cache_dir.join(STICKERS_DIR);
    std::fs::create_dir_all(&stickers_dir).unwrap();
    let sticker_file = stickers_dir.join("sample.webp");
    std::fs::write(&sticker_file, b"RIFF0000WEBP").unwrap();

    let store = std::sync::Arc::new(SqliteChatStore::open_in_memory().unwrap());
    let (_app, worker) = bridge::channel(None);
    let core = Core::new(store, worker.sink(), cache_dir.clone());
    core.update_sticker_catalog(|catalog| {
        catalog.record_sent("hash-1", sticker_file.clone(), 100, Some(64), Some(64))
    });
    assert_eq!(core.sticker_entries().len(), 1);
    assert!(StickerCatalog::file_path(&cache_dir).exists());
    assert!(sticker_file.exists());

    assert!(core.wipe());
    assert!(core.sticker_entries().is_empty());
    assert!(!StickerCatalog::file_path(&cache_dir).exists());
    assert!(!stickers_dir.exists());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn ensure_account_owner_preserves_same_account_and_wipes_on_switch() {
    use crate::bridge::{self, BackendEvent};
    use crate::domain::{ChatKind, ChatSummary};
    use crate::media::StickerCatalog;
    use crate::storage::{AccountOwner, ChatStore, SqliteChatStore};
    use crate::whatsapp::core::Core;
    use crate::whatsapp::jid;

    let dir = std::env::temp_dir().join(format!(
        "whatsapp-rune-owner-switch-{}-{}",
        std::process::id(),
        crate::whatsapp::core::now()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    let cache_dir = dir.join("cache");
    let store = std::sync::Arc::new(SqliteChatStore::open(dir.join("app.db")).unwrap());
    let (app, worker) = bridge::channel(None);
    let core = Core::new(store.clone(), worker.sink(), cache_dir.clone());

    let pn_a = jid::parse("15550001111@s.whatsapp.net").unwrap();
    let pn_a_dev = jid::parse("15550001111:3@s.whatsapp.net").unwrap();
    let pn_a_new = jid::parse("15550003333@s.whatsapp.net").unwrap();
    let lid_a = jid::parse("100000000000001@lid").unwrap();
    let pn_b = jid::parse("15550002222@s.whatsapp.net").unwrap();
    let lid_b = jid::parse("100000000000002@lid").unwrap();

    use crate::whatsapp::core::AccountOwnerOutcome;
    assert_eq!(
        core.ensure_account_owner(Some(&pn_a), Some(&lid_a)),
        AccountOwnerOutcome::Matched
    );
    assert_eq!(
        store.get_account_owner().unwrap(),
        Some(AccountOwner {
            pn: Some("15550001111@s.whatsapp.net".into()),
            lid: Some("100000000000001@lid".into()),
        })
    );

    let chat_id = ChatId::new("15559990000@s.whatsapp.net");
    store
        .upsert_chat(&ChatSummary {
            id: chat_id.clone(),
            kind: ChatKind::Direct,
            title: "Friend".into(),
            avatar_path: None,
            initials: "F".into(),
            last_message_preview: "old account".into(),
            last_mentions: Vec::new(),
            last_sender: None,
            last_media: None,
            last_message_ts: 100,
            last_message_outgoing: false,
            last_receipt: None,
            unread_count: 0,
            pinned: false,
            muted_until: None,
            archived: false,
            typing_users: Vec::new(),
            ephemeral_expiration: 0,
            pinned_message_id: None,
            pinned_until: None,
            favorite: false,
            locked: false,
            label_ids: Vec::new(),
            notify_for: Default::default(),
            pinned_messages: Vec::new(),
        })
        .unwrap();
    core.update_sticker_catalog(|catalog| {
        catalog.record_sent("hash-a", cache_dir.join("stickers/a.webp"), 100, None, None)
    });

    assert_eq!(
        core.ensure_account_owner(Some(&pn_a_dev), None),
        AccountOwnerOutcome::Matched
    );
    assert!(store.get_chat(&chat_id).unwrap().is_some());
    assert_eq!(
        core.ensure_account_owner(Some(&pn_a_new), Some(&lid_a)),
        AccountOwnerOutcome::Matched
    );
    assert!(store.get_chat(&chat_id).unwrap().is_some());
    assert_eq!(
        store.get_account_owner().unwrap(),
        Some(AccountOwner {
            pn: Some("15550003333@s.whatsapp.net".into()),
            lid: Some("100000000000001@lid".into()),
        })
    );

    let mut events = Vec::new();
    app.drain_events(&mut events);
    assert_eq!(
        core.ensure_account_owner(Some(&pn_b), Some(&lid_b)),
        AccountOwnerOutcome::Switched
    );
    assert!(store.get_chat(&chat_id).unwrap().is_none());
    assert!(core.sticker_entries().is_empty());
    assert!(!StickerCatalog::file_path(&cache_dir).exists());
    assert_eq!(
        store.get_account_owner().unwrap(),
        Some(AccountOwner {
            pn: Some("15550002222@s.whatsapp.net".into()),
            lid: Some("100000000000002@lid".into()),
        })
    );
    assert_eq!(core.own().pn.as_deref(), Some("15550002222@s.whatsapp.net"));
    assert_eq!(core.own().lid.as_deref(), Some("100000000000002@lid"));
    app.drain_events(&mut events);
    let logged_out_idx = events
        .iter()
        .position(|e| matches!(e, BackendEvent::LoggedOut))
        .expect("LoggedOut event");
    let own_idx = events
        .iter()
        .position(|e| matches!(e, BackendEvent::OwnUserLoaded(id) if id.as_str() == "15550002222@s.whatsapp.net"))
        .expect("OwnUserLoaded event for new account");
    assert!(logged_out_idx < own_idx);
    let _ = std::fs::remove_dir_all(&dir);
}
