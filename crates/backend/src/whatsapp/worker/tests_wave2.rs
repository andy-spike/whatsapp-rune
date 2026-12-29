use super::tests::test_worker;
use super::*;
use crate::whatsapp::test_support::*;

#[test]
fn app_state_sync_state_machine_persists_until_confirmed_success() {
    let (next, effects) =
        step_app_state_sync(AppStateSyncHealth::Clean, AppStateSyncEvent::SessionStarted);
    assert_eq!(next, AppStateSyncHealth::Clean);
    assert_eq!(effects, vec![AppStateSyncEffect::PersistNeedsResync(true)]);

    let (next, effects) = step_app_state_sync(
        next,
        AppStateSyncEvent::SessionEnded {
            drain: true,
            pump_timed_out: false,
        },
    );
    assert_eq!(next, AppStateSyncHealth::Clean);
    assert_eq!(effects, vec![AppStateSyncEffect::PersistNeedsResync(false)]);

    let (next, effects) = step_app_state_sync(
        AppStateSyncHealth::Clean,
        AppStateSyncEvent::SessionEnded {
            drain: false,
            pump_timed_out: false,
        },
    );
    assert_eq!(next, AppStateSyncHealth::NeedsResync);
    assert_eq!(effects, vec![AppStateSyncEffect::PersistNeedsResync(true)]);

    let (next, effects) = step_app_state_sync(next, AppStateSyncEvent::Connected);
    assert_eq!(next, AppStateSyncHealth::Resyncing);
    assert_eq!(effects, vec![AppStateSyncEffect::StartResync]);

    let (next, effects) = step_app_state_sync(next, AppStateSyncEvent::ResyncFinished { ok: false });
    assert_eq!(next, AppStateSyncHealth::NeedsResync);
    assert!(effects.is_empty());

    let (next, effects) = step_app_state_sync(next, AppStateSyncEvent::Connected);
    assert_eq!(next, AppStateSyncHealth::Resyncing);
    assert_eq!(effects, vec![AppStateSyncEffect::StartResync]);

    let (next, effects) = step_app_state_sync(
        next,
        AppStateSyncEvent::SessionEnded {
            drain: true,
            pump_timed_out: false,
        },
    );
    assert_eq!(next, AppStateSyncHealth::NeedsResync);
    assert_eq!(effects, vec![AppStateSyncEffect::PersistNeedsResync(true)]);

    let (next, effects) = step_app_state_sync(next, AppStateSyncEvent::Connected);
    assert_eq!(next, AppStateSyncHealth::Resyncing);
    assert_eq!(effects, vec![AppStateSyncEffect::StartResync]);

    let (next, effects) = step_app_state_sync(next, AppStateSyncEvent::ResyncFinished { ok: true });
    assert_eq!(next, AppStateSyncHealth::Clean);
    assert!(effects.is_empty());

    let (next, effects) = step_app_state_sync(next, AppStateSyncEvent::StorageFailed);
    assert_eq!(next, AppStateSyncHealth::NeedsResync);
    assert_eq!(effects, vec![AppStateSyncEffect::PersistNeedsResync(true)]);

    let (next, effects) = step_app_state_sync(
        next,
        AppStateSyncEvent::SessionEnded {
            drain: true,
            pump_timed_out: false,
        },
    );
    assert_eq!(next, AppStateSyncHealth::NeedsResync);
    assert_eq!(effects, vec![AppStateSyncEffect::PersistNeedsResync(true)]);

    let (next, effects) = step_app_state_sync(next, AppStateSyncEvent::Connected);
    assert_eq!(next, AppStateSyncHealth::Resyncing);
    assert_eq!(effects, vec![AppStateSyncEffect::StartResync]);

    let (next, effects) = step_app_state_sync(next, AppStateSyncEvent::StorageFailed);
    assert_eq!(next, AppStateSyncHealth::NeedsResync);
    assert_eq!(effects, vec![AppStateSyncEffect::PersistNeedsResync(true)]);

    let (next, effects) = step_app_state_sync(next, AppStateSyncEvent::ResyncFinished { ok: true });
    assert_eq!(next, AppStateSyncHealth::NeedsResync);
    assert!(effects.is_empty());

    let (next, effects) = step_app_state_sync(
        next,
        AppStateSyncEvent::SessionEnded {
            drain: true,
            pump_timed_out: false,
        },
    );
    assert_eq!(next, AppStateSyncHealth::NeedsResync);
    assert_eq!(effects, vec![AppStateSyncEffect::PersistNeedsResync(true)]);

    let (next, effects) = step_app_state_sync(next, AppStateSyncEvent::Connected);
    assert_eq!(next, AppStateSyncHealth::Resyncing);
    assert_eq!(effects, vec![AppStateSyncEffect::StartResync]);

    let (next, effects) = step_app_state_sync(next, AppStateSyncEvent::ResyncFinished { ok: true });
    assert_eq!(next, AppStateSyncHealth::Clean);
    assert!(effects.is_empty());

    let (next, effects) = step_app_state_sync(
        AppStateSyncHealth::Clean,
        AppStateSyncEvent::ResyncFinished { ok: true },
    );
    assert_eq!(next, AppStateSyncHealth::NeedsResync);
    assert!(effects.is_empty());

    let (next, effects) = step_app_state_sync(next, AppStateSyncEvent::Connected);
    assert_eq!(next, AppStateSyncHealth::Resyncing);
    assert_eq!(effects, vec![AppStateSyncEffect::StartResync]);

    let (next, effects) = step_app_state_sync(next, AppStateSyncEvent::ResyncFinished { ok: true });
    assert_eq!(next, AppStateSyncHealth::Clean);
    assert!(effects.is_empty());

    let (next, effects) = step_app_state_sync(
        next,
        AppStateSyncEvent::SessionEnded {
            drain: true,
            pump_timed_out: false,
        },
    );
    assert_eq!(next, AppStateSyncHealth::Clean);
    assert_eq!(effects, vec![AppStateSyncEffect::PersistNeedsResync(false)]);
}

