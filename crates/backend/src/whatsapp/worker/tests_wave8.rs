use super::tests::{sample_chat, test_worker};
use super::*;
use crate::domain::{AppSettings, ChatDraft, ChatNotify, ContactInfo, MediaMeta, MediaStatus};
use crate::storage::OfflineActionKind;
use crate::whatsapp::outgoing;
use crate::whatsapp::test_support::*;
use async_trait::async_trait;
use whatsapp_rust::download::MediaType;
use whatsapp_rust::types::events::ServerAck;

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

fn outgoing_item(chat: &ChatId, id: &str, body: &str, receipt: ReceiptState) -> MessageItem {
    MessageItem {
        id: MessageId::new(id),
        chat_id: chat.clone(),
        sender_id: UserId::new("15559999999@s.whatsapp.net"),
        sender_name: "You".into(),
        outgoing: true,
        timestamp: core::now(),
        seq: 0,
        kind: MessageKind::Text(body.into()),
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
    }
}

#[tokio::test]
async fn c1_partial_logout_wipe_failure_skips_settings_loaded_and_normal_bg_tasks() {
    let dir = temp_dir("wr-w8-c1-logout");
    let app_db = dir.join("app.db");
    let session_db = dir.join("session.db");
    let cache_blocker = dir.join("cache");
    std::fs::write(&cache_blocker, b"not-a-dir").unwrap();
    std::fs::write(&session_db, b"session").unwrap();
    let store = Arc::new(SqliteChatStore::open(&app_db).unwrap());
    let locked_settings = AppSettings {
        app_lock_hash: Some("$argon2id$secret".into()),
        ..AppSettings::default()
    };
    store.save_settings(&locked_settings).unwrap();
    let chat = ChatId::new(ANA);
    store.upsert_chat(&sample_chat(&chat, "old")).unwrap();

    let (app, bridge_worker) = bridge::channel(None);
    let core = Arc::new(Core::new(store.clone(), bridge_worker.sink(), cache_blocker));
    let mut worker = test_worker(core.clone(), session_db);

    assert!(!worker.user_logout().await);
    assert!(core.is_quarantined());
    assert_eq!(worker.bg_tasks.len(), 1);
    assert!(store.get_chat(&chat).unwrap().is_none());
    assert_eq!(
        core.settings().app_lock_hash.as_deref(),
        Some("$argon2id$secret")
    );

    let mut events = Vec::new();
    app.drain_events(&mut events);
    assert!(
        !events
            .iter()
            .any(|event| matches!(event, BackendEvent::SettingsLoaded(_)))
    );
    assert!(
        events
            .iter()
            .any(|event| matches!(event, BackendEvent::LogoutFailed { .. }))
    );

    let (tx, rx) = oneshot::channel();
    worker.enqueue(async move {
        let _ = tx.send(());
    });
    tokio::time::timeout(Duration::from_secs(2), rx)
        .await
        .expect("offline outbox should stay available for retry")
        .unwrap();

    worker.bg_tasks.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn h1_revoke_edit_react_wait_for_ack_and_disconnect_fails_cleanly() {
    let dir = temp_dir("wr-w8-h1-ack-gate");
    let store = Arc::new(SqliteChatStore::open_in_memory().unwrap());
    let (app, bridge_worker) = bridge::channel(None);
    let core = Arc::new(Core::new(store.clone(), bridge_worker.sink(), dir.join("cache")));
    core.set_own(jid::parse("15559999999@s.whatsapp.net").as_ref(), None);
    let mut worker = test_worker(core.clone(), dir.join("session.db"));
    let chat = ChatId::new(ANA);
    store.upsert_chat(&sample_chat(&chat, "h1")).unwrap();

    let revoke_id = MessageId::new("H1-REV");
    let edit_id = MessageId::new("H1-EDIT");
    let react_id = MessageId::new("H1-REACT");
    let raw_v1 =
        whatsapp_rust::waproto::protobuf::Message::encode_to_vec(&wa::Message::text("v1"));
    let raw_v2 =
        whatsapp_rust::waproto::protobuf::Message::encode_to_vec(&wa::Message::text("v2"));
    store
        .upsert_message(&outgoing_item(&chat, "H1-REV", "keep", ReceiptState::Sent))
        .unwrap();
    store
        .upsert_message(&outgoing_item(&chat, "H1-EDIT", "v1", ReceiptState::Sent))
        .unwrap();
    store
        .set_raw_message(&chat, &edit_id, &raw_v1)
        .unwrap();
    store
        .upsert_message(&outgoing_item(&chat, "H1-REACT", "hi", ReceiptState::Sent))
        .unwrap();

    actions::apply_revoke_result(&core, &chat, &revoke_id, "ST-REV-DISC".into());
    actions::apply_edit_result(&core, &chat, &edit_id, "ST-EDIT-DISC".into(), "v2", &raw_v2);
    actions::apply_react_result(
        &core,
        &chat,
        &react_id,
        "ST-REACT-DISC".into(),
        "🔥".into(),
        UserId::new("15559999999@s.whatsapp.net"),
    );

    assert!(!store.get_message(&chat, &revoke_id).unwrap().unwrap().deleted);
    assert_eq!(
        store.get_message(&chat, &edit_id).unwrap().unwrap().kind,
        MessageKind::Text("v1".into())
    );
    assert!(
        store
            .get_message(&chat, &react_id)
            .unwrap()
            .unwrap()
            .reactions
            .is_empty()
    );

    worker.signal(Signal::Disconnected).await;

    assert!(!store.get_message(&chat, &revoke_id).unwrap().unwrap().deleted);
    assert_eq!(
        store.get_message(&chat, &edit_id).unwrap().unwrap().kind,
        MessageKind::Text("v1".into())
    );
    assert!(
        store
            .get_message(&chat, &react_id)
            .unwrap()
            .unwrap()
            .reactions
            .is_empty()
    );
    assert!(core.take_all_pending_actions().is_empty());

    let mut events = Vec::new();
    app.drain_events(&mut events);
    assert!(events.iter().any(|event| matches!(
        event,
        BackendEvent::Error { chat: Some(c), message }
            if c == &chat && message == "Couldn't confirm delete for everyone before disconnecting. Try again."
    )));
    assert!(events.iter().any(|event| matches!(
        event,
        BackendEvent::Error { chat: Some(c), message }
            if c == &chat && message == "Couldn't confirm message edit before disconnecting. Try again."
    )));
    assert!(events.iter().any(|event| matches!(
        event,
        BackendEvent::Error { chat: Some(c), message }
            if c == &chat && message == "Couldn't confirm reaction before disconnecting. Try again."
    )));

    actions::apply_revoke_result(&core, &chat, &revoke_id, "ST-REV-END".into());
    worker.end_session(false).await;
    assert!(!store.get_message(&chat, &revoke_id).unwrap().unwrap().deleted);
    assert!(core.take_all_pending_actions().is_empty());

    let media_file = core.media_dir.join("h1-commit.bin");
    std::fs::create_dir_all(&core.media_dir).unwrap();
    std::fs::write(&media_file, b"secret").unwrap();
    let mut rev_media = outgoing_item(&chat, "H1-REV-ACK", "", ReceiptState::Sent);
    rev_media.kind = MessageKind::Image {
        media: MediaMeta {
            mime_type: "image/jpeg".into(),
            local_path: Some(media_file.clone()),
            status: MediaStatus::Ready,
            ..MediaMeta::default()
        },
        caption: Some("secret".into()),
    };
    store.upsert_message(&rev_media).unwrap();
    store
        .set_raw_message(&chat, &rev_media.id, b"secret-raw")
        .unwrap();
    actions::apply_revoke_result(&core, &chat, &rev_media.id, "ST-REV-ACK".into());
    assert!(!store.get_message(&chat, &rev_media.id).unwrap().unwrap().deleted);
    assert!(media_file.exists());
    ingest::server_ack(
        &core,
        &ServerAck::builder()
            .id("ST-REV-ACK".into())
            .class("message".into())
            .build(),
    );
    let scrubbed = store.get_message(&chat, &rev_media.id).unwrap().unwrap();
    assert!(scrubbed.deleted);
    assert_eq!(scrubbed.kind, MessageKind::Text(String::new()));
    assert!(store.get_raw_message(&chat, &rev_media.id).unwrap().is_none());
    assert!(!media_file.exists());

    worker.bg_tasks.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn h3_failed_startup_wipe_quarantines_skips_account_loads_and_gates_commands() {
    let dir = temp_dir("wr-w8-h3-startup-quarantine");
    let app_db = dir.join("app.db");
    let session_db = dir.join("session.db");
    let cache_blocker = dir.join("cache");
    std::fs::write(&cache_blocker, b"not-a-dir").unwrap();
    let store = Arc::new(SqliteChatStore::open(&app_db).unwrap());
    store.clear_account_data().unwrap();
    store.clear_wipe_session().unwrap();
    let chat = ChatId::new(ANA);
    store.upsert_chat(&sample_chat(&chat, "residual")).unwrap();
    store
        .upsert_contact(&ContactInfo {
            id: UserId::new(ANA),
            name: Some("Ana".into()),
            push_name: None,
            phone: None,
            about: None,
            avatar_path: None,
            username: None,
        })
        .unwrap();
    store
        .save_draft(
            &chat,
            &ChatDraft {
                text: "residual-draft".into(),
                reply: None,
                mentions: Vec::new(),
                updated_at: 10,
            },
        )
        .unwrap();

    let (app, worker_bridge) = bridge::channel(None);
    let config = WorkerConfig {
        session_db_path: session_db.clone(),
        media_cache_dir: cache_blocker.clone(),
        voip_audio: crate::media::unavailable_voip_audio(),
        voip_video: crate::media::unavailable_voip_video(),
        screen_share: crate::media::unavailable_screen_share(),
        updates: crate::updates::UpdatePolicy::Never,
    };
    let handle = tokio::spawn(run_worker(config, store.clone(), worker_bridge));

    let deadline = Instant::now() + Duration::from_secs(5);
    let mut events = Vec::new();
    while !events
        .iter()
        .any(|event| matches!(event, BackendEvent::LogoutFailed { .. }))
    {
        app.drain_events(&mut events);
        if !events
            .iter()
            .any(|event| matches!(event, BackendEvent::LogoutFailed { .. }))
        {
            assert!(Instant::now() < deadline, "timed out waiting for LogoutFailed");
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }
    assert!(app.send(UiCommand::SendText {
        chat: chat.clone(),
        text: "blocked".into(),
        reply_to: None,
        reply_chat: None,
        mentions: Vec::new(),
    }));
    assert!(app.send(UiCommand::UpdateSettings(AppSettings {
        notification_sound: false,
        ..AppSettings::default()
    })));
    assert!(app.send(UiCommand::LoadDatabaseHealth));
    assert!(app.send(UiCommand::Shutdown));
    handle.await.unwrap();
    app.drain_events(&mut events);

    assert!(
        !events
            .iter()
            .any(|event| matches!(event, BackendEvent::SettingsLoaded(_)))
    );
    assert!(
        !events
            .iter()
            .any(|event| matches!(event, BackendEvent::ChatsLoaded { .. }))
    );
    assert!(
        !events
            .iter()
            .any(|event| matches!(event, BackendEvent::ContactsLoaded(_)))
    );
    assert!(
        !events
            .iter()
            .any(|event| matches!(event, BackendEvent::DraftsLoaded(_)))
    );
    assert!(store.list_messages(&chat, None, 10).unwrap().is_empty());
    assert!(store.load_settings().unwrap().notification_sound);

    let (_app2, bridge_worker2) = bridge::channel(None);
    let core2 = Arc::new(Core::new(store.clone(), bridge_worker2.sink(), cache_blocker));
    core2.set_quarantined(true);
    let mut worker2 = test_worker(core2, session_db);
    worker2
        .command(UiCommand::SaveDraft {
            chat: chat.clone(),
            draft: Some(ChatDraft {
                text: "blocked-draft".into(),
                reply: None,
                mentions: Vec::new(),
                updated_at: 20,
            }),
        })
        .await;
    worker2
        .command(UiCommand::SetChatNotify {
            chat: chat.clone(),
            notify_for: ChatNotify::Highlights,
        })
        .await;
    worker2.command(UiCommand::ClearArchivedStatuses).await;
    assert_eq!(store.get_draft(&chat).unwrap().unwrap().text, "residual-draft");
    assert_eq!(
        store.get_chat(&chat).unwrap().unwrap().notify_for,
        ChatNotify::All
    );

    worker2.bg_tasks.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn h4_flush_and_disconnect_upgrade_handed_to_socket_and_timeout_marks_handed() {
    let dir = temp_dir("wr-w8-h4-handed");
    let store = Arc::new(SqliteChatStore::open_in_memory().unwrap());
    let (_app, bridge_worker) = bridge::channel(None);
    let core = Arc::new(Core::new(store.clone(), bridge_worker.sink(), dir.join("cache")));
    core.set_own(jid::parse("15559999999@s.whatsapp.net").as_ref(), None);
    let mut worker = test_worker(core.clone(), dir.join("session.db"));
    let chat = ChatId::new(ANA);
    store.upsert_chat(&sample_chat(&chat, "h4")).unwrap();

    let flush_delivery = outgoing::text(&core, &chat, "flush me".into(), None, Vec::new()).unwrap();
    let flush_id = flush_delivery.id.clone();
    lock(&core.sending).remove(flush_id.as_str());
    store
        .enqueue_offline_action(
            &chat,
            &OfflineActionKind::SendMessage {
                message_id: flush_id.clone(),
                handed_to_socket: false,
            },
            1,
        )
        .unwrap();
    let store_check = store.clone();
    let chat_check = chat.clone();
    let id_check = flush_id.clone();
    let observed = Arc::new(Mutex::new(None));
    let observed_c = observed.clone();
    actions::flush_offline_queue_with(core.clone(), || true, move |_, _, _, _| {
        let store_check = store_check.clone();
        let chat_check = chat_check.clone();
        let id_check = id_check.clone();
        let observed_c = observed_c.clone();
        async move {
            *lock(&observed_c) = store_check
                .queued_offline_send_state(&chat_check, &id_check)
                .unwrap();
            actions::OfflineExecResult::Succeeded
        }
    })
    .await;
    assert_eq!(*lock(&observed), Some(true));
    assert_eq!(
        store.queued_offline_send_state(&chat, &flush_id).unwrap(),
        Some(true)
    );

    let disc_delivery = outgoing::text(&core, &chat, "disc me".into(), None, Vec::new()).unwrap();
    let disc_id = disc_delivery.id.clone();
    store
        .enqueue_offline_action(
            &chat,
            &OfflineActionKind::SendMessage {
                message_id: disc_id.clone(),
                handed_to_socket: false,
            },
            2,
        )
        .unwrap();
    assert_eq!(
        store.queued_offline_send_state(&chat, &disc_id).unwrap(),
        Some(false)
    );
    lock(&core.sending).insert(disc_id.0.clone(), chat.clone());
    worker.signal(Signal::Disconnected).await;
    assert_eq!(
        store.queued_offline_send_state(&chat, &disc_id).unwrap(),
        Some(true)
    );

    let timed_out = outgoing::text(&core, &chat, "timeout".into(), None, Vec::new()).unwrap();
    let timeout_id = timed_out.id.clone();
    outgoing::deliver_with(core.clone(), timed_out, |_, _, _, _| async {
        Err("timed out".to_owned())
    })
    .await;
    assert_eq!(
        store.queued_offline_send_state(&chat, &timeout_id).unwrap(),
        Some(true)
    );

    let offline_send = outgoing::text(&core, &chat, "offline".into(), None, Vec::new()).unwrap();
    let offline_id = offline_send.id.clone();
    outgoing::deliver_with(core, offline_send, |_, _, _, _| async {
        Err("not connected".to_owned())
    })
    .await;
    assert_eq!(
        store.queued_offline_send_state(&chat, &offline_id).unwrap(),
        Some(false)
    );

    worker.bg_tasks.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
}

struct GateUploader {
    entered: tokio::sync::Notify,
    release: tokio::sync::Notify,
}

#[async_trait]
impl outgoing::MediaUploader for GateUploader {
    async fn upload_media(
        &self,
        _id: &MessageId,
        _bytes: Vec<u8>,
        _media_type: MediaType,
    ) -> std::result::Result<outgoing::UploadFields, String> {
        self.entered.notify_one();
        self.release.notified().await;
        Ok(outgoing::UploadFields {
            url: "https://example.invalid/up".into(),
            direct_path: "/v/up".into(),
            media_key: [1u8; 32],
            file_enc_sha256: [2u8; 32],
            file_sha256: [3u8; 32],
            file_length: 4,
            media_key_timestamp: 100,
            streaming_sidecar: None,
        })
    }
}

#[tokio::test]
async fn m6_requeue_leaves_actively_uploading_message_pending() {
    let dir = temp_dir("wr-w8-m6-uploading");
    let store = Arc::new(SqliteChatStore::open_in_memory().unwrap());
    let (_app, bridge_worker) = bridge::channel(None);
    let core = Arc::new(Core::new(store.clone(), bridge_worker.sink(), dir.join("cache")));
    let mut worker = test_worker(core.clone(), dir.join("session.db"));
    let chat = ChatId::new(ANA);
    store.upsert_chat(&sample_chat(&chat, "m6")).unwrap();

    let id = MessageId::new("UP-1");
    let file_path = dir.join("img.jpg");
    std::fs::write(&file_path, b"jpeg").unwrap();
    let mut item = outgoing_item(&chat, "UP-1", "", ReceiptState::Pending);
    item.kind = MessageKind::Image {
        media: MediaMeta {
            mime_type: "image/jpeg".into(),
            local_path: Some(file_path),
            status: MediaStatus::Ready,
            ..MediaMeta::default()
        },
        caption: None,
    };
    store.upsert_message(&item).unwrap();
    lock(&core.sending).insert(id.0.clone(), chat.clone());

    let uploader = Arc::new(GateUploader {
        entered: tokio::sync::Notify::new(),
        release: tokio::sync::Notify::new(),
    });
    let entered = uploader.entered.notified();
    let upload_core = core.clone();
    let upload_item = item.clone();
    let upload_gate = uploader.clone();
    let task = tokio::spawn(async move {
        outgoing::upload_with(&upload_core, upload_gate.as_ref(), &upload_item).await
    });
    entered.await;
    assert!(core.is_uploading(id.as_str()));

    worker.signal(Signal::Disconnected).await;
    assert_eq!(
        store.get_message(&chat, &id).unwrap().unwrap().receipt,
        ReceiptState::Pending
    );
    assert!(lock(&core.sending).contains_key(id.as_str()));

    uploader.release.notify_one();
    assert!(task.await.unwrap().is_some());
    assert!(!core.is_uploading(id.as_str()));

    let id2 = MessageId::new("UP-2");
    store
        .upsert_message(&outgoing_item(&chat, "UP-2", "no raw", ReceiptState::Pending))
        .unwrap();
    lock(&core.sending).insert(id2.0.clone(), chat.clone());
    worker.signal(Signal::Disconnected).await;
    assert_eq!(
        store.get_message(&chat, &id2).unwrap().unwrap().receipt,
        ReceiptState::Failed
    );
    assert!(!lock(&core.sending).contains_key(id2.as_str()));

    worker.bg_tasks.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn opus_l1_interactive_claim_persists_when_deferred_offline_until_terminal_outcome() {
    let dir = temp_dir("wr-w8-l1-interactive");
    let store = Arc::new(SqliteChatStore::open_in_memory().unwrap());
    let (_app, bridge_worker) = bridge::channel(None);
    let core = Arc::new(Core::new(store.clone(), bridge_worker.sink(), dir.join("cache")));
    core.set_own(jid::parse("15559999999@s.whatsapp.net").as_ref(), None);
    let chat = ChatId::new(ANA);
    store.upsert_chat(&sample_chat(&chat, "l1")).unwrap();

    let key1 = core::InteractiveKey {
        chat: chat.clone(),
        message_id: MessageId::new("CARD-1"),
        card_index: 0,
    };
    core.claim_interactive_response(&key1, core::InteractiveResponseKind::Single)
        .unwrap();
    let d1 = outgoing::text(&core, &chat, "reply-1".into(), None, Vec::new()).unwrap();
    let id1 = d1.id.clone();
    core.register_interactive_response(id1.clone(), key1.clone(), core::InteractiveResponseKind::Single);
    let phase = outgoing::deliver_with(core.clone(), d1, |_, _, _, _| async {
        Err("connection reset".to_owned())
    })
    .await;
    assert_eq!(phase, outgoing::DeliveryPhase::QueuedOffline);
    assert_eq!(
        core.claim_interactive_response(&key1, core::InteractiveResponseKind::Single),
        Err("Please wait for the reply to finish sending")
    );

    actions::flush_offline_queue_with(core.clone(), || true, |_, _, _, _| async {
        actions::OfflineExecResult::Failed("timed out".to_owned())
    })
    .await;
    assert_eq!(
        core.claim_interactive_response(&key1, core::InteractiveResponseKind::Single),
        Err("Please wait for the reply to finish sending")
    );

    actions::flush_offline_queue_with(core.clone(), || true, |_, _, _, _| async {
        actions::OfflineExecResult::Failed("forbidden 403".to_owned())
    })
    .await;
    assert_eq!(
        core.claim_interactive_response(&key1, core::InteractiveResponseKind::Single),
        Ok(())
    );
    let d2 = outgoing::text(&core, &chat, "reply-2".into(), None, Vec::new()).unwrap();
    core.register_interactive_response(d2.id.clone(), key1.clone(), core::InteractiveResponseKind::Single);
    outgoing::deliver_with(core.clone(), d2, |_, _, _, _| async {
        Err("not connected".to_owned())
    })
    .await;
    assert_eq!(
        core.claim_interactive_response(&key1, core::InteractiveResponseKind::Single),
        Err("Please wait for the reply to finish sending")
    );
    actions::flush_offline_queue_with(core.clone(), || true, |_, _, _, _| async {
        actions::OfflineExecResult::Succeeded
    })
    .await;
    assert_eq!(
        core.claim_interactive_response(&key1, core::InteractiveResponseKind::Single),
        Err("This option was already answered")
    );

    let key2 = core::InteractiveKey {
        chat: chat.clone(),
        message_id: MessageId::new("CARD-2"),
        card_index: 0,
    };
    core.claim_interactive_response(&key2, core::InteractiveResponseKind::Single)
        .unwrap();
    let d3 = outgoing::text(&core, &chat, "reply-3".into(), None, Vec::new()).unwrap();
    core.register_interactive_response(d3.id.clone(), key2.clone(), core::InteractiveResponseKind::Single);
    outgoing::deliver_with(core.clone(), d3, |_, _, _, _| async {
        Err("forbidden 403".to_owned())
    })
    .await;
    assert_eq!(
        core.claim_interactive_response(&key2, core::InteractiveResponseKind::Single),
        Ok(())
    );
    let _ = std::fs::remove_dir_all(&dir);
}
