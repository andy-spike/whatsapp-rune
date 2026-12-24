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
    let store = Arc::new(MemStore::default());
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
            BackendEvent::ContactsLoaded(Vec::new()),
            BackendEvent::LabelsLoaded(Vec::new()),
            BackendEvent::QuickRepliesLoaded(Vec::new()),
            BackendEvent::SettingsLoaded(settings.clone()),
            BackendEvent::ChatsLoaded {
                filter: ChatFilter::Archived,
                chats: Vec::new()
            },
            BackendEvent::ChatsLoaded {
                filter: ChatFilter::Locked,
                chats: Vec::new()
            },
            BackendEvent::StatusesLoaded(Vec::new()),
            BackendEvent::ArchivedStatusesLoaded(Vec::new()),
            BackendEvent::CallLogsLoaded(Vec::new()),
        ]
    );
    assert_eq!(store.load_settings().unwrap(), settings);
}

#[test]
fn worker_serves_message_loads_and_search_asynchronously() {
    let store = Arc::new(SqliteChatStore::open_in_memory().unwrap());
    let chat = ChatId::new(ANA);
    store
        .upsert_chat(&ChatSummary {
            id: chat.clone(),
            kind: ChatKind::Direct,
            title: "Ana".into(),
            avatar_path: None,
            initials: "A".into(),
            last_message_preview: "hello searchable world".into(),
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
    let (phase, effects) = step_worker(WorkerPhase::Online, WorkerEvent::LoggedOut);
    assert_eq!(phase, WorkerPhase::Unlinked);
    assert_eq!(
        effects,
        vec![
            WorkerEffect::StopSession { drain: false },
            WorkerEffect::RemoveSessionFiles,
            WorkerEffect::WipeCore,
            WorkerEffect::ClearOpenChat,
            WorkerEffect::EmitLoggedOut,
            WorkerEffect::EmitAuthNone,
            WorkerEffect::EmitConnection(ConnectionState::Unlinked),
        ]
    );
}

#[test]
fn session_replay_runs_once_per_session() {
    let (phase, replay) =
        step_session_replay(SessionReplay::Fresh, SessionReplayEvent::SocketConnected);
    assert_eq!(phase, SessionReplay::Replayed);
    assert!(replay);
    let (phase, replay) = step_session_replay(phase, SessionReplayEvent::SocketConnected);
    assert_eq!(phase, SessionReplay::Replayed);
    assert!(!replay);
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