#[tokio::test]
async fn worker_persists_resync_signal_and_clears_only_on_ok() {
    let store = Arc::new(SqliteChatStore::open_in_memory().unwrap());
    store.set_app_state_needs_resync(true).unwrap();
    let (_app, bridge_worker) = bridge::channel(None);
    let core = Arc::new(Core::new(
        store.clone(),
        bridge_worker.sink(),
        std::env::temp_dir().join(format!("wr-resync-{}", std::process::id())),
    ));
    let mut worker = test_worker(core, PathBuf::from("/nonexistent/resync.db"));
    worker.app_state_sync = if store.get_app_state_needs_resync().unwrap() {
        AppStateSyncHealth::NeedsResync
    } else {
        AppStateSyncHealth::Clean
    };
    worker
        .signal(Signal::AppStateResyncFinished { ok: false })
        .await;
    assert_eq!(worker.app_state_sync, AppStateSyncHealth::NeedsResync);
    assert!(store.get_app_state_needs_resync().unwrap());

    worker
        .signal(Signal::AppStateResyncFinished { ok: true })
        .await;
    assert_eq!(worker.app_state_sync, AppStateSyncHealth::NeedsResync);
    assert!(store.get_app_state_needs_resync().unwrap());

    worker.apply_app_state_sync_event(AppStateSyncEvent::Connected);
    assert_eq!(worker.app_state_sync, AppStateSyncHealth::Resyncing);
    worker.signal(Signal::AppStateStorageFailed).await;
    assert_eq!(worker.app_state_sync, AppStateSyncHealth::NeedsResync);
    assert!(store.get_app_state_needs_resync().unwrap());

    worker
        .signal(Signal::AppStateResyncFinished { ok: true })
        .await;
    assert_eq!(worker.app_state_sync, AppStateSyncHealth::NeedsResync);
    assert!(store.get_app_state_needs_resync().unwrap());

    worker.apply_app_state_sync_event(AppStateSyncEvent::SessionEnded {
        drain: true,
        pump_timed_out: false,
    });
    assert_eq!(worker.app_state_sync, AppStateSyncHealth::NeedsResync);
    assert!(store.get_app_state_needs_resync().unwrap());

    worker.apply_app_state_sync_event(AppStateSyncEvent::Connected);
    assert_eq!(worker.app_state_sync, AppStateSyncHealth::Resyncing);
    worker
        .signal(Signal::AppStateResyncFinished { ok: true })
        .await;
    assert_eq!(worker.app_state_sync, AppStateSyncHealth::Clean);
    assert!(store.get_app_state_needs_resync().unwrap());

    worker.apply_app_state_sync_event(AppStateSyncEvent::SessionEnded {
        drain: true,
        pump_timed_out: false,
    });
    assert_eq!(worker.app_state_sync, AppStateSyncHealth::Clean);
    assert!(!store.get_app_state_needs_resync().unwrap());
    worker.bg_tasks.shutdown().await;
}

