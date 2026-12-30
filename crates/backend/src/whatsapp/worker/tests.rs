use super::*;
use crate::whatsapp::test_support::*;

#[test]
pub(super) fn device_props_advertise_full_sync_and_on_demand_history() {
    let props = device_props();
    assert_eq!(props.platform_type, Some(PlatformType::UWP));
    assert_eq!(props.require_full_sync, Some(true));
    let os = props.os.expect("device props os");
    assert!(
        whatsapp_rust::pair_code::CompanionOs::classify(&os).is_some(),
        "device props os must be a recognized OS label, got {os}"
    );
    let config = props.history_sync_config.expect("history sync config");
    assert_eq!(config.full_sync_days_limit, Some(365));
    assert_eq!(config.on_demand_ready, Some(true));
    assert_eq!(config.complete_on_demand_ready, Some(true));
}

#[tokio::test]
async fn worker_hydrates_offline_then_shuts_down() {
    let store = Arc::new(SqliteChatStore::open_in_memory().unwrap());
    let (app, worker) = bridge::channel(None);
    let config = WorkerConfig {
        session_db_path: PathBuf::from("/nonexistent/never-opened.db"),
        media_cache_dir: std::env::temp_dir().join("whatsapp-rune-test-media"),
        voip_audio: crate::media::unavailable_voip_audio(),
        voip_video: crate::media::unavailable_voip_video(),
        screen_share: crate::media::unavailable_screen_share(),
        updates: crate::updates::UpdatePolicy::Never,
    };
    let settings = AppSettings {
        notification_preview: false,
        ..AppSettings::default()
    };
    assert!(app.send(UiCommand::UpdateSettings(settings.clone())));
    assert!(app.send(UiCommand::Shutdown));
    run_worker(config, store.clone(), worker).await;

    let mut events = Vec::new();
    app.drain_events(&mut events);
    assert_eq!(
        events,
        [
            BackendEvent::SettingsLoaded(AppSettings::default()),
            BackendEvent::ChatsLoaded {
                filter: ChatFilter::All,
                chats: Vec::new()
            },
            BackendEvent::ChatsLoaded {
                filter: ChatFilter::Locked,
                chats: Vec::new()
            },
            BackendEvent::ContactsLoaded(Vec::new()),
            BackendEvent::LabelsLoaded(Vec::new()),
            BackendEvent::QuickRepliesLoaded(Vec::new()),
            BackendEvent::SettingsLoaded(settings.clone()),
            BackendEvent::ChatsLoaded {
                filter: ChatFilter::Archived,
                chats: Vec::new()
            },
            BackendEvent::StatusesLoaded(Vec::new()),
            BackendEvent::ArchivedStatusesLoaded(Vec::new()),
            BackendEvent::CallLogsLoaded(Vec::new()),
        ]
    );
    assert_eq!(store.load_settings().unwrap(), settings);
}

pub(super) fn sample_chat(id: &ChatId, preview: &str) -> ChatSummary {
    ChatSummary {
        id: id.clone(),
        kind: ChatKind::Direct,
        title: "Ana".into(),
        avatar_path: None,
        initials: "A".into(),
        last_message_preview: preview.into(),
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
    }
}

