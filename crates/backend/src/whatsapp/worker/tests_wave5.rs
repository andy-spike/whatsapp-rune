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

    store.set_wipe_pending(true).unwrap();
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
    assert!(!store.get_wipe_pending().unwrap());
    let _ = std::fs::remove_dir_all(&dir);
}
