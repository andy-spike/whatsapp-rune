use super::tests::{sample_chat, test_worker};
use super::*;
use crate::storage::OfflineActionKind;
use crate::whatsapp::test_support::*;
use whatsapp_rust::types::events::{PairingQrCode, ServerAck};

fn temp_dir(prefix: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "{prefix}-{}-{}",
        std::process::id(),
        super::core::now()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[tokio::test]
async fn pump_skips_stale_qr_before_pair_success_under_account_switch_quarantine() {
    let dir = temp_dir("wr-w5-h2-pump");
    let app_db = dir.join("app.db");
    let store = Arc::new(SqliteChatStore::open(&app_db).unwrap());
    let (_app, bridge_worker) = bridge::channel(None);
    let core = Arc::new(Core::new(store, bridge_worker.sink(), dir.join("cache")));
    let pn_a = jid::parse("15550001111@s.whatsapp.net").unwrap();
    let lid_a = jid::parse("100000000000001@lid").unwrap();
    let pn_b = jid::parse("15550002222@s.whatsapp.net").unwrap();
    let lid_b = jid::parse("100000000000002@lid").unwrap();
    core.ensure_account_owner(Some(&pn_a), Some(&lid_a));

    let (event_tx, event_rx) = mpsc::unbounded_channel();
    let forward = Forward(event_tx, core.clone());
    forward.handle_event(Arc::new(Event::PairingQrCode(
        PairingQrCode::builder()
            .code("qr-stale".into())
            .timeout(Duration::from_secs(60))
            .build(),
    )));
    forward.handle_event(Arc::new(Event::PairSuccess(
        whatsapp_rust::types::events::PairSuccess::builder()
            .id(pn_b)
            .lid(lid_b)
            .business_name(String::new())
            .platform(String::new())
            .build(),
    )));
    assert!(core.is_quarantined());

    let wa_db = dir.join("wa.db");
    let backend = SqliteStore::open(wa_db.to_str().unwrap()).await.unwrap();
    let client = Bot::builder()
        .with_backend(backend)
        .build()
        .await
        .unwrap()
        .client();
    let (_stop_tx, stop_rx) = oneshot::channel();
    let (sig_tx, mut sig_rx) = mpsc::unbounded_channel();
    let session_epoch = core.wipe_epoch();
    pump(
        core.clone(),
        client,
        event_rx,
        stop_rx,
        1,
        session_epoch,
        sig_tx,
    )
    .await;
    let (_, signal) = sig_rx
        .recv()
        .await
        .expect("expected AccountSwitchConfirmRequired");
    assert!(matches!(
        signal,
        Signal::AccountSwitchConfirmRequired { prompt, .. }
            if prompt.previous_label == "+•••1111" && prompt.new_label == "+•••2222"
    ));

    let (event_tx2, event_rx2) = mpsc::unbounded_channel();
    let _ = event_tx2.send(Arc::new(Event::PairSuccess(
        whatsapp_rust::types::events::PairSuccess::builder()
            .id(jid::parse("15550003333@s.whatsapp.net").unwrap())
            .lid(jid::parse("100000000000003@lid").unwrap())
            .business_name(String::new())
            .platform(String::new())
            .build(),
    )));
    let (_stop_tx2, stop_rx2) = oneshot::channel();
    let (sig_tx2, mut sig_rx2) = mpsc::unbounded_channel();
    let stale_epoch = core.wipe_epoch();
    let _ = core.fence_for_wipe();
    let wa_db2 = dir.join("wa2.db");
    let backend2 = SqliteStore::open(wa_db2.to_str().unwrap()).await.unwrap();
    let client2 = Bot::builder()
        .with_backend(backend2)
        .build()
        .await
        .unwrap()
        .client();
    pump(core, client2, event_rx2, stop_rx2, 2, stale_epoch, sig_tx2).await;
    assert!(sig_rx2.try_recv().is_err());
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn spawn_blocking_read_holds_wipe_barrier_and_skips_when_quarantined() {
    let dir = temp_dir("wr-w5-h5-read-barrier");
    let store = Arc::new(SqliteChatStore::open_in_memory().unwrap());
    let (_app, bridge_worker) = bridge::channel(None);
    let core = Arc::new(Core::new(store, bridge_worker.sink(), dir.join("cache")));
    let mut worker = test_worker(core.clone(), dir.join("session.db"));

    let (entered_tx, entered_rx) = tokio::sync::oneshot::channel();
    let (release_tx, release_rx) = std::sync::mpsc::channel();
    worker.spawn_blocking_read(move || {
        let _ = entered_tx.send(());
        let _ = release_rx.recv();
    });
    entered_rx.await.unwrap();
    let check_core = core.clone();
    let drained = tokio::task::spawn_blocking(move || {
        check_core.wait_for_blocking_db_work(Duration::from_millis(40))
    })
    .await
    .unwrap();
    assert!(!drained);
    let _ = release_tx.send(());
    let wait_core = core.clone();
    assert!(
        tokio::task::spawn_blocking(move || {
            wait_core.wait_for_blocking_db_work(Duration::from_secs(2))
        })
        .await
        .unwrap()
    );

    let ran = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let ran_c = ran.clone();
    core.set_quarantined(true);
    worker.spawn_blocking_read(move || {
        ran_c.store(true, Ordering::Release);
    });
    worker.tasks.shutdown().await;
    assert!(!ran.load(Ordering::Acquire));

    worker.bg_tasks.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn server_ack_clears_offline_send_and_disconnect_requeues_only_raw_pending() {
    let dir = temp_dir("wr-w5-h1-h6-acks");
    let store = Arc::new(SqliteChatStore::open_in_memory().unwrap());
    let (_app, bridge_worker) = bridge::channel(None);
    let core = Arc::new(Core::new(store.clone(), bridge_worker.sink(), dir.join("cache")));
    let mut worker = test_worker(core.clone(), dir.join("session.db"));
    let chat = ChatId::new(ANA);
    store.upsert_chat(&sample_chat(&chat, "acks")).unwrap();

    let make_out = |id: &str, receipt: ReceiptState| MessageItem {
        id: MessageId::new(id),
        chat_id: chat.clone(),
        sender_id: UserId::new("me"),
        sender_name: "You".into(),
        outgoing: true,
        timestamp: 100,
        seq: 0,
        kind: MessageKind::Text(id.into()),
        reply_to: None,
        reactions: Vec::new(),
        receipt,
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

    let m_ack = make_out("ACK-OK", ReceiptState::Pending);
    store.upsert_message(&m_ack).unwrap();
    store
        .enqueue_offline_action(
            &chat,
            &OfflineActionKind::SendMessage {
                message_id: m_ack.id.clone(),
                handed_to_socket: false,
            },
            100,
        )
        .unwrap();
    lock(&core.sending).insert("ACK-OK".into(), chat.clone());
    ingest::server_ack(
        &core,
        &ServerAck::builder()
            .id("ACK-OK".into())
            .class("message".into())
            .from(jid::parse(ANA).unwrap())
            .timestamp(whatsapp_rust::time::from_secs_or_now(200))
            .build(),
    );
    assert_eq!(
        store.get_message(&chat, &m_ack.id).unwrap().unwrap().receipt,
        ReceiptState::Sent
    );
    assert!(!store.has_queued_offline_send(&chat, &m_ack.id).unwrap());

    let m_err = make_out("ACK-ERR", ReceiptState::Pending);
    store.upsert_message(&m_err).unwrap();
    store
        .enqueue_offline_action(
            &chat,
            &OfflineActionKind::SendMessage {
                message_id: m_err.id.clone(),
                handed_to_socket: false,
            },
            100,
        )
        .unwrap();
    lock(&core.sending).insert("ACK-ERR".into(), chat.clone());
    ingest::server_ack(
        &core,
        &ServerAck::builder()
            .id("ACK-ERR".into())
            .class("message".into())
            .from(jid::parse(ANA).unwrap())
            .error("403".into())
            .build(),
    );
    assert_eq!(
        store.get_message(&chat, &m_err.id).unwrap().unwrap().receipt,
        ReceiptState::Failed
    );
    assert!(!store.has_queued_offline_send(&chat, &m_err.id).unwrap());

    let m_requeue = make_out("REQ-RAW", ReceiptState::Pending);
    let m_no_raw = make_out("NO-RAW", ReceiptState::Pending);
    let m_sent = make_out("ALREADY-SENT", ReceiptState::Sent);
    store.upsert_message(&m_requeue).unwrap();
    store.set_raw_message(&chat, &m_requeue.id, b"raw-bytes").unwrap();
    store.upsert_message(&m_no_raw).unwrap();
    store.upsert_message(&m_sent).unwrap();
    lock(&core.sending).insert("REQ-RAW".into(), chat.clone());
    lock(&core.sending).insert("NO-RAW".into(), chat.clone());
    lock(&core.sending).insert("ALREADY-SENT".into(), chat.clone());

    worker.signal(Signal::Disconnected).await;

    assert_eq!(
        store
            .get_message(&chat, &m_requeue.id)
            .unwrap()
            .unwrap()
            .receipt,
        ReceiptState::Pending
    );
    assert!(store.has_queued_offline_send(&chat, &m_requeue.id).unwrap());
    assert_eq!(
        store.queued_offline_send_state(&chat, &m_requeue.id).unwrap(),
        Some(true)
    );
    assert_eq!(
        store
            .get_message(&chat, &m_no_raw.id)
            .unwrap()
            .unwrap()
            .receipt,
        ReceiptState::Failed
    );
    assert!(!store.has_queued_offline_send(&chat, &m_no_raw.id).unwrap());
    assert_eq!(
        store.get_message(&chat, &m_sent.id).unwrap().unwrap().receipt,
        ReceiptState::Sent
    );
    assert!(!store.has_queued_offline_send(&chat, &m_sent.id).unwrap());

    worker.bg_tasks.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn process_event_emits_app_state_storage_failed_on_db_error() {
    let dir = temp_dir("wr-w5-m3-app-state-err");
    let app_db = dir.join("app.db");
    let store = Arc::new(SqliteChatStore::open(&app_db).unwrap());
    let (_app, bridge_worker) = bridge::channel(None);
    let core = Arc::new(Core::new(store.clone(), bridge_worker.sink(), dir.join("cache")));
    let chat = ChatId::new(ANA);
    store.upsert_chat(&sample_chat(&chat, "pin")).unwrap();
    let conn = rusqlite::Connection::open(&app_db).unwrap();
    conn.execute(
        "CREATE TRIGGER fail_pin_update BEFORE UPDATE ON chats
         BEGIN SELECT RAISE(ABORT, 'disk full'); END",
        [],
    )
    .unwrap();
    drop(conn);

    let mut pin_action = wa::sync_action_value::PinAction::default();
    pin_action.pinned = Some(true);
    let event = Arc::new(Event::PinUpdate(
        whatsapp_rust::types::events::PinUpdate::builder()
            .jid(jid::parse(ANA).unwrap())
            .action(Box::new(pin_action))
            .timestamp(whatsapp_rust::time::from_secs_or_now(100))
            .from_full_sync(false)
            .build(),
    ));
    let signals = process_event(&core, event).await;
    assert!(signals.contains(&Signal::AppStateStorageFailed));

    let mut worker = test_worker(core, dir.join("session.db"));
    worker.signal(Signal::AppStateStorageFailed).await;
    assert_eq!(worker.app_state_sync, AppStateSyncHealth::NeedsResync);
    assert!(store.get_app_state_needs_resync().unwrap());

    worker.bg_tasks.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn startup_housekeeping_finishes_pending_wipe_and_clears_flag() {
    let dir = temp_dir("wr-w5-l3-wipe-pending");
    let app_db = dir.join("app.db");
    let store = Arc::new(SqliteChatStore::open(&app_db).unwrap());
    let (_app, bridge_worker) = bridge::channel(None);
    let core = Core::new(store.clone(), bridge_worker.sink(), dir.join("cache"));

    std::fs::create_dir_all(&core.media_dir).unwrap();
    let media_file = core.media_dir.join("leftover.jpg");
    std::fs::write(&media_file, b"leftover").unwrap();
    let stickers_dir = core.cache_dir.join(crate::media::stickers::STICKERS_DIR);
    std::fs::create_dir_all(&stickers_dir).unwrap();
    let sticker_file = stickers_dir.join("s.webp");
    std::fs::write(&sticker_file, b"sticker").unwrap();
    let tmp_dir = core.cache_dir.join("tmp-leftover");
    std::fs::create_dir_all(&tmp_dir).unwrap();
    let tmp_file = tmp_dir.join("chunk.bin");
    std::fs::write(&tmp_file, b"tmp").unwrap();

    store
        .set_wipe_flags(crate::storage::WipeFlags {
            wipe_media: true,
            ..Default::default()
        })
        .unwrap();
    startup_housekeeping(&core);

    assert!(!media_file.exists());
    assert!(!sticker_file.exists());
    assert!(!tmp_dir.exists());
    assert!(core.media_dir.is_dir());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            std::fs::metadata(&core.media_dir)
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o700
        );
    }
    assert!(!store.get_wipe_flags().unwrap().wipe_media);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn finish_pending_wipe_before_init_respects_wipe_session_and_sanitizes_settings() {
    use crate::domain::AppSettings;
    use crate::media::StickerCatalog;

    let dir = temp_dir("wr-w6b1-pending-wipe");
    let app_db = dir.join("app.db");
    let cache = dir.join("cache");
    let media_dir = cache.join("wa");
    let session_db = dir.join("session.db");
    let store = Arc::new(SqliteChatStore::open(&app_db).unwrap());

    for suffix in ["", "-wal", "-shm", "-journal"] {
        let mut file = session_db.as_os_str().to_owned();
        file.push(suffix);
        std::fs::write(&file, b"session").unwrap();
    }
    std::fs::create_dir_all(&media_dir).unwrap();
    std::fs::write(media_dir.join("m.jpg"), b"media").unwrap();
    let stickers_dir = cache.join(crate::media::stickers::STICKERS_DIR);
    std::fs::create_dir_all(&stickers_dir).unwrap();
    std::fs::write(stickers_dir.join("s.webp"), b"sticker").unwrap();
    std::fs::write(StickerCatalog::file_path(&cache), b"{\"entries\":[]}").unwrap();
    std::fs::create_dir_all(cache.join("video-posters")).unwrap();
    std::fs::write(cache.join("video-posters/v.jpg"), b"poster").unwrap();
    std::fs::create_dir_all(cache.join("paste")).unwrap();
    std::fs::write(cache.join("paste/p.png"), b"paste").unwrap();
    std::fs::create_dir_all(cache.join("tmp-abc")).unwrap();
    std::fs::write(cache.join("tmp-abc/f.bin"), b"tmp").unwrap();

    let dirty = AppSettings {
        app_lock_hash: Some("$argon2id$secret".into()),
        chat_lock_passcode_hash: Some("chat-hash".into()),
        chat_lock_passcode_salt: Some("chat-salt".into()),
        chat_lock_failed_attempts: 5,
        chat_lock_lockout_until: 999_999,
        notification_sound: false,
        ..AppSettings::default()
    };
    store.save_settings(&dirty).unwrap();
    store.clear_account_data().unwrap();
    let flags = store.get_wipe_flags().unwrap();
    assert_eq!((flags.wipe_media, flags.wipe_session), (true, true));
    let conn = rusqlite::Connection::open(&app_db).unwrap();
    conn.execute(
        "INSERT OR REPLACE INTO settings (id, json) VALUES (1, ?1)",
        [serde_json::to_string(&dirty).unwrap()],
    )
    .unwrap();
    drop(conn);
    store.begin_logout_wipe().unwrap();

    assert!(core::finish_pending_wipe_before_init(store.as_ref(), &cache, &session_db));

    for suffix in ["", "-wal", "-shm", "-journal"] {
        let mut file = session_db.as_os_str().to_owned();
        file.push(suffix);
        assert!(!Path::new(&file).exists());
    }
    assert!(!media_dir.join("m.jpg").exists());
    assert!(!stickers_dir.exists());
    assert!(!StickerCatalog::file_path(&cache).exists());
    assert!(!cache.join("video-posters").exists());
    assert!(!cache.join("paste").exists());
    assert!(!cache.join("tmp-abc").exists());
    assert!(media_dir.is_dir());
    let loaded = store.load_settings().unwrap();
    assert_eq!(loaded.app_lock_hash, None);
    assert_eq!(loaded.chat_lock_passcode_hash, None);
    assert_eq!(loaded.chat_lock_passcode_salt, None);
    assert_eq!(loaded.chat_lock_failed_attempts, 0);
    assert_eq!(loaded.chat_lock_lockout_until, 0);
    assert!(!loaded.notification_sound);
    assert!(!store.get_wipe_flags().unwrap().any());

    for suffix in ["", "-wal", "-shm"] {
        let mut file = session_db.as_os_str().to_owned();
        file.push(suffix);
        std::fs::write(&file, b"new-session").unwrap();
    }
    std::fs::write(media_dir.join("m2.jpg"), b"media2").unwrap();
    std::fs::write(StickerCatalog::file_path(&cache), b"{\"entries\":[]}").unwrap();
    store.save_settings(&dirty).unwrap();
    store.clear_account_data_keeping_session().unwrap();
    let flags = store.get_wipe_flags().unwrap();
    assert_eq!((flags.wipe_media, flags.wipe_session), (true, false));

    core::finish_pending_wipe_before_init(store.as_ref(), &cache, &session_db);

    for suffix in ["", "-wal", "-shm"] {
        let mut file = session_db.as_os_str().to_owned();
        file.push(suffix);
        assert!(Path::new(&file).exists());
    }
    assert!(!media_dir.join("m2.jpg").exists());
    assert!(!StickerCatalog::file_path(&cache).exists());
    let loaded = store.load_settings().unwrap();
    assert_eq!(loaded.app_lock_hash, None);
    assert_eq!(loaded.chat_lock_failed_attempts, 0);
    assert_eq!(loaded.chat_lock_lockout_until, 0);
    assert!(!store.get_wipe_flags().unwrap().any());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn wipe_with_session_resets_chat_lock_clears_settings_error_and_offline_claims() {
    use crate::domain::AppSettings;

    let dir = temp_dir("wr-w6b1-wipe-session");
    let app_db = dir.join("app.db");
    let cache = dir.join("cache");
    let session_db = dir.join("session.db");
    let store = Arc::new(SqliteChatStore::open(&app_db).unwrap());
    let conn = rusqlite::Connection::open(&app_db).unwrap();
    conn.execute(
        "INSERT OR REPLACE INTO settings (id, json) VALUES (1, ?1)",
        ["{not-json"],
    )
    .unwrap();
    drop(conn);

    let (app, bridge_worker) = bridge::channel(None);
    let core = Arc::new(Core::new(store.clone(), bridge_worker.sink(), cache));
    assert!(core.settings_load_error().is_some());

    let guard = core.claim_offline_id(42);
    assert!(core.is_offline_id_claimed(42));
    assert!(core.wipe_with_session(None));
    assert!(!core.is_offline_id_claimed(42));
    drop(guard);
    assert!(core.settings_load_error().is_none());

    let mut events = Vec::new();
    app.drain_events(&mut events);
    assert!(
        events
            .iter()
            .any(|e| matches!(e, BackendEvent::SettingsLoaded(_)))
    );

    std::fs::write(&session_db, b"session").unwrap();
    core.set_settings(AppSettings {
        chat_lock_passcode_hash: Some("hash".into()),
        chat_lock_passcode_salt: Some("salt".into()),
        chat_lock_failed_attempts: 6,
        chat_lock_lockout_until: 777_777,
        ..AppSettings::default()
    });
    assert!(core.wipe_with_session(Some(&session_db)));
    assert!(!session_db.exists());
    let loaded = store.load_settings().unwrap();
    assert_eq!(loaded.chat_lock_passcode_hash, None);
    assert_eq!(loaded.chat_lock_passcode_salt, None);
    assert_eq!(loaded.chat_lock_failed_attempts, 0);
    assert_eq!(loaded.chat_lock_lockout_until, 0);
    assert!(core.settings_load_error().is_none());
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn identities_helpers_refuse_writes_after_advance_wipe_epoch() {
    use whatsapp_rust::types::message::MessageInfo;
    use whatsapp_rust::wacore::types::LearningSource;

    let dir = temp_dir("wr-w6b1-id-fence");
    let app_db = dir.join("app.db");
    let wa_db = dir.join("wa.db");
    let store = Arc::new(SqliteChatStore::open(&app_db).unwrap());
    let (_app, bridge_worker) = bridge::channel(None);
    let core = Arc::new(Core::new(store, bridge_worker.sink(), dir.join("cache")));
    let backend = SqliteStore::open(wa_db.to_str().unwrap()).await.unwrap();
    let client = Bot::builder()
        .with_backend(backend)
        .build()
        .await
        .unwrap()
        .client();
    let lid_user = "100000000000099";
    let pn_user = "15550009999";
    let lid = jid::parse(&format!("{lid_user}@lid")).unwrap();
    client
        .add_lid_pn_mapping(lid_user, pn_user, LearningSource::Usync)
        .await
        .unwrap();

    let stale_epoch = core.wipe_epoch();
    core.advance_wipe_epoch();
    identities::learn_lid(&core, &client, &lid, stale_epoch).await;
    assert!(!core.knows_lid(&lid.to_non_ad_string()));

    let inbound = InboundMessage::builder()
        .info(Arc::new(MessageInfo {
            source: whatsapp_rust::types::message::MessageSource {
                chat: lid.clone(),
                sender: lid.clone(),
                ..Default::default()
            },
            ..Default::default()
        }))
        .message(Arc::new(wa::Message::default()))
        .build();
    learn_batch_identities(&core, &client, &[inbound], stale_epoch).await;
    assert!(!core.knows_lid(&lid.to_non_ad_string()));

    let current_epoch = core.wipe_epoch();
    identities::learn_lid(&core, &client, &lid, current_epoch).await;
    assert!(core.knows_lid(&lid.to_non_ad_string()));

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn recovery_preserves_last_integrity_check_across_load_and_backup() {
    let dir = temp_dir("wr-w6b1-integrity");
    let app_db = dir.join("app.db");
    let store = Arc::new(SqliteChatStore::open(&app_db).unwrap());
    let (app, bridge_worker) = bridge::channel(None);
    let core = Core::new(store, bridge_worker.sink(), dir.join("cache"));

    let conn = rusqlite::Connection::open(&app_db).unwrap();
    conn.execute_batch(
        "CREATE INDEX idx_corrupt_probe ON chats(title);
         PRAGMA writable_schema = ON;
         UPDATE sqlite_schema SET rootpage = 999999 WHERE name = 'idx_corrupt_probe';
         PRAGMA writable_schema = RESET;",
    )
    .unwrap();
    let schema_version: i64 = conn
        .query_row("PRAGMA schema_version", [], |row| row.get(0))
        .unwrap();
    conn.execute_batch(&format!("PRAGMA schema_version = {};", schema_version + 1))
        .unwrap();
    drop(conn);

    actions::check_database_integrity(&core);
    let mut events = Vec::new();
    app.drain_events(&mut events);
    let failed_health = events
        .iter()
        .find_map(|event| match event {
            BackendEvent::DatabaseHealthLoaded(health) => Some(health.clone()),
            _ => None,
        })
        .expect("expected DatabaseHealthLoaded after integrity check");
    assert!(!failed_health.integrity_ok);
    assert!(failed_health.detail.is_some());
    assert!(failed_health.last_checked_at.is_some());

    actions::load_database_health(&core);
    app.drain_events(&mut events);
    let reloaded = events
        .iter()
        .find_map(|event| match event {
            BackendEvent::DatabaseHealthLoaded(health) => Some(health.clone()),
            _ => None,
        })
        .expect("expected DatabaseHealthLoaded after load_database_health");
    assert!(!reloaded.integrity_ok);
    assert_eq!(reloaded.detail, failed_health.detail);
    assert_eq!(reloaded.last_checked_at, failed_health.last_checked_at);

    actions::create_database_backup(&core);
    app.drain_events(&mut events);
    let after_backup = events
        .iter()
        .find_map(|event| match event {
            BackendEvent::DatabaseHealthLoaded(health) => Some(health.clone()),
            _ => None,
        })
        .expect("expected DatabaseHealthLoaded after create_database_backup");
    assert!(!after_backup.integrity_ok);
    assert_eq!(after_backup.detail, failed_health.detail);
    assert_eq!(after_backup.last_checked_at, failed_health.last_checked_at);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn notifications_never_leak_view_once_captions() {
    let dir = temp_dir("wr-w6b1-notif-vo");
    let store = Arc::new(SqliteChatStore::open_in_memory().unwrap());
    let (_app, bridge_worker) = bridge::channel(None);
    let core = Core::new(store, bridge_worker.sink(), dir.join("cache"));
    let chat = ChatId::new(ANA);
    let summary = sample_chat(&chat, "Ana");
    let ts = super::core::now();

    let vo_image = MessageItem {
        id: MessageId::new("VO-IMG"),
        chat_id: chat.clone(),
        sender_id: UserId::new(ANA),
        sender_name: "Ana".into(),
        outgoing: false,
        timestamp: ts,
        seq: 0,
        kind: MessageKind::Image {
            media: MediaMeta {
                mime_type: "image/jpeg".into(),
                local_path: None,
                status: MediaStatus::NotDownloaded,
                thumbnail_path: None,
                size_bytes: None,
                width: None,
                height: None,
                remote_ref: None,
            },
            caption: Some("TOP SECRET CAPTION".into()),
        },
        reply_to: None,
        reactions: Vec::new(),
        receipt: ReceiptState::Read,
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
    let msg_notif =
        crate::whatsapp::notifications::message_payload(&core, &summary, &vo_image, "Ana", ts)
            .expect("expected message notification");
    assert_eq!(msg_notif.body, "Photo");
    assert!(!msg_notif.body.contains("TOP SECRET"));

    let mut vo_image_mine = vo_image.clone();
    vo_image_mine.outgoing = true;
    let rxn_notif = crate::whatsapp::notifications::reaction_payload(
        &core,
        &summary,
        &vo_image_mine,
        "Bob",
        "🔥",
        ts,
    )
    .expect("expected reaction notification");
    assert!(rxn_notif.body.contains("Photo"));
    assert!(!rxn_notif.body.contains("TOP SECRET"));

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn worker_drops_stale_epoch_commands_queued_before_draining_logged_out() {
    use crate::domain::{AppSettings, ChatDraft};
    let dir = temp_dir("wr-w7b1-epoch-gate");
    let app_db = dir.join("app.db");
    let store = Arc::new(SqliteChatStore::open(&app_db).unwrap());
    let chat = ChatId::new(ANA);
    store.upsert_chat(&sample_chat(&chat, "old")).unwrap();
    let (app, worker_bridge) = bridge::channel(None);
    let config = WorkerConfig {
        session_db_path: dir.join("session.db"),
        media_cache_dir: dir.join("cache"),
        voip_audio: crate::media::unavailable_voip_audio(),
        voip_video: crate::media::unavailable_voip_video(),
        screen_share: crate::media::unavailable_screen_share(),
        updates: crate::updates::UpdatePolicy::Never,
    };
    let handle = tokio::spawn(run_worker(config, store.clone(), worker_bridge));
    assert!(app.send(UiCommand::Logout));
    assert!(app.send(UiCommand::SendText {
        chat: chat.clone(),
        text: "stale".into(),
        reply_to: None,
        reply_chat: None,
        mentions: Vec::new(),
    }));
    assert!(app.send(UiCommand::SaveDraft {
        chat: chat.clone(),
        draft: Some(ChatDraft {
            text: "stale-draft".into(),
            reply: None,
            mentions: Vec::new(),
            updated_at: 1,
        }),
    }));
    assert!(app.send(UiCommand::UpdateSettings(AppSettings {
        notification_sound: false,
        ..AppSettings::default()
    })));
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut events = Vec::new();
    while !events.iter().any(|e| matches!(e, BackendEvent::LoggedOut)) {
        app.drain_events(&mut events);
        if !events.iter().any(|e| matches!(e, BackendEvent::LoggedOut)) {
            assert!(Instant::now() < deadline, "timed out waiting for LoggedOut");
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }
    assert!(app.send(UiCommand::UpdateSettings(AppSettings {
        notification_preview: false,
        notification_sound: true,
        ..AppSettings::default()
    })));
    assert!(app.send(UiCommand::Shutdown));
    handle.await.unwrap();
    app.drain_events(&mut events);
    assert!(
        !events
            .iter()
            .any(|e| matches!(e, BackendEvent::SettingsLoaded(s) if !s.notification_sound))
    );
    assert!(store.get_chat(&chat).unwrap().is_none());
    assert!(store.list_messages(&chat, None, 10).unwrap().is_empty());
    assert!(store.get_draft(&chat).unwrap().is_none());
    let loaded = store.load_settings().unwrap();
    assert!(!loaded.notification_preview);
    assert!(loaded.notification_sound);
    let _ = std::fs::remove_dir_all(&dir);
}
