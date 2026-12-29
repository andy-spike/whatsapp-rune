use super::tests::{sample_chat, test_worker};
use super::*;
use crate::domain::DatabaseBackupKind;
use crate::storage::AccountOwner;
use crate::whatsapp::test_support::*;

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
async fn database_health_integrity_and_backup_commands_emit_events() {
    let dir = temp_dir("wr-wave3-db-health");
    let app_db = dir.join("app.db");
    let store = Arc::new(SqliteChatStore::open(&app_db).unwrap());
    let (app, bridge_worker) = bridge::channel(None);
    let core = Arc::new(Core::new(store.clone(), bridge_worker.sink(), dir.join("cache")));
    let mut worker = test_worker(core, dir.join("session.db"));

    let deadline = Instant::now() + Duration::from_secs(5);
    async fn wait_health(
        app: &bridge::AppBridge,
        deadline: Instant,
        count: usize,
    ) -> (crate::domain::DatabaseHealth, Vec<(String, bool)>) {
        let mut got_health = None;
        let mut got_toasts = Vec::new();
        while got_health.is_none() {
            let mut events = Vec::new();
            app.drain_events(&mut events);
            for event in events {
                match event {
                    BackendEvent::DatabaseHealthLoaded(health) => got_health = Some(health),
                    BackendEvent::Toast { message, is_error } => {
                        got_toasts.push((message, is_error));
                    }
                    _ => {}
                }
            }
            if got_health.is_none() {
                assert!(Instant::now() < deadline, "timed out waiting for DB health event {count}");
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        }
        (got_health.unwrap(), got_toasts)
    }

    worker.command(UiCommand::LoadDatabaseHealth).await;
    let (loaded, _) = wait_health(&app, deadline, 1).await;
    assert!(loaded.integrity_ok);
    assert!(loaded.last_checked_at.is_none());

    worker.command(UiCommand::CheckDatabaseIntegrity).await;
    let (checked, mut toasts) = wait_health(&app, deadline, 2).await;
    assert!(checked.integrity_ok);
    assert!(checked.last_checked_at.is_some());

    worker.command(UiCommand::CreateDatabaseBackup).await;
    let (backed_up, backup_toasts) = wait_health(&app, deadline, 3).await;
    toasts.extend(backup_toasts);
    while toasts.len() < 2 {
        let mut drain_more = Vec::new();
        app.drain_events(&mut drain_more);
        for event in drain_more {
            if let BackendEvent::Toast { message, is_error } = event {
                toasts.push((message, is_error));
            }
        }
        if toasts.len() < 2 {
            assert!(Instant::now() < deadline, "timed out waiting for DB health toasts");
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }
    assert_eq!(backed_up.backups.len(), 1);
    assert_eq!(backed_up.backups[0].kind, DatabaseBackupKind::Manual);
    assert!(
        toasts
            .iter()
            .any(|(m, err)| m == "Database integrity check passed" && !err)
    );
    assert!(
        toasts
            .iter()
            .any(|(m, err)| m == "Database backup created" && !err)
    );

    worker.bg_tasks.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn reset_whatsapp_session_removes_session_files_and_keeps_app_chats() {
    let dir = temp_dir("wr-wave3-reset-session");
    let app_db = dir.join("app.db");
    let session_db = dir.join("whatsapp.db");
    let session_wal = dir.join("whatsapp.db-wal");
    let session_shm = dir.join("whatsapp.db-shm");
    let store = Arc::new(SqliteChatStore::open(&app_db).unwrap());
    let chat = ChatId::new(ANA);
    store.upsert_chat(&sample_chat(&chat, "keep my chats")).unwrap();
    std::fs::write(&session_db, b"session").unwrap();
    std::fs::write(&session_wal, b"wal").unwrap();
    std::fs::write(&session_shm, b"shm").unwrap();
    let (app, bridge_worker) = bridge::channel(None);
    let core = Arc::new(Core::new(store.clone(), bridge_worker.sink(), dir.join("cache")));
    let mut worker = test_worker(core, session_db.clone());
    worker.pending_account_switch = Some((Some("15550002222@s.whatsapp.net".into()), None));

    worker.prepare_session_reset().await;

    assert!(!session_db.exists());
    assert!(!session_wal.exists());
    assert!(!session_shm.exists());
    assert!(store.get_chat(&chat).unwrap().is_some());
    assert_eq!(worker.lifecycle, WorkerPhase::Idle);
    assert!(worker.pending_account_switch.is_none());
    let mut events = Vec::new();
    app.drain_events(&mut events);
    assert!(events.iter().any(|e| matches!(e, BackendEvent::Auth(AuthPrompt::None))));
    assert!(
        events
            .iter()
            .any(|e| matches!(e, BackendEvent::ConnectionChanged(ConnectionState::Unlinked)))
    );
    assert!(events.iter().any(|e| matches!(
        e,
        BackendEvent::Toast { message, is_error: false } if message.contains("local chats were kept")
    )));
    assert!(!events.iter().any(|e| matches!(e, BackendEvent::LoggedOut)));

    worker.bg_tasks.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn session_replay_cooldown_replays_again_after_elapsed_window() {
    let t0 = Instant::now();
    let (phase, replay) =
        step_session_replay(SessionReplay::Ready, SessionReplayEvent::SocketConnected, t0);
    assert!(replay);
    let (same, replay) = step_session_replay(
        phase,
        SessionReplayEvent::SocketConnected,
        t0 + SESSION_REPLAY_COOLDOWN - Duration::from_secs(1),
    );
    assert_eq!(same, phase);
    assert!(!replay);
    let (next, replay) = step_session_replay(
        phase,
        SessionReplayEvent::SocketConnected,
        t0 + SESSION_REPLAY_COOLDOWN,
    );
    assert!(replay);
    assert_ne!(next, phase);
}

#[tokio::test]
async fn account_switch_confirmation_gate_keeps_or_replaces_account() {
    let dir = temp_dir("wr-wave3-account-switch");
    let app_db = dir.join("app.db");
    let session_db = dir.join("whatsapp.db");
    let store = Arc::new(SqliteChatStore::open(&app_db).unwrap());
    let (app, bridge_worker) = bridge::channel(None);
    let core = Arc::new(Core::new(store.clone(), bridge_worker.sink(), dir.join("cache")));
    let pn_a = jid::parse("15550001111@s.whatsapp.net").unwrap();
    let lid_a = jid::parse("100000000000001@lid").unwrap();
    let pn_b = jid::parse("15550002222@s.whatsapp.net").unwrap();
    let lid_b = jid::parse("100000000000002@lid").unwrap();
    core.ensure_account_owner(Some(&pn_a), Some(&lid_a));
    let chat = ChatId::new(ANA);
    store.upsert_chat(&sample_chat(&chat, "account A chat")).unwrap();
    std::fs::write(&session_db, b"account-b-session").unwrap();

    let signals = ingest::handle(
        &core,
        &Event::PairSuccess(
            whatsapp_rust::types::events::PairSuccess::builder()
                .id(pn_b.clone())
                .lid(lid_b.clone())
                .business_name(String::new())
                .platform(String::new())
                .build(),
        ),
    );
    assert!(matches!(
        signals.as_slice(),
        [Signal::AccountSwitchConfirmRequired { .. }]
    ));
    assert!(core.is_quarantined());
    let mut worker = test_worker(core.clone(), session_db.clone());
    worker.signal(signals.into_iter().next().unwrap()).await;
    assert_eq!(worker.lifecycle, WorkerPhase::Idle);
    assert!(store.get_chat(&chat).unwrap().is_some());
    assert!(worker.pending_account_switch.is_some());
    let mut events = Vec::new();
    app.drain_events(&mut events);
    assert!(events.iter().any(|e| matches!(
        e,
        BackendEvent::AccountSwitchConfirmRequired(prompt)
            if prompt.previous_label == "+•••1111" && prompt.new_label == "+•••2222"
    )));

    assert!(!worker.apply_account_switch_resolution(false).await);
    assert!(!core.is_quarantined());
    assert!(!session_db.exists());
    assert!(store.get_chat(&chat).unwrap().is_some());
    assert_eq!(
        store.get_account_owner().unwrap(),
        Some(AccountOwner {
            pn: Some("15550001111@s.whatsapp.net".into()),
            lid: Some("100000000000001@lid".into()),
        })
    );
    events.clear();
    app.drain_events(&mut events);
    assert!(events.iter().any(|e| matches!(
        e,
        BackendEvent::Toast { message, is_error: false }
            if message == "Kept your existing local chats. Remove this device under Linked devices on the other phone if it still appears."
    )));

    std::fs::write(&session_db, b"account-b-session").unwrap();
    worker.pending_account_switch = Some((
        Some("15550002222@s.whatsapp.net".into()),
        Some("100000000000002@lid".into()),
    ));
    let conn = rusqlite::Connection::open(&app_db).unwrap();
    conn.execute(
        "CREATE TRIGGER fail_switch_wipe BEFORE DELETE ON chats
         BEGIN SELECT RAISE(ABORT, 'disk full'); END",
        [],
    )
    .unwrap();
    drop(conn);
    assert!(!worker.apply_account_switch_resolution(true).await);
    assert!(core.is_quarantined());
    assert!(worker.pending_account_switch.is_some());
    assert!(store.get_chat(&chat).unwrap().is_some());

    let conn = rusqlite::Connection::open(&app_db).unwrap();
    conn.execute("DROP TRIGGER fail_switch_wipe", []).unwrap();
    drop(conn);
    worker.open_chat = Some(chat.clone());
    assert!(worker.apply_account_switch_resolution(true).await);
    assert!(!core.is_quarantined());
    assert!(worker.open_chat.is_none());
    assert!(store.get_chat(&chat).unwrap().is_none());
    assert_eq!(
        store.get_account_owner().unwrap(),
        Some(AccountOwner {
            pn: Some("15550002222@s.whatsapp.net".into()),
            lid: Some("100000000000002@lid".into()),
        })
    );
    events.clear();
    app.drain_events(&mut events);
    let logged_out_idx = events
        .iter()
        .position(|e| matches!(e, BackendEvent::LoggedOut))
        .expect("LoggedOut");
    let own_idx = events
        .iter()
        .position(|e| matches!(e, BackendEvent::OwnUserLoaded(id) if id.as_str() == "15550002222@s.whatsapp.net"))
        .expect("OwnUserLoaded");
    assert!(logged_out_idx < own_idx);
    assert!(events.iter().any(|e| matches!(
        e,
        BackendEvent::ScheduledMessagesLoaded(items) if items.is_empty()
    )));
    assert!(events.iter().any(|e| matches!(
        e,
        BackendEvent::ChatThemesLoaded(items) if items.is_empty()
    )));

    worker.bg_tasks.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn quarantine_blocks_history_durability_hooks_and_recovery_and_fences_drafts() {
    let dir = temp_dir("wr-wave3-quarantine-hooks");
    let store = Arc::new(SqliteChatStore::open_in_memory().unwrap());
    let (_app, bridge_worker) = bridge::channel(None);
    let core = Arc::new(Core::new(store.clone(), bridge_worker.sink(), dir.join("cache")));
    let key = HistorySyncKey::new(ANA, ANA, "chunk-q");
    let meta = HistorySyncMetadata::default();
    let history_hook = HistoryDurable { core: core.clone() };

    core.set_quarantined(true);
    assert!(
        history_hook
            .on_notification(&key, &meta, b"notif")
            .await
            .is_err()
    );
    assert!(
        history_hook
            .on_compressed_chunk(&key, &meta, b"chunk")
            .await
            .is_err()
    );
    assert!(
        store
            .list_pending_staged_history_chunks()
            .unwrap()
            .is_empty()
    );
    recover_staged_chunks(&core);

    let lid_jid = jid::parse("999111@lid").unwrap();
    let pn_jid = jid::parse(ANA).unwrap();
    let lid_chat = ChatId::new("999111@lid");
    let pn_chat = ChatId::new(ANA);
    store.upsert_chat(&core.blank_chat(&pn_chat)).unwrap();
    core.learn(&lid_jid, &pn_jid);

    core.set_quarantined(false);
    let stale_epoch = core.wipe_epoch();
    let _ = core.advance_wipe_epoch();
    save_draft_now(
        &core,
        &lid_chat,
        stale_epoch,
        Some(ChatDraft {
            text: "stale".into(),
            reply: None,
            mentions: Vec::new(),
            updated_at: 1,
        }),
    );
    assert!(store.get_draft(&lid_chat).unwrap().is_none());
    assert!(store.get_draft(&pn_chat).unwrap().is_none());

    let current_epoch = core.wipe_epoch();
    save_draft_now(
        &core,
        &lid_chat,
        current_epoch,
        Some(ChatDraft {
            text: "merged".into(),
            reply: None,
            mentions: Vec::new(),
            updated_at: 2,
        }),
    );
    assert!(store.get_draft(&lid_chat).unwrap().is_none());
    assert_eq!(store.get_draft(&pn_chat).unwrap().unwrap().text, "merged");
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn startup_housekeeping_scrubs_deleted_messages_and_durable_blocks_when_quarantined() {
    let dir = temp_dir("wr-wave3-startup-scrub");
    let store = Arc::new(SqliteChatStore::open_in_memory().unwrap());
    let (_app, bridge_worker) = bridge::channel(None);
    let core = Arc::new(Core::new(store.clone(), bridge_worker.sink(), dir.join("cache")));
    let chat = ChatId::new(ANA);
    store.upsert_chat(&sample_chat(&chat, "secret")).unwrap();
    let id = MessageId::new("DEL-LEGACY");
    let mut item = MessageItem {
        id: id.clone(),
        chat_id: chat.clone(),
        sender_id: UserId::new(ANA),
        sender_name: "Ana".into(),
        outgoing: false,
        timestamp: 100,
        seq: 0,
        kind: MessageKind::Text("secret payload".into()),
        reply_to: None,
        reactions: Vec::new(),
        receipt: ReceiptState::Delivered,
        edited: false,
        deleted: true,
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
    item.deleted = true;
    store.upsert_message(&item).unwrap();
    store.set_raw_message(&chat, &id, b"secret-raw").unwrap();

    startup_housekeeping(&core);
    let scrubbed = store.get_message(&chat, &id).unwrap().unwrap();
    assert!(scrubbed.deleted);
    assert_eq!(scrubbed.kind, MessageKind::Text(String::new()));
    assert!(store.get_raw_message(&chat, &id).unwrap().is_none());

    let db_path = dir.join("wa.db");
    let backend = SqliteStore::open(db_path.to_str().unwrap()).await.unwrap();
    let client = Bot::builder()
        .with_backend(backend)
        .build()
        .await
        .unwrap()
        .client();
    let durable = Durable { core: core.clone() };
    let msg = match batch(
        wa::Message::text("blocked"),
        MessageInfo {
            source: MessageSource {
                chat: jid::parse(ANA).unwrap(),
                sender: jid::parse(ANA).unwrap(),
                ..Default::default()
            },
            id: "BLOCKED-1".into(),
            ..Default::default()
        },
    ) {
        Event::Messages(b) => b.iter().cloned().collect::<Vec<_>>(),
        _ => unreachable!(),
    };
    core.set_quarantined(true);
    assert!(durable.on_messages(client, &msg).await.is_err());
    assert!(
        store
            .get_message(&chat, &MessageId::new("BLOCKED-1"))
            .unwrap()
            .is_none()
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn user_logout_clears_quarantine_and_respawns_offline_outbox() {
    let dir = temp_dir("wr-wave3-logout-respawn");
    let store = Arc::new(SqliteChatStore::open_in_memory().unwrap());
    let (_app, bridge_worker) = bridge::channel(None);
    let core = Arc::new(Core::new(store, bridge_worker.sink(), dir.join("cache")));
    let mut worker = test_worker(core.clone(), dir.join("session.db"));

    worker.user_logout().await;
    assert!(!core.is_quarantined());

    let (tx, rx) = oneshot::channel();
    worker.enqueue(async move {
        let _ = tx.send(());
    });
    tokio::time::timeout(Duration::from_secs(2), rx)
        .await
        .expect("offline outbox should be respawned after logout")
        .unwrap();

    worker.bg_tasks.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
}