#[tokio::test]
async fn signal_account_switched_clears_worker_caches_and_logout_clears_lists() {
    let store = Arc::new(SqliteChatStore::open_in_memory().unwrap());
    let (app, bridge_worker) = bridge::channel(None);
    let dir = std::env::temp_dir().join(format!("wr-switch-{}", std::process::id()));
    let core = Arc::new(Core::new(store, bridge_worker.sink(), dir.clone()));
    let mut worker = test_worker(core, dir.join("session.db"));
    let chat = ChatId::new(ANA);
    let msg = MessageId::new("DL-1");
    worker.open_chat = Some(chat.clone());
    lock(&worker.avatar_checked).insert((chat.clone(), false));
    lock(&worker.avatar_in_flight).insert((chat.clone(), true));
    lock(&worker.group_info_in_flight).insert(chat.clone());
    lock(&worker.downloads).insert((chat.clone(), msg.clone()));
    lock(&worker.status_downloads).insert(msg);
    worker.save_draft(
        worker.core.clone(),
        chat,
        Some(ChatDraft {
            text: "stale".into(),
            reply: None,
            mentions: Vec::new(),
            updated_at: 1,
        }),
    );

    worker.signal(Signal::AccountSwitched).await;
    assert!(worker.open_chat.is_none());
    assert!(lock(&worker.avatar_checked).is_empty());
    assert!(lock(&worker.avatar_in_flight).is_empty());
    assert!(lock(&worker.group_info_in_flight).is_empty());
    assert!(lock(&worker.downloads).is_empty());
    assert!(lock(&worker.status_downloads).is_empty());
    assert!(lock(&worker.remote_history_in_flight).is_empty());

    worker.user_logout().await;
    let mut events = Vec::new();
    app.drain_events(&mut events);
    assert!(events.iter().any(|e| matches!(e, BackendEvent::LoggedOut)));
    assert!(events.iter().any(|e| matches!(
        e,
        BackendEvent::ScheduledMessagesLoaded(items) if items.is_empty()
    )));
    assert!(events.iter().any(|e| matches!(
        e,
        BackendEvent::ChatThemesLoaded(items) if items.is_empty()
    )));
    worker.bg_tasks.shutdown().await;
}