#[test]
fn worker_serves_message_loads_and_search_asynchronously() {
    let store = Arc::new(SqliteChatStore::open_in_memory().unwrap());
    let chat = ChatId::new(ANA);
    store
        .upsert_chat(&sample_chat(&chat, "hello searchable world"))
        .unwrap();
    store
        .upsert_message(&MessageItem {
            id: MessageId::new("M1"),
            chat_id: chat.clone(),
            sender_id: UserId::new(ANA),
            sender_name: "Ana".into(),
            outgoing: false,
            timestamp: 100,
            seq: 0,
            kind: MessageKind::Text("hello searchable world".into()),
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
    let (app, worker) = bridge::channel(None);
    let config = WorkerConfig {
        session_db_path: PathBuf::from("/nonexistent/never-opened.db"),
        media_cache_dir: std::env::temp_dir().join("whatsapp-rune-test-media"),
        voip_audio: crate::media::unavailable_voip_audio(),
        voip_video: crate::media::unavailable_voip_video(),
        screen_share: crate::media::unavailable_screen_share(),
        updates: crate::updates::UpdatePolicy::Never,
    };
    let handle = spawn_worker(config, store, worker);
    assert!(app.send(UiCommand::LoadMessages {
        chat: chat.clone(),
        before: None,
        limit: 50,
    }));
    assert!(app.send(UiCommand::LoadMessagesAround {
        chat: chat.clone(),
        message_id: MessageId::new("M1"),
        limit: 10,
    }));
    assert!(app.send(UiCommand::Search {
        request_id: 1,
        query: "searchable".into(),
        chat: None,
        filter: None,
        limit: 20,
    }));
    assert!(app.send(UiCommand::Search {
        request_id: 2,
        query: "world".into(),
        chat: None,
        filter: None,
        limit: 20,
    }));

    let deadline = Instant::now() + Duration::from_secs(5);
    let mut events = Vec::new();
    let mut loaded = false;
    let mut around = false;
    let mut latest_search = false;
    loop {
        app.drain_events(&mut events);
        for event in events.drain(..) {
            match event {
                BackendEvent::MessagesLoaded { messages, .. }
                    if messages.len() == 1 && messages[0].id.as_str() == "M1" =>
                {
                    loaded = true;
                }
                BackendEvent::MessagesAroundLoaded { messages, .. } if messages.len() == 1 => {
                    around = true;
                }
                BackendEvent::SearchResults {
                    request_id: 2,
                    hits,
                    ..
                } if hits.len() == 1 && hits[0].message_id.as_str() == "M1" => {
                    latest_search = true;
                }
                _ => {}
            }
        }
        if loaded && around && latest_search {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for async reads"
        );
        std::thread::sleep(Duration::from_millis(5));
    }

    assert!(app.send(UiCommand::Shutdown));
    let stop_deadline = Instant::now() + Duration::from_secs(5);
    while !handle.is_finished() {
        assert!(Instant::now() < stop_deadline, "worker did not stop");
        std::thread::sleep(Duration::from_millis(5));
    }
    handle.join().unwrap();
}

#[test]
fn worker_lifecycle_connects_reconnects_fails_and_logs_out() {
    let (phase, effects) = step_worker(WorkerPhase::Idle, WorkerEvent::ConnectRequested);
    assert_eq!(phase, WorkerPhase::Connecting);
    assert_eq!(
        effects,
        vec![
            WorkerEffect::StopSession { drain: false },
            WorkerEffect::EmitConnection(ConnectionState::Connecting),
            WorkerEffect::StartSession,
        ]
    );
    let (phase, effects) = step_worker(
        WorkerPhase::Connecting,
        WorkerEvent::SessionStarted { linked: false },
    );
    assert_eq!(phase, WorkerPhase::Linking);
    assert_eq!(
        effects,
        vec![WorkerEffect::EmitConnection(ConnectionState::Linking)]
    );
    let (phase, effects) = step_worker(WorkerPhase::Linking, WorkerEvent::SocketDisconnected);
    assert_eq!(phase, WorkerPhase::Offline);
    assert!(effects.is_empty());
    let (phase, effects) = step_worker(WorkerPhase::Offline, WorkerEvent::ConnectRequested);
    assert_eq!(phase, WorkerPhase::Connecting);
    assert_eq!(effects.len(), 3);
    let (phase, effects) = step_worker(
        WorkerPhase::Connecting,
        WorkerEvent::SessionFailed {
            reason: "offline".into(),
        },
    );
    assert_eq!(phase, WorkerPhase::Offline);
    assert_eq!(
        effects,
        vec![
            WorkerEffect::EmitConnection(ConnectionState::Disconnected {
                reason: "Connection lost. Reconnecting…".into()
            }),
            WorkerEffect::EmitError(
                "You're offline. Check your connection and try again.".into()
            ),
        ]
    );
    let (phase, effects) = step_worker(WorkerPhase::Offline, WorkerEvent::SocketConnected);
    assert_eq!(phase, WorkerPhase::Online);
    assert!(effects.is_empty());
    let (phase, effects) = step_worker(WorkerPhase::Online, WorkerEvent::UserLogout);
    assert_eq!(phase, WorkerPhase::Unlinked);
    assert_eq!(
        effects,
        vec![
            WorkerEffect::StopSession { drain: false },
            WorkerEffect::WipeCore,
            WorkerEffect::RemoveSessionFiles,
            WorkerEffect::ClearOpenChat,
            WorkerEffect::EmitLoggedOut,
            WorkerEffect::EmitAuthNone,
            WorkerEffect::EmitConnection(ConnectionState::Unlinked),
        ]
    );
}

#[test]
fn server_logged_out_maps_reasons_and_never_wipes() {
    use whatsapp_rust::types::events::{ConnectFailureReason, LoggedOut};

    let rig = Rig::new();
    let cases = [
        (
            ConnectFailureReason::AccountLocked,
            false,
            "Your WhatsApp account is temporarily restricted. Your local chats were kept.",
            WorkerPhase::Offline,
        ),
        (
            ConnectFailureReason::UnknownLogout,
            false,
            "WhatsApp closed this session. Try reconnecting or linking again; your local chats were kept.",
            WorkerPhase::Offline,
        ),
        (
            ConnectFailureReason::LoggedOut,
            true,
            "This device was unlinked from WhatsApp. Link again to resume; your local chats were kept.",
            WorkerPhase::Unlinked,
        ),
    ];
    for (reason, expected_remove, expected_text, expected_phase) in cases {
        let event = Event::LoggedOut(Box::new(
            LoggedOut::builder()
                .on_connect(true)
                .reason(reason)
                .build(),
        ));
        let signals = ingest::handle(&rig.core, &event);
        assert_eq!(
            signals,
            vec![Signal::ServerLoggedOut {
                reason: expected_text.to_owned(),
                remove_session: expected_remove,
            }]
        );
        let (next, effects) = step_worker(
            WorkerPhase::Online,
            WorkerEvent::ServerLoggedOut {
                reason: expected_text.to_owned(),
                remove_session: expected_remove,
            },
        );
        assert_eq!(next, expected_phase);
        assert!(!effects.contains(&WorkerEffect::WipeCore));
        assert!(!effects.contains(&WorkerEffect::EmitLoggedOut));
        assert_eq!(
            effects.contains(&WorkerEffect::RemoveSessionFiles),
            expected_remove
        );
        assert!(effects.contains(&WorkerEffect::EmitAuthNone));
        assert!(effects.contains(&WorkerEffect::EmitConnection(
            ConnectionState::Disconnected {
                reason: expected_text.to_owned(),
            }
        )));
        assert!(effects.contains(&WorkerEffect::EmitError(expected_text.to_owned())));
    }
}

pub(super) fn test_worker(core: Arc<Core>, session_db: PathBuf) -> Worker {
    let (signals, _rx) = mpsc::unbounded_channel();
    let mut bg_tasks = JoinSet::new();
    let offline_outbox = spawn_offline_outbox(&mut bg_tasks);
    Worker {
        core,
        session_db,
        session: None,
        active_session: Arc::new(Mutex::new(None)),
        signals,
        generation: 0,
        account_epoch: 0,
        lifecycle: WorkerPhase::Online,
        app_state_sync: AppStateSyncHealth::Clean,
        tasks: JoinSet::new(),
        bg_tasks,
        offline_outbox,
        downloads: Downloads::default(),
        status_downloads: Arc::new(Mutex::new(HashSet::new())),
        export_cancels: Arc::new(Mutex::new(HashMap::new())),
        remote_history_in_flight: Arc::new(Mutex::new(HashMap::new())),
        avatar_checked: Arc::new(Mutex::new(HashSet::new())),
        avatar_in_flight: Arc::new(Mutex::new(HashSet::new())),
        group_info_in_flight: Arc::new(Mutex::new(HashSet::new())),
        latest_search_request: Arc::new(AtomicU64::new(0)),
        avatar_permits: Arc::new(Semaphore::new(AVATAR_CONCURRENCY)),
        download_permits: Arc::new(Semaphore::new(DOWNLOAD_CONCURRENCY)),
        priority_avatar_permits: Arc::new(Semaphore::new(PRIORITY_CONCURRENCY)),
        priority_download_permits: Arc::new(Semaphore::new(PRIORITY_CONCURRENCY)),
        online: false,
        open_chat: None,
        pairing_phone: None,
        pending_account_switch: None,
        startup_housekeeping: None,
        startup_reads: None,
        update_policy: crate::updates::UpdatePolicy::Never,
        voip: VoipManager::with_media_and_screen(
            crate::media::unavailable_voip_audio(),
            crate::media::unavailable_voip_video(),
            crate::media::unavailable_screen_share(),
        ),
        draft_writes: DraftWrites::default(),
    }
}

#[tokio::test]
async fn worker_server_logged_out_keeps_app_db_backups_and_media() {
    let dir = std::env::temp_dir().join(format!(
        "wr-server-logout-{}-{}",
        std::process::id(),
        super::core::now()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let app_db = dir.join("app.db");
    let backup = dir.join("app.db.backup-v38");
    let session_db = dir.join("session.db");
    let cache_dir = dir.join("cache");
    let store = Arc::new(SqliteChatStore::open(&app_db).unwrap());
    let chat_id = ChatId::new(ANA);
    store.upsert_chat(&sample_chat(&chat_id, "keep me")).unwrap();
    std::fs::write(&backup, b"backup-bytes").unwrap();
    std::fs::write(&session_db, b"session-bytes").unwrap();
    let (app, bridge_worker) = bridge::channel(None);
    let core = Arc::new(Core::new(store.clone(), bridge_worker.sink(), cache_dir));
    std::fs::create_dir_all(&core.media_dir).unwrap();
    let media_file = core.media_dir.join("photo.jpg");
    std::fs::write(&media_file, b"photo-bytes").unwrap();
    let mut worker = test_worker(core.clone(), session_db.clone());
    worker.open_chat = Some(chat_id.clone());

    worker
        .server_logged_out("locked".into(), false)
        .await;
    assert!(session_db.exists());
    assert!(store.get_chat(&chat_id).unwrap().is_some());
    assert!(backup.exists());
    assert!(media_file.exists());
    assert_eq!(worker.open_chat, Some(chat_id.clone()));

    worker
        .server_logged_out("unlinked".into(), true)
        .await;
    assert!(!session_db.exists());
    assert!(store.get_chat(&chat_id).unwrap().is_some());
    assert!(backup.exists());
    assert!(media_file.exists());
    let mut events = Vec::new();
    app.drain_events(&mut events);
    assert!(!events.iter().any(|e| matches!(e, BackendEvent::LoggedOut)));

    std::fs::write(&session_db, b"session-bytes").unwrap();
    let external = rusqlite::Connection::open(&app_db).unwrap();
    external
        .execute(
            "CREATE TRIGGER fail_chat_delete BEFORE DELETE ON chats
             BEGIN SELECT RAISE(ABORT, 'disk full'); END",
            [],
        )
        .unwrap();
    drop(external);
    worker.user_logout().await;
    assert!(session_db.exists());
    assert!(store.get_chat(&chat_id).unwrap().is_some());

    let external = rusqlite::Connection::open(&app_db).unwrap();
    external.execute("DROP TRIGGER fail_chat_delete", []).unwrap();
    drop(external);
    worker.user_logout().await;
    assert!(!session_db.exists());
    assert!(store.get_chat(&chat_id).unwrap().is_none());
    assert!(!backup.exists());
    assert!(!media_file.exists());
    let _ = std::fs::remove_dir_all(&dir);
}

fn zlib_stored(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len() + 64);
    out.extend_from_slice(&[0x78, 0x01]);
    let chunks: Vec<&[u8]> = if data.is_empty() {
        vec![&[]]
    } else {
        data.chunks(65535).collect()
    };
    for (idx, chunk) in chunks.iter().enumerate() {
        let is_final = idx + 1 == chunks.len();
        out.push(if is_final { 0x01 } else { 0x00 });
        let len = chunk.len() as u16;
        out.extend_from_slice(&len.to_le_bytes());
        out.extend_from_slice(&(!len).to_le_bytes());
        out.extend_from_slice(chunk);
    }
    let mut s1 = 1u32;
    let mut s2 = 0u32;
    for &byte in data {
        s1 = (s1 + u32::from(byte)) % 65521;
        s2 = (s2 + s1) % 65521;
    }
    let adler = (s2 << 16) | s1;
    out.extend_from_slice(&adler.to_be_bytes());
    out
}

#[test]
fn history_sync_and_recovery_keep_chunk_pending_on_storage_failure() {
    use whatsapp_rust::waproto::protobuf::Message as _;

    let dir = std::env::temp_dir().join(format!(
        "wr-h1-staging-{}-{}",
        std::process::id(),
        super::core::now()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let app_db = dir.join("app.db");
    let store = Arc::new(SqliteChatStore::open(&app_db).unwrap());
    let (_app, bridge_worker) = bridge::channel(None);
    let core = Core::new(store.clone(), bridge_worker.sink(), dir.join("cache"));

    let mut msg_key = wa::MessageKey::default();
    msg_key.id = Some("H1-MSG".into());
    msg_key.from_me = Some(false);
    let mut info = wa::WebMessageInfo::default();
    info.key = MessageField::some(msg_key);
    info.message = MessageField::some(wa::Message::text("recover me"));
    info.message_timestamp = Some(100);
    let mut entry = wa::HistorySyncMsg::default();
    entry.message = MessageField::some(info);
    let mut conversation = wa::Conversation::default();
    conversation.id = ANA.into();
    conversation.messages = vec![entry];
    let mut sync = wa::HistorySync::default();
    sync.conversations = vec![conversation];
    let raw = sync.encode_to_vec();
    let compressed = zlib_stored(&raw);

    let key = StagedHistoryKey {
        chat: ANA.into(),
        sender: ANA.into(),
        id: "chunk-h1".into(),
    };
    store
        .stage_history_chunk(&key, &StagedHistoryMeta::default(), &compressed, 100)
        .unwrap();

    let external = rusqlite::Connection::open(&app_db).unwrap();
    external
        .execute(
            "CREATE TRIGGER fail_msg_insert BEFORE INSERT ON messages
             BEGIN SELECT RAISE(ABORT, 'disk full'); END",
            [],
        )
        .unwrap();
    drop(external);

    let lazy = whatsapp_rust::types::events::LazyHistorySync::new(
        compressed.clone().into(),
        raw.len(),
        0,
        Some(1),
        Some(50),
    );
    let before = core.storage_failures();
    let _ = ingest::handle(&core, &Event::HistorySync(Box::new(lazy)));
    assert!(core.storage_failures() > before);
    let pending = store.list_pending_staged_history_chunks().unwrap();
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].compressed, compressed);

    let before = core.storage_failures();
    recover_staged_chunks(&core);
    assert!(core.storage_failures() > before);
    let pending = store.list_pending_staged_history_chunks().unwrap();
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].compressed, compressed);

    let external = rusqlite::Connection::open(&app_db).unwrap();
    external.execute("DROP TRIGGER fail_msg_insert", []).unwrap();
    drop(external);
    let corrupt_key = StagedHistoryKey {
        chat: ANA.into(),
        sender: ANA.into(),
        id: "chunk-corrupt".into(),
    };
    store
        .stage_history_chunk(&corrupt_key, &StagedHistoryMeta::default(), b"not-zlib", 101)
        .unwrap();

    recover_staged_chunks(&core);
    assert!(
        store
            .list_pending_staged_history_chunks()
            .unwrap()
            .is_empty()
    );
    assert!(
        store
            .get_message(&ChatId::new(ANA), &MessageId::new("H1-MSG"))
            .unwrap()
            .is_some()
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn session_replay_respects_cooldown() {
    let t0 = Instant::now();
    let (p, r) = step_session_replay(SessionReplay::Ready, SessionReplayEvent::SocketConnected, t0);
    assert!(r);
    let (p2, r) = step_session_replay(p, SessionReplayEvent::SocketConnected, t0 + Duration::from_secs(5));
    assert!(!r && p2 == p);
    let (_, r) = step_session_replay(p, SessionReplayEvent::SocketConnected, t0 + SESSION_REPLAY_COOLDOWN);
    assert!(r);
}

#[test]
fn history_sync_machine_handles_initial_sync_and_progress() {
    let (phase, effects) = step_history_sync(SyncPhase::Idle, SyncEvent::Paired);
    assert_eq!(phase, SyncPhase::AwaitingInitialSync);
    assert_eq!(effects, vec![SyncEffect::EmitSyncingInitial]);
    let (phase, effects) = step_history_sync(phase, SyncEvent::Connected);
    assert_eq!(phase, SyncPhase::AwaitingInitialSync);
    assert_eq!(effects, vec![SyncEffect::EmitSyncingInitial]);
    let (phase, effects) = step_history_sync(phase, SyncEvent::OfflineSyncCompleted);
    assert_eq!(phase, SyncPhase::AwaitingInitialSync);
    assert_eq!(effects, vec![SyncEffect::RefreshAvatars]);
    let (phase, effects) = step_history_sync(
        phase,
        SyncEvent::Progress {
            done: true,
            has_chats: false,
        },
    );
    assert_eq!(phase, SyncPhase::AwaitingInitialSync);
    assert_eq!(effects, vec![SyncEffect::EmitSyncingInitial]);
    let (phase, effects) = step_history_sync(
        phase,
        SyncEvent::Progress {
            done: false,
            has_chats: false,
        },
    );
    assert_eq!(phase, SyncPhase::AwaitingInitialSync);
    assert!(effects.is_empty());
    let (phase, effects) = step_history_sync(
        phase,
        SyncEvent::Progress {
            done: false,
            has_chats: true,
        },
    );
    assert_eq!(phase, SyncPhase::Syncing);
    assert!(effects.is_empty());
    let (phase, effects) = step_history_sync(phase, SyncEvent::OfflineSyncCompleted);
    assert_eq!(phase, SyncPhase::Syncing);
    assert_eq!(effects, vec![SyncEffect::RefreshAvatars]);
    let (phase, effects) = step_history_sync(
        phase,
        SyncEvent::Progress {
            done: true,
            has_chats: true,
        },
    );
    assert_eq!(phase, SyncPhase::Idle);
    assert_eq!(
        effects,
        vec![SyncEffect::EmitConnected, SyncEffect::RefreshAvatars]
    );
}

#[test]
fn history_sync_machine_handles_connected_and_disconnected() {
    let (phase, effects) = step_history_sync(SyncPhase::Idle, SyncEvent::Connected);
    assert_eq!(phase, SyncPhase::Idle);
    assert_eq!(effects, vec![SyncEffect::EmitConnected]);
    let (phase, effects) =
        step_history_sync(SyncPhase::AwaitingInitialSync, SyncEvent::Disconnected);
    assert_eq!(phase, SyncPhase::AwaitingInitialSyncDisconnected);
    assert!(effects.is_empty());
    let (phase, effects) = step_history_sync(phase, SyncEvent::Connected);
    assert_eq!(phase, SyncPhase::AwaitingInitialSync);
    assert_eq!(effects, vec![SyncEffect::EmitSyncingInitial]);
    let (phase, effects) = step_history_sync(SyncPhase::Syncing, SyncEvent::Connected);
    assert_eq!(phase, SyncPhase::Syncing);
    assert!(effects.is_empty());
    let (phase, effects) = step_history_sync(SyncPhase::Syncing, SyncEvent::Disconnected);
    assert_eq!(phase, SyncPhase::Idle);
    assert!(effects.is_empty());
    let (phase, effects) = step_history_sync(SyncPhase::Idle, SyncEvent::OfflineSyncCompleted);
    assert_eq!(phase, SyncPhase::Idle);
    assert_eq!(
        effects,
        vec![SyncEffect::EmitConnected, SyncEffect::RefreshAvatars]
    );
}

#[test]
fn history_sync_machine_times_out_initial_sync_and_active_sync() {
    assert_eq!(
        SyncPhase::AwaitingInitialSync.idle_timeout(),
        Some(INITIAL_SYNC_IDLE)
    );
    assert_eq!(SyncPhase::Syncing.idle_timeout(), Some(SYNC_IDLE));
    assert_eq!(SyncPhase::Idle.idle_timeout(), None);
    assert_eq!(
        SyncPhase::AwaitingInitialSyncDisconnected.idle_timeout(),
        None
    );
    for phase in [SyncPhase::AwaitingInitialSync, SyncPhase::Syncing] {
        let (next, effects) = step_history_sync(phase, SyncEvent::IdleTimeout);
        assert_eq!(next, SyncPhase::Idle);
        assert_eq!(
            effects,
            vec![
                SyncEffect::EmitConnectedIfLoggedIn,
                SyncEffect::RefreshAvatars
            ]
        );
    }
    for phase in [SyncPhase::Idle, SyncPhase::AwaitingInitialSyncDisconnected] {
        let (next, effects) = step_history_sync(phase, SyncEvent::IdleTimeout);
        assert_eq!(next, phase);
        assert!(effects.is_empty());
    }
}

#[test]
fn remote_history_machine_matches_session_and_timeouts() {
    let (phase, outcome) = step_remote_history(
        RemoteHistoryPhase::Requesting,
        RemoteHistoryEvent::RequestIdAcquired {
            request_id: "req-1",
        },
    );
    assert_eq!(
        phase,
        RemoteHistoryPhase::Awaiting {
            session_id: "req-1".into()
        }
    );
    assert_eq!(outcome, RemoteHistoryOutcome::Awaiting);
    let (_, outcome) = step_remote_history(
        phase.clone(),
        RemoteHistoryEvent::Synced {
            session_id: "other",
            chat_matched: false,
        },
    );
    assert_eq!(outcome, RemoteHistoryOutcome::Stay);
    let (_, outcome) = step_remote_history(
        phase.clone(),
        RemoteHistoryEvent::Synced {
            session_id: "req-1",
            chat_matched: false,
        },
    );
    assert_eq!(outcome, RemoteHistoryOutcome::Complete);
    let (_, outcome) = step_remote_history(
        phase.clone(),
        RemoteHistoryEvent::Timeout {
            request_id: "req-2",
        },
    );
    assert_eq!(outcome, RemoteHistoryOutcome::Stay);
    let (_, outcome) = step_remote_history(
        phase.clone(),
        RemoteHistoryEvent::Timeout {
            request_id: "req-1",
        },
    );
    assert_eq!(outcome, RemoteHistoryOutcome::Complete);
    let (_, outcome) = step_remote_history(phase, RemoteHistoryEvent::Failed);
    assert_eq!(outcome, RemoteHistoryOutcome::Complete);
    let (_, outcome) = step_remote_history(
        RemoteHistoryPhase::Requesting,
        RemoteHistoryEvent::Disconnected,
    );
    assert_eq!(outcome, RemoteHistoryOutcome::Complete);
}

#[tokio::test]
async fn prepare_then_send_uses_fresh_active_session() {
    let delivery = || super::outgoing::Delivery {
        chat: ChatId::new(ANA),
        id: MessageId::new("SWAP-1"),
        message: wa::Message::text("hi"),
        mode: super::outgoing::DeliveryMode::Initial,
    };
    for swapped in [Some("new"), None] {
        let (old_tx, mut old_rx) = mpsc::unbounded_channel();
        let (new_tx, mut new_rx) = mpsc::unbounded_channel();
        let active = Arc::new(Mutex::new(Some(("old", old_tx))));
        let (go_tx, go_rx) = oneshot::channel();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let seen_c = seen.clone();
        let task = tokio::spawn(dispatch_to_active_session(
            active.clone(),
            async move {
                let _ = go_rx.await;
                Some(delivery())
            },
            move |client, _| {
                let seen = seen_c.clone();
                async move {
                    lock(&seen).push(client);
                }
            },
        ));
        *lock(&active) = swapped.map(|name| (name, new_tx));
        let _ = go_tx.send(());
        task.await.unwrap();
        assert!(old_rx.try_recv().is_err());
        if swapped.is_some() {
            new_rx.recv().await.unwrap().await;
        }
        assert_eq!(*lock(&seen), vec![swapped]);
    }
}
