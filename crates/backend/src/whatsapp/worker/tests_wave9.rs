use super::tests::{sample_chat, test_worker};
use super::*;
use crate::domain::{AppSettings, MediaMeta, MediaStatus};
use crate::whatsapp::test_support::*;

fn temp_dir(prefix: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "{prefix}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn live_receipt_event(ts: i64, offline: bool) -> Event {
    Event::Receipt(
        whatsapp_rust::types::events::Receipt::builder()
            .source(whatsapp_rust::types::message::MessageSource {
                chat: jid::parse(ANA).unwrap(),
                sender: jid::parse(ANA).unwrap(),
                ..Default::default()
            })
            .message_ids(vec!["R-CLK".into()])
            .timestamp(whatsapp_rust::time::from_secs_or_now(ts))
            .r#type(whatsapp_rust::types::presence::ReceiptType::Delivered)
            .offline(offline)
            .build(),
    )
}

#[tokio::test]
async fn h1_reload_settings_retries_failed_wipe_and_recovers_cleanly() {
    let dir = temp_dir("wr-w9-h1-reload");
    let app_db = dir.join("app.db");
    let session_db = dir.join("session.db");
    let cache = dir.join("cache");
    std::fs::write(&cache, b"not-a-dir").unwrap();
    std::fs::write(&session_db, b"session").unwrap();
    let store = Arc::new(SqliteChatStore::open(&app_db).unwrap());
    store
        .save_settings(&AppSettings {
            app_lock_hash: Some("$argon2id$secret".into()),
            ..AppSettings::default()
        })
        .unwrap();
    let chat = ChatId::new(ANA);
    store.upsert_chat(&sample_chat(&chat, "old")).unwrap();

    let (app, bridge_worker) = bridge::channel(None);
    let core = Arc::new(Core::new(store.clone(), bridge_worker.sink(), cache.clone()));
    core.set_own(jid::parse("15559999999@s.whatsapp.net").as_ref(), None);
    let mut worker = test_worker(core.clone(), session_db);
    worker.open_chat = Some(chat.clone());

    assert!(!worker.user_logout().await);
    assert!(core.is_quarantined());
    assert_eq!(worker.bg_tasks.len(), 1);
    assert!(!core.is_startup_initialized());
    let mut events = Vec::new();
    app.drain_events(&mut events);
    events.clear();

    worker.command(UiCommand::ReloadSettings).await;
    assert!(core.is_quarantined());
    app.drain_events(&mut events);
    assert!(events.iter().any(|e| matches!(
        e,
        BackendEvent::LogoutFailed { message } if message == LOGOUT_WIPE_FAILED_MESSAGE
    )));
    assert!(!events.iter().any(|e| matches!(e, BackendEvent::SettingsLoaded(_))));
    assert!(!events.iter().any(|e| matches!(e, BackendEvent::LoggedOut)));
    events.clear();

    let epoch_before = worker.account_epoch;
    core.set_own(jid::parse("15559999999@s.whatsapp.net").as_ref(), None);
    std::fs::remove_file(&cache).unwrap();
    std::fs::create_dir_all(&cache).unwrap();

    worker.command(UiCommand::ReloadSettings).await;
    assert!(!core.is_quarantined());
    assert!(!store.get_wipe_flags().unwrap().any());
    assert_eq!(worker.account_epoch, epoch_before.wrapping_add(1));
    assert!(worker.open_chat.is_none());
    assert!(core.own().id().is_empty());
    assert!(core.settings().app_lock_hash.is_none());
    assert!(core.is_startup_initialized());
    assert!(worker.bg_tasks.len() >= 5);

    app.drain_events(&mut events);
    assert!(events.iter().any(|e| matches!(
        e,
        BackendEvent::SettingsLoaded(settings) if settings.app_lock_hash.is_none()
    )));
    assert!(events.iter().any(|e| matches!(e, BackendEvent::LoggedOut)));
    assert!(events.iter().any(|e| matches!(
        e,
        BackendEvent::ScheduledMessagesLoaded(items) if items.is_empty()
    )));
    assert!(events.iter().any(|e| matches!(
        e,
        BackendEvent::ChatThemesLoaded(items) if items.is_empty()
    )));
    assert!(events.iter().any(|e| matches!(
        e,
        BackendEvent::ChatsLoaded { filter: ChatFilter::Locked, .. }
    )));

    worker.bg_tasks.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn h1_connect_finishes_pending_wipe_and_runs_unified_completion() {
    let dir = temp_dir("wr-w9-h1-connect");
    let app_db = dir.join("app.db");
    let session_db = dir.join("session.db");
    let cache = dir.join("cache");
    std::fs::write(&cache, b"not-a-dir").unwrap();
    std::fs::write(&session_db, b"session").unwrap();
    let store = Arc::new(SqliteChatStore::open(&app_db).unwrap());
    store
        .save_settings(&AppSettings {
            app_lock_hash: Some("$argon2id$secret".into()),
            ..AppSettings::default()
        })
        .unwrap();
    let chat = ChatId::new(ANA);
    store.upsert_chat(&sample_chat(&chat, "old")).unwrap();

    let (app, bridge_worker) = bridge::channel(None);
    let core = Arc::new(Core::new(store.clone(), bridge_worker.sink(), cache.clone()));
    core.set_own(jid::parse("15559999999@s.whatsapp.net").as_ref(), None);
    let mut worker = test_worker(core.clone(), session_db);
    worker.open_chat = Some(chat);

    assert!(!worker.user_logout().await);
    assert!(core.is_quarantined());
    let mut events = Vec::new();
    app.drain_events(&mut events);
    events.clear();

    std::fs::remove_file(&cache).unwrap();
    std::fs::create_dir_all(&cache).unwrap();
    worker.lifecycle = WorkerPhase::Idle;
    worker.connect().await;

    assert!(!core.is_quarantined());
    assert!(!store.get_wipe_flags().unwrap().any());
    assert_eq!(worker.account_epoch, 1);
    assert!(worker.open_chat.is_none());
    assert!(core.own().id().is_empty());
    assert!(core.settings().app_lock_hash.is_none());
    assert!(core.is_startup_initialized());
    assert!(worker.bg_tasks.len() >= 5);

    app.drain_events(&mut events);
    assert!(events.iter().any(|e| matches!(
        e,
        BackendEvent::SettingsLoaded(settings) if settings.app_lock_hash.is_none()
    )));
    assert!(events.iter().any(|e| matches!(e, BackendEvent::LoggedOut)));
    assert!(events.iter().any(|e| matches!(
        e,
        BackendEvent::ChatsLoaded { filter: ChatFilter::Locked, .. }
    )));

    worker.end_session(false).await;
    worker.bg_tasks.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn h2_cancel_account_switch_and_session_reset_keep_quarantine_until_wipe_clears() {
    let dir = temp_dir("wr-w9-h2-quarantine");
    let app_db = dir.join("app.db");
    let session_db = dir.join("whatsapp.db");
    let cache = dir.join("cache");
    std::fs::write(&cache, b"not-a-dir").unwrap();
    std::fs::write(&session_db, b"account-b-session").unwrap();
    let store = Arc::new(SqliteChatStore::open(&app_db).unwrap());
    let (app, bridge_worker) = bridge::channel(None);
    let core = Arc::new(Core::new(store.clone(), bridge_worker.sink(), cache.clone()));
    let pn_a = jid::parse("15550001111@s.whatsapp.net").unwrap();
    let lid_a = jid::parse("100000000000001@lid").unwrap();
    core.ensure_account_owner(Some(&pn_a), Some(&lid_a));
    let chat = ChatId::new(ANA);
    store.upsert_chat(&sample_chat(&chat, "account A")).unwrap();

    let mut worker = test_worker(core.clone(), session_db.clone());
    core.set_quarantined(true);
    worker.pending_account_switch = Some((
        Some("15550002222@s.whatsapp.net".into()),
        Some("100000000000002@lid".into()),
    ));

    assert!(!worker.apply_account_switch_resolution(true).await);
    assert!(core.is_quarantined());
    assert_eq!(worker.bg_tasks.len(), 1);
    let flags = store.get_wipe_flags().unwrap();
    assert!(!flags.wipe_db);
    assert!(flags.wipe_media);
    assert!(worker.pending_account_switch.is_some());
    let mut events = Vec::new();
    app.drain_events(&mut events);
    assert!(events.iter().any(|e| matches!(
        e,
        BackendEvent::LogoutFailed { message } if message == LOGOUT_WIPE_FAILED_MESSAGE
    )));
    events.clear();

    assert!(!worker.apply_account_switch_resolution(false).await);
    assert!(core.is_quarantined());
    assert!(store.get_wipe_flags().unwrap().wipe_media);
    assert!(worker.pending_account_switch.is_some());
    app.drain_events(&mut events);
    assert!(!events.iter().any(|e| matches!(
        e,
        BackendEvent::Toast { message, .. } if message.contains("Kept your existing local chats")
    )));
    assert!(events.iter().any(|e| matches!(
        e,
        BackendEvent::LogoutFailed { message } if message == LOGOUT_WIPE_FAILED_MESSAGE
    )));
    events.clear();

    worker.prepare_session_reset().await;
    assert!(core.is_quarantined());
    assert!(store.get_wipe_flags().unwrap().wipe_media);
    app.drain_events(&mut events);
    assert!(!events.iter().any(|e| matches!(
        e,
        BackendEvent::Toast { message, .. } if message.contains("local chats were kept")
    )));
    assert!(events.iter().any(|e| matches!(
        e,
        BackendEvent::LogoutFailed { message } if message == LOGOUT_WIPE_FAILED_MESSAGE
    )));
    events.clear();

    std::fs::remove_file(&cache).unwrap();
    std::fs::create_dir_all(&cache).unwrap();
    assert!(!worker.apply_account_switch_resolution(false).await);
    assert!(!core.is_quarantined());
    assert!(!store.get_wipe_flags().unwrap().any());
    assert!(!session_db.exists());
    app.drain_events(&mut events);
    assert!(events.iter().any(|e| matches!(e, BackendEvent::LoggedOut)));
    assert!(!events.iter().any(|e| matches!(
        e,
        BackendEvent::Toast { message, .. } if message.contains("Kept your existing local chats")
    )));

    worker.bg_tasks.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn m1_owner_read_error_does_not_quarantine_and_fenced_persist_batch_returns_false() {
    let dir = temp_dir("wr-w9-m1-owner");
    let app_db = dir.join("app.db");
    let store = Arc::new(SqliteChatStore::open(&app_db).unwrap());
    let (_app, bridge_worker) = bridge::channel(None);
    let core = Arc::new(Core::new(store.clone(), bridge_worker.sink(), dir.join("cache")));
    let conn = rusqlite::Connection::open(&app_db).unwrap();
    conn.execute("DROP TABLE account_meta", []).unwrap();
    drop(conn);

    let (event_tx, _event_rx) = mpsc::unbounded_channel();
    let forward = Forward(event_tx, core.clone());
    let pair = Arc::new(Event::PairSuccess(
        whatsapp_rust::types::events::PairSuccess::builder()
            .id(jid::parse("15550002222@s.whatsapp.net").unwrap())
            .lid(jid::parse("100000000000002@lid").unwrap())
            .business_name(String::new())
            .platform(String::new())
            .build(),
    ));
    forward.handle_event(pair);
    assert!(!core.is_quarantined());

    let inbound = match batch(
        wa::Message::text("fenced"),
        MessageInfo {
            source: MessageSource {
                chat: jid::parse(ANA).unwrap(),
                sender: jid::parse(ANA).unwrap(),
                ..Default::default()
            },
            id: "M1-FENCE".into(),
            ..Default::default()
        },
    ) {
        Event::Messages(b) => b.iter().cloned().collect::<Vec<_>>(),
        _ => unreachable!(),
    };
    core.set_quarantined(true);
    assert!(!ingest::persist_batch(&core, &inbound));
    assert!(
        store
            .get_message(&ChatId::new(ANA), &MessageId::new("M1-FENCE"))
            .unwrap()
            .is_none()
    );

    core.set_quarantined(false);
    assert!(ingest::persist_batch(&core, &inbound));
    assert!(
        store
            .get_message(&ChatId::new(ANA), &MessageId::new("M1-FENCE"))
            .unwrap()
            .is_some()
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn m4_receipts_advancing_outgoing_view_once_scrubs_media_raw_and_caption() {
    let dir = temp_dir("wr-w9-m4-vo");
    let app_db = dir.join("app.db");
    let store = Arc::new(SqliteChatStore::open(&app_db).unwrap());
    let (_app, bridge_worker) = bridge::channel(None);
    let core = Core::new(store.clone(), bridge_worker.sink(), dir.join("cache"));
    let chat = ChatId::new(ANA);
    store.upsert_chat(&sample_chat(&chat, "vo")).unwrap();

    std::fs::create_dir_all(&core.media_dir).unwrap();
    let media_file = core.media_dir.join("out-vo.jpg");
    std::fs::write(&media_file, b"secret-bytes").unwrap();
    let id = MessageId::new("VO-OUT-1");
    let item = MessageItem {
        id: id.clone(),
        chat_id: chat.clone(),
        sender_id: UserId::new("15559999999@s.whatsapp.net"),
        sender_name: "You".into(),
        outgoing: true,
        timestamp: 100,
        seq: 0,
        kind: MessageKind::Image {
            media: MediaMeta {
                mime_type: "image/jpeg".into(),
                local_path: Some(media_file.clone()),
                status: MediaStatus::Ready,
                ..MediaMeta::default()
            },
            caption: Some("secret caption".into()),
        },
        reply_to: None,
        reactions: Vec::new(),
        receipt: ReceiptState::Sent,
        edited: false,
        deleted: false,
        starred: false,
        forwarded: false,
        mentions: Vec::new(),
        view_once: true,
        view_once_opened: false,
        kept: false,
        ephemeral_expiration: 0,
        ephemeral_start: 0,
        link_preview: None,
        label_ids: Vec::new(),
    };
    store.upsert_message(&item).unwrap();
    store.set_raw_message(&chat, &id, b"raw-secret").unwrap();

    core.receipts(&chat, std::slice::from_ref(&id), ReceiptState::Delivered);

    let stored = store.get_message(&chat, &id).unwrap().unwrap();
    assert_eq!(stored.receipt, ReceiptState::Delivered);
    assert!(stored.view_once_opened);
    match stored.kind {
        MessageKind::Image { media, caption } => {
            assert_eq!(media.status, MediaStatus::DeletedPermanently);
            assert!(media.local_path.is_none());
            assert!(caption.is_none());
        }
        other => panic!("unexpected kind: {other:?}"),
    }
    assert!(store.get_raw_message(&chat, &id).unwrap().is_none());
    assert!(!media_file.exists());
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn m5_receipt_event_calibrates_clock_and_ntp_forward_step_updates_offset() {
    let store = Arc::new(SqliteChatStore::open_in_memory().unwrap());
    let (_app, bridge_worker) = bridge::channel(None);
    let dir = temp_dir("wr-w9-m5-clock");
    let core = Arc::new(Core::new(store, bridge_worker.sink(), dir.join("cache")));
    let real = core::now() - 6 * 3_600;

    for offset in [0, 10, 20] {
        let _ = process_event(&core, Arc::new(live_receipt_event(real + offset, true))).await;
    }
    assert!(!core.has_server_clock());

    let _ = process_event(&core, Arc::new(live_receipt_event(real, false))).await;
    let _ = process_event(&core, Arc::new(live_receipt_event(real + 10, false))).await;
    assert!(!core.has_server_clock());
    let _ = process_event(&core, Arc::new(live_receipt_event(real + 20, false))).await;
    assert!(core.has_server_clock());
    assert!((core.effective_now() - (real + 10)).abs() <= 5);

    let now_ts = core::now();
    core.seed_server_clock_for_test(3_600, now_ts, now_ts - 3_600);
    core.observe_live_timestamp(now_ts);
    core.observe_live_timestamp(now_ts + 5);
    core.observe_live_timestamp(now_ts + 10);
    assert!((core.effective_now() - now_ts).abs() <= 15);

    let no_step_core = Core::new(
        Arc::new(SqliteChatStore::open_in_memory().unwrap()),
        bridge::channel(None).1.sink(),
        dir.join("cache-no-step"),
    );
    no_step_core.seed_server_clock_for_test(3_600, now_ts + 3_600, now_ts);
    no_step_core.observe_live_timestamp(now_ts + 3_400);
    no_step_core.observe_live_timestamp(now_ts + 3_405);
    no_step_core.observe_live_timestamp(now_ts + 3_410);
    assert!((no_step_core.effective_now() - (now_ts + 3_600)).abs() <= 15);

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn l3_database_health_integrity_and_backup_respond_during_quarantine() {
    let dir = temp_dir("wr-w9-l3-health");
    let app_db = dir.join("app.db");
    let store = Arc::new(SqliteChatStore::open(&app_db).unwrap());
    let (app, bridge_worker) = bridge::channel(None);
    let core = Arc::new(Core::new(store.clone(), bridge_worker.sink(), dir.join("cache")));
    core.set_quarantined(true);
    let mut worker = test_worker(core, dir.join("session.db"));

    let deadline = Instant::now() + Duration::from_secs(5);
    async fn wait_health(
        app: &bridge::AppBridge,
        deadline: Instant,
    ) -> (crate::domain::DatabaseHealth, Vec<(String, bool)>) {
        let mut health = None;
        let mut toasts = Vec::new();
        while health.is_none() {
            let mut events = Vec::new();
            app.drain_events(&mut events);
            for event in events {
                match event {
                    BackendEvent::DatabaseHealthLoaded(h) => health = Some(h),
                    BackendEvent::Toast { message, is_error } => toasts.push((message, is_error)),
                    _ => {}
                }
            }
            if health.is_none() {
                assert!(Instant::now() < deadline, "timed out waiting for DB health");
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        }
        (health.unwrap(), toasts)
    }

    worker.command(UiCommand::LoadDatabaseHealth).await;
    let (loaded, _) = wait_health(&app, deadline).await;
    assert!(loaded.integrity_ok);
    assert!(loaded.last_checked_at.is_none());

    worker.command(UiCommand::CheckDatabaseIntegrity).await;
    let (checked, _) = wait_health(&app, deadline).await;
    assert!(checked.integrity_ok);
    assert!(checked.last_checked_at.is_some());

    worker.command(UiCommand::CreateDatabaseBackup).await;
    let (after_backup, mut toasts) = wait_health(&app, deadline).await;
    while !toasts.iter().any(|(_, err)| *err) {
        let mut events = Vec::new();
        app.drain_events(&mut events);
        for event in events {
            if let BackendEvent::Toast { message, is_error } = event {
                toasts.push((message, is_error));
            }
        }
        if !toasts.iter().any(|(_, err)| *err) {
            assert!(Instant::now() < deadline, "timed out waiting for backup error toast");
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }
    assert!(after_backup.backups.is_empty());
    assert!(toasts.iter().any(|(message, is_error)| {
        *is_error && message == "Finish erasing the previous account before creating a backup."
    }));

    worker.bg_tasks.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
}