#[tokio::test]
async fn save_draft_survives_end_session_and_offline_outbox_is_fifo() {
    let store = Arc::new(SqliteChatStore::open_in_memory().unwrap());
    let (_app, bridge_worker) = bridge::channel(None);
    let dir = std::env::temp_dir().join(format!("wr-draft-fifo-{}", std::process::id()));
    let core = Arc::new(Core::new(store.clone(), bridge_worker.sink(), dir.clone()));
    let mut worker = test_worker(core.clone(), dir.join("session.db"));
    let chat = ChatId::new(ANA);
    worker.save_draft(
        core,
        chat.clone(),
        Some(ChatDraft {
            text: "keep me".into(),
            reply: None,
            mentions: Vec::new(),
            updated_at: 10,
        }),
    );
    worker.end_session(false).await;
    let order = Arc::new(Mutex::new(Vec::new()));
    for idx in 0..3 {
        let order = order.clone();
        let (done_tx, done_rx) = oneshot::channel();
        worker.enqueue(async move {
            if idx == 0 {
                tokio::time::sleep(Duration::from_millis(40)).await;
            }
            lock(&order).push(idx);
            let _ = done_tx.send(());
        });
        if idx == 2 {
            let _ = done_rx.await;
        }
    }
    assert_eq!(*lock(&order), vec![0, 1, 2]);
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        if store
            .get_draft(&chat)
            .unwrap()
            .is_some_and(|d| d.text == "keep me")
        {
            break;
        }
        assert!(Instant::now() < deadline, "draft was lost on end_session");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    worker.bg_tasks.shutdown().await;
}

#[tokio::test]
async fn process_event_observes_server_timestamps() {
    use whatsapp_rust::types::events::ServerAck;
    use whatsapp_rust::types::message::MessageInfo;

    let store = Arc::new(SqliteChatStore::open_in_memory().unwrap());
    let (_app, bridge_worker) = bridge::channel(None);
    let core = Arc::new(Core::new(
        store,
        bridge_worker.sink(),
        std::env::temp_dir().join(format!("wr-clock-{}", std::process::id())),
    ));
    let server_ts = super::core::now().saturating_sub(2 * 86_400);
    let ack = Event::ServerAck(
        ServerAck::builder()
            .id("ACK-1".into())
            .from(jid::parse(ANA).unwrap())
            .timestamp(whatsapp_rust::time::from_secs_or_now(server_ts))
            .build(),
    );
    let _ = process_event(&core, Arc::new(ack)).await;
    assert!((core.effective_now() - server_ts).abs() <= 5);

    let newer_ts = server_ts + 3600;
    let offline_receipt = Event::Receipt(
        whatsapp_rust::types::events::Receipt::builder()
            .source(whatsapp_rust::types::message::MessageSource {
                chat: jid::parse(ANA).unwrap(),
                sender: jid::parse(ANA).unwrap(),
                ..Default::default()
            })
            .message_ids(vec!["R-OLD".into()])
            .timestamp(whatsapp_rust::time::from_secs_or_now(server_ts - 5 * 86_400))
            .r#type(whatsapp_rust::types::presence::ReceiptType::Delivered)
            .offline(true)
            .build(),
    );
    let _ = process_event(&core, Arc::new(offline_receipt)).await;
    assert!((core.effective_now() - server_ts).abs() <= 5);

    let pdo = batch(
        wa::Message::default(),
        MessageInfo {
            timestamp: whatsapp_rust::time::from_secs_or_now(newer_ts),
            unavailable_request_id: Some("pdo-req-1".into()),
            ..MessageInfo::default()
        },
    );
    let _ = process_event(&core, Arc::new(pdo)).await;
    assert!((core.effective_now() - server_ts).abs() <= 5);

    for offset in [0, 10] {
        let live = batch(
            wa::Message::default(),
            MessageInfo {
                timestamp: whatsapp_rust::time::from_secs_or_now(newer_ts + offset),
                ..MessageInfo::default()
            },
        );
        let _ = process_event(&core, Arc::new(live)).await;
        assert!((core.effective_now() - server_ts).abs() <= 5);
    }
    let live_third = batch(
        wa::Message::default(),
        MessageInfo {
            timestamp: whatsapp_rust::time::from_secs_or_now(newer_ts + 20),
            ..MessageInfo::default()
        },
    );
    let _ = process_event(&core, Arc::new(live_third)).await;
    assert!((core.effective_now() - (newer_ts + 10)).abs() <= 5);
}
