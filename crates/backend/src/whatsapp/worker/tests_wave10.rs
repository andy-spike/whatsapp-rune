use super::tests::test_worker;
use super::*;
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

#[tokio::test]
async fn h2_connect_with_failing_pending_wipe_does_not_start_session() {
    let dir = temp_dir("wr-w10-h2-fail");
    let app_db = dir.join("app.db");
    let session_db = dir.join("session.db");
    let cache = dir.join("cache");
    std::fs::write(&cache, b"not-a-dir").unwrap();
    let store = Arc::new(SqliteChatStore::open(&app_db).unwrap());
    store
        .set_wipe_flags(crate::storage::WipeFlags {
            wipe_media: true,
            ..Default::default()
        })
        .unwrap();

    let (app, bridge_worker) = bridge::channel(None);
    let core = Arc::new(Core::new(store.clone(), bridge_worker.sink(), cache));
    let mut worker = test_worker(core.clone(), session_db.clone());
    worker.lifecycle = WorkerPhase::Idle;

    worker.connect().await;

    assert!(worker.session.is_none());
    assert!(core.is_quarantined());
    assert!(!session_db.exists());
    assert_eq!(worker.lifecycle, WorkerPhase::Offline);
    let mut events = Vec::new();
    app.drain_events(&mut events);
    assert!(events.iter().any(|e| matches!(
        e,
        BackendEvent::ConnectionChanged(ConnectionState::Disconnected { .. })
    )));
    assert!(events.iter().any(|e| matches!(e, BackendEvent::Error { .. })));
    worker.bg_tasks.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn h2_connect_with_wipe_flag_read_error_quarantines_and_aborts() {
    let dir = temp_dir("wr-w10-h2-readerr");
    let app_db = dir.join("app.db");
    let session_db = dir.join("session.db");
    let cache = dir.join("cache");
    std::fs::create_dir_all(&cache).unwrap();
    let store = Arc::new(SqliteChatStore::open(&app_db).unwrap());
    let conn = rusqlite::Connection::open(&app_db).unwrap();
    conn.execute("DROP TABLE account_meta", []).unwrap();
    drop(conn);

    let (app, bridge_worker) = bridge::channel(None);
    let core = Arc::new(Core::new(store, bridge_worker.sink(), cache));
    let mut worker = test_worker(core.clone(), session_db.clone());
    worker.lifecycle = WorkerPhase::Idle;

    worker.connect().await;

    assert!(worker.session.is_none());
    assert!(core.is_quarantined());
    assert!(!session_db.exists());
    assert_eq!(worker.lifecycle, WorkerPhase::Offline);
    let mut events = Vec::new();
    app.drain_events(&mut events);
    assert!(events.iter().any(|e| matches!(e, BackendEvent::Error { .. })));
    worker.bg_tasks.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn h2_connect_completes_wipe_and_emits_logged_out_before_session_starts() {
    let dir = temp_dir("wr-w10-h2-ok");
    let app_db = dir.join("app.db");
    let session_db = dir.join("session.db");
    let cache = dir.join("cache");
    std::fs::create_dir_all(&cache).unwrap();
    let store = Arc::new(SqliteChatStore::open(&app_db).unwrap());
    store
        .set_wipe_flags(crate::storage::WipeFlags {
            wipe_media: true,
            ..Default::default()
        })
        .unwrap();

    let (app, bridge_worker) = bridge::channel(None);
    let core = Arc::new(Core::new(store.clone(), bridge_worker.sink(), cache));
    core.set_quarantined(true);
    let mut worker = test_worker(core.clone(), session_db);
    worker.lifecycle = WorkerPhase::Idle;

    worker.connect().await;

    assert!(!core.is_quarantined());
    assert!(!store.get_wipe_flags().unwrap().any());
    assert!(worker.session.is_some());
    assert_eq!(worker.account_epoch, 1);
    let mut events = Vec::new();
    app.drain_events(&mut events);
    let logged_out_idx = events
        .iter()
        .position(|e| matches!(e, BackendEvent::LoggedOut))
        .expect("LoggedOut event");
    let linking_idx = events
        .iter()
        .position(|e| matches!(e, BackendEvent::ConnectionChanged(ConnectionState::Linking)))
        .expect("Linking event after SessionStarted");
    assert!(logged_out_idx < linking_idx);

    worker.end_session(false).await;
    worker.bg_tasks.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn l2_signal_account_switched_bumps_epoch_and_orders_logged_out_before_own() {
    let store = Arc::new(SqliteChatStore::open_in_memory().unwrap());
    let (app, bridge_worker) = bridge::channel(None);
    let dir = temp_dir("wr-w10-l2-switch");
    let core = Arc::new(Core::new(store.clone(), bridge_worker.sink(), dir.clone()));
    let pn_a = jid::parse("15550001111@s.whatsapp.net").unwrap();
    let lid_a = jid::parse("100000000000001@lid").unwrap();
    let pn_b = jid::parse("15550002222@s.whatsapp.net").unwrap();
    let lid_b = jid::parse("100000000000002@lid").unwrap();

    assert_eq!(
        core.ensure_account_owner(Some(&pn_a), Some(&lid_a)),
        core::AccountOwnerOutcome::Matched
    );
    let mut events = Vec::new();
    app.drain_events(&mut events);
    events.clear();

    assert_eq!(
        core.ensure_account_owner(Some(&pn_b), Some(&lid_b)),
        core::AccountOwnerOutcome::Switched
    );
    assert_eq!(core.own().pn, None);
    assert_eq!(core.own().lid, None);
    app.drain_events(&mut events);
    assert!(!events.iter().any(|e| matches!(e, BackendEvent::LoggedOut)));
    events.clear();

    let mut worker = test_worker(core.clone(), dir.join("session.db"));
    let epoch_before = worker.account_epoch;
    worker.signal(Signal::AccountSwitched).await;

    assert_eq!(worker.account_epoch, epoch_before.wrapping_add(1));
    assert_eq!(core.own().pn.as_deref(), Some("15550002222@s.whatsapp.net"));
    assert_eq!(core.own().lid.as_deref(), Some("100000000000002@lid"));
    app.drain_events(&mut events);
    let logged_out_idx = events
        .iter()
        .position(|e| matches!(e, BackendEvent::LoggedOut))
        .expect("LoggedOut");
    assert!(events.iter().any(|e| matches!(
        e,
        BackendEvent::ScheduledMessagesLoaded(items) if items.is_empty()
    )));
    assert!(events.iter().any(|e| matches!(
        e,
        BackendEvent::ChatThemesLoaded(items) if items.is_empty()
    )));
    let own_idx = events
        .iter()
        .position(|e| {
            matches!(
                e,
                BackendEvent::OwnUserLoaded(id) if id.as_str() == "15550002222@s.whatsapp.net"
            )
        })
        .expect("OwnUserLoaded");
    assert!(logged_out_idx < own_idx);

    worker.bg_tasks.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn m3_pair_success_owner_read_error_quarantines() {
    let dir = temp_dir("wr-w13-m3-pair-err");
    let app_db = dir.join("app.db");
    let store = Arc::new(SqliteChatStore::open(&app_db).unwrap());
    let (_app, bridge_worker) = bridge::channel(None);
    let core = Arc::new(Core::new(store, bridge_worker.sink(), dir.join("cache")));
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
    assert!(core.is_quarantined());

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn m3_history_durable_rejects_owner_mismatch_and_read_error() {
    let dir = temp_dir("wr-w13-m3-history");
    let app_db = dir.join("app.db");
    let wa_db = dir.join("wa.db");
    let store = Arc::new(SqliteChatStore::open(&app_db).unwrap());
    let (_app, bridge_worker) = bridge::channel(None);
    let core = Arc::new(Core::new(store.clone(), bridge_worker.sink(), dir.join("cache")));
    let pn_a = jid::parse("15550001111@s.whatsapp.net").unwrap();
    let lid_a = jid::parse("100000000000001@lid").unwrap();
    let pn_b = jid::parse("15550002222@s.whatsapp.net").unwrap();
    let lid_b = jid::parse("100000000000002@lid").unwrap();
    assert_eq!(
        core.ensure_account_owner(Some(&pn_a), Some(&lid_a)),
        core::AccountOwnerOutcome::Matched
    );

    let backend = SqliteStore::open(wa_db.to_str().unwrap()).await.unwrap();
    let client = Bot::builder()
        .with_backend(backend)
        .build()
        .await
        .unwrap()
        .client();
    client
        .persistence_manager()
        .modify_device(|device| {
            device.pn = Some(pn_b.clone());
            device.lid = Some(lid_b.clone());
        })
        .await;

    let history_client = Arc::new(std::sync::OnceLock::new());
    let _ = history_client.set(Arc::downgrade(&client));
    let hook = HistoryDurable {
        core: core.clone(),
        client: history_client.clone(),
    };
    let key = HistorySyncKey::new(ANA, ANA, "chunk-m3");
    let meta = HistorySyncMetadata::default();

    assert!(hook.on_notification(&key, &meta, b"notif").await.is_err());
    assert!(core.is_quarantined());
    core.set_quarantined(false);
    assert!(
        hook.on_compressed_chunk(&key, &meta, b"chunk")
            .await
            .is_err()
    );
    assert!(core.is_quarantined());
    assert!(
        store
            .list_pending_staged_history_chunks()
            .unwrap()
            .is_empty()
    );

    let app_db_err = dir.join("app-err.db");
    let err_store = Arc::new(SqliteChatStore::open(&app_db_err).unwrap());
    let (_app2, bridge_worker2) = bridge::channel(None);
    let err_core = Arc::new(Core::new(
        err_store,
        bridge_worker2.sink(),
        dir.join("cache-err"),
    ));
    let conn = rusqlite::Connection::open(&app_db_err).unwrap();
    conn.execute("DROP TABLE account_meta", []).unwrap();
    drop(conn);

    let err_hook = HistoryDurable {
        core: err_core.clone(),
        client: history_client,
    };
    assert!(
        err_hook
            .on_notification(&key, &meta, b"notif")
            .await
            .is_err()
    );
    assert!(err_core.is_quarantined());
    err_core.set_quarantined(false);
    assert!(
        err_hook
            .on_compressed_chunk(&key, &meta, b"chunk")
            .await
            .is_err()
    );
    assert!(err_core.is_quarantined());

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn m3_capped_expiry_sleep_secs_clamps_bounds() {
    assert_eq!(expiry::capped_expiry_sleep_secs(0), 1);
    assert_eq!(expiry::capped_expiry_sleep_secs(1), 1);
    assert_eq!(expiry::capped_expiry_sleep_secs(30), 30);
    assert_eq!(expiry::capped_expiry_sleep_secs(60), 60);
    assert_eq!(expiry::capped_expiry_sleep_secs(61), 60);
    assert_eq!(expiry::capped_expiry_sleep_secs(8 * 3600), 60);
    assert_eq!(expiry::capped_expiry_sleep_secs(u64::MAX), 60);
}

#[tokio::test]
async fn h1_learn_identities_does_not_bind_call_creator_to_caller_pn() {
    let dir = temp_dir("wr-r14-h1-call-id");
    let app_db = dir.join("app.db");
    let wa_db = dir.join("wa.db");
    let store = Arc::new(SqliteChatStore::open(&app_db).unwrap());
    let (_app, bridge_worker) = bridge::channel(None);
    let core = Arc::new(Core::new(store.clone(), bridge_worker.sink(), dir.join("cache")));
    let backend = SqliteStore::open(wa_db.to_str().unwrap()).await.unwrap();
    let client = Bot::builder()
        .with_backend(backend)
        .build()
        .await
        .unwrap()
        .client();
    let epoch = core.wipe_epoch();

    let from_lid = jid::parse("111111111111111@lid").unwrap();
    let victim_creator_lid = jid::parse("222222222222222@lid").unwrap();
    let caller_pn = jid::parse("15550003333@s.whatsapp.net").unwrap();
    let spoofed_offer = Event::IncomingCall(Box::new(
        whatsapp_rust::types::call::IncomingCall::builder()
            .from(from_lid.clone())
            .stanza_id("stanza-spoof".to_owned())
            .timestamp(whatsapp_rust::Timestamp::from_secs(1_700_000_100).unwrap())
            .offline(false)
            .action(whatsapp_rust::types::call::CallAction::Offer {
                call_id: "call-spoof".to_owned(),
                call_creator: victim_creator_lid.clone(),
                caller_pn: Some(caller_pn.clone()),
                caller_country_code: None,
                device_class: None,
                joinable: false,
                is_video: false,
                audio: Vec::new(),
                group_jid: None,
            })
            .build(),
    ));
    identities::learn_identities(&core, &client, &spoofed_offer, epoch).await;
    assert_eq!(core.canonical(&from_lid, None), "15550003333@s.whatsapp.net");
    assert_eq!(
        core.canonical(&victim_creator_lid, None),
        "222222222222222@lid"
    );

    let same_lid = jid::parse("333333333333333@lid").unwrap();
    let matching_pn = jid::parse("15550004444@s.whatsapp.net").unwrap();
    let valid_offer = Event::IncomingCall(Box::new(
        whatsapp_rust::types::call::IncomingCall::builder()
            .from(same_lid.clone())
            .stanza_id("stanza-valid".to_owned())
            .timestamp(whatsapp_rust::Timestamp::from_secs(1_700_000_101).unwrap())
            .offline(false)
            .action(whatsapp_rust::types::call::CallAction::Offer {
                call_id: "call-valid".to_owned(),
                call_creator: same_lid.clone(),
                caller_pn: Some(matching_pn.clone()),
                caller_country_code: None,
                device_class: None,
                joinable: false,
                is_video: false,
                audio: Vec::new(),
                group_jid: None,
            })
            .build(),
    ));
    identities::learn_identities(&core, &client, &valid_offer, epoch).await;
    assert_eq!(core.canonical(&same_lid, None), "15550004444@s.whatsapp.net");

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn opus_m1_learn_identities_conflicting_call_offer_preserves_or_reconciles() {
    let dir = temp_dir("wr-r15-m1-conflict");
    let app_db = dir.join("app.db");
    let wa_db = dir.join("wa.db");
    let store = Arc::new(SqliteChatStore::open(&app_db).unwrap());
    let (_app, bridge_worker) = bridge::channel(None);
    let core = Arc::new(Core::new(store.clone(), bridge_worker.sink(), dir.join("cache")));
    let backend = SqliteStore::open(wa_db.to_str().unwrap()).await.unwrap();
    let client = Bot::builder()
        .with_backend(backend)
        .build()
        .await
        .unwrap()
        .client();
    let epoch = core.wipe_epoch();

    let known_lid = jid::parse("444444444444444@lid").unwrap();
    let known_pn = jid::parse("15550001111@s.whatsapp.net").unwrap();
    let spoof_pn = jid::parse("15550002222@s.whatsapp.net").unwrap();
    let auth_pn = jid::parse("15550003333@s.whatsapp.net").unwrap();
    core.learn(&known_lid, &known_pn);

    let make_offer = |id: &str, from: &whatsapp_rust::Jid, pn: &whatsapp_rust::Jid| {
        Event::IncomingCall(Box::new(
            whatsapp_rust::types::call::IncomingCall::builder()
                .from(from.clone())
                .stanza_id(format!("st-{id}"))
                .timestamp(whatsapp_rust::Timestamp::from_secs(1_700_000_200).unwrap())
                .offline(false)
                .action(whatsapp_rust::types::call::CallAction::Offer {
                    call_id: id.to_owned(),
                    call_creator: from.clone(),
                    caller_pn: Some(pn.clone()),
                    caller_country_code: None,
                    device_class: None,
                    joinable: false,
                    is_video: false,
                    audio: Vec::new(),
                    group_jid: None,
                })
                .build(),
        ))
    };

    identities::learn_identities(
        &core,
        &client,
        &make_offer("c1", &known_lid, &spoof_pn),
        epoch,
    )
    .await;
    assert_eq!(core.canonical(&known_lid, None), "15550001111@s.whatsapp.net");

    client
        .add_lid_pn_mapping(
            "444444444444444",
            "15550003333",
            whatsapp_rust::wacore::types::LearningSource::Usync,
        )
        .await
        .unwrap();
    identities::learn_identities(
        &core,
        &client,
        &make_offer("c2", &known_lid, &spoof_pn),
        epoch,
    )
    .await;
    assert_eq!(core.canonical(&known_lid, None), auth_pn.to_string());

    let fresh_lid = jid::parse("555555555555555@lid").unwrap();
    identities::learn_identities(
        &core,
        &client,
        &make_offer("c3", &fresh_lid, &spoof_pn),
        epoch,
    )
    .await;
    assert_eq!(core.canonical(&fresh_lid, None), "15550002222@s.whatsapp.net");

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn neon_h2_extract_iq_server_timestamp_anchors_clock_and_wakes_expiry() {
    let store = Arc::new(SqliteChatStore::open_in_memory().unwrap());
    let (_app, bridge_worker) = bridge::channel(None);
    let dir = temp_dir("wr-r15-h2-clock");
    let core = Arc::new(Core::new(store, bridge_worker.sink(), dir.clone()));

    let valid = whatsapp_rust::wacore_binary::builder::NodeBuilder::new("iq")
        .attr("type", "result")
        .attr("t", "1700000500")
        .build();
    let invalid = whatsapp_rust::wacore_binary::builder::NodeBuilder::new("iq")
        .attr("type", "result")
        .attr("t", "not-a-ts")
        .build();
    let missing = whatsapp_rust::wacore_binary::builder::NodeBuilder::new("iq")
        .attr("type", "result")
        .build();

    assert_eq!(
        events::extract_iq_server_timestamp(&valid.as_node_ref()),
        Some(1_700_000_500)
    );
    assert_eq!(
        events::extract_iq_server_timestamp(&invalid.as_node_ref()),
        None
    );
    assert_eq!(
        events::extract_iq_server_timestamp(&missing.as_node_ref()),
        None
    );

    assert!(!core.has_server_clock());
    let notified = core.expiry_wake_notified();
    tokio::pin!(notified);
    notified.as_mut().enable();

    let ts = events::extract_iq_server_timestamp(&valid.as_node_ref()).unwrap();
    core.observe_authoritative_server_timestamp(ts);
    assert!(core.has_server_clock());
    assert!((core.effective_now() - ts).abs() <= 300);
    tokio::time::timeout(Duration::from_millis(200), notified)
        .await
        .expect("expiry scheduler should be woken");

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn neon_h6_scrub_opened_view_once_on_shutdown_deletes_plaintext_file() {
    let dir = temp_dir("wr-r15-h6-shutdown");
    let store = Arc::new(SqliteChatStore::open_in_memory().unwrap());
    let (_app, bridge_worker) = bridge::channel(None);
    let core = Arc::new(Core::new(store.clone(), bridge_worker.sink(), dir.join("cache")));
    std::fs::create_dir_all(&core.media_dir).unwrap();
    let media_file = core.media_dir.join("vo-opened.jpg");
    std::fs::write(&media_file, b"sensitive-view-once").unwrap();

    let chat = ChatId::new(ANA);
    store.upsert_chat(&core.blank_chat(&chat)).unwrap();
    let id = MessageId::new("VO-SHUTDOWN");
    store
        .upsert_message(&MessageItem {
            id: id.clone(),
            chat_id: chat.clone(),
            sender_id: UserId::new(ANA),
            sender_name: "Ana".into(),
            outgoing: false,
            timestamp: core::now() - 30,
            seq: 0,
            kind: MessageKind::Image {
                media: MediaMeta {
                    status: MediaStatus::Ready,
                    local_path: Some(media_file.clone()),
                    thumbnail_path: None,
                    mime_type: "image/jpeg".into(),
                    size_bytes: Some(19),
                    width: None,
                    height: None,
                    remote_ref: None,
                },
                caption: Some("secret".into()),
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
        })
        .unwrap();
    store.set_raw_message(&chat, &id, b"raw-secret").unwrap();
    assert!(store.mark_view_once_opened(&chat, &id).unwrap().0);
    assert!(media_file.exists());
    assert_eq!(store.get_raw_message(&chat, &id).unwrap(), None);

    core.set_quarantined(true);
    scrub_opened_view_once_on_shutdown(&core);
    assert!(media_file.exists());
    assert_eq!(
        store
            .get_message(&chat, &id)
            .unwrap()
            .unwrap()
            .kind
            .media()
            .unwrap()
            .status,
        MediaStatus::Ready
    );

    core.set_quarantined(false);
    scrub_opened_view_once_on_shutdown(&core);
    let scrubbed = store.get_message(&chat, &id).unwrap().unwrap();
    assert_eq!(
        scrubbed.kind.media().unwrap().status,
        MediaStatus::DeletedPermanently
    );
    assert_eq!(scrubbed.kind.media().unwrap().local_path, None);
    assert_eq!(store.get_raw_message(&chat, &id).unwrap(), None);
    assert!(!media_file.exists());

    let _ = std::fs::remove_dir_all(&dir);
}
