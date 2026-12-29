use super::*;
use crate::bridge;
use crate::storage::{ChatStore, SqliteChatStore};
use crate::whatsapp::test_support::*;
use crate::whatsapp::jid;

fn sqlite_core() -> (Arc<Core>, Arc<SqliteChatStore>, bridge::AppBridge) {
    let store = Arc::new(SqliteChatStore::open_in_memory().unwrap());
    let (app, worker) = bridge::channel(None);
    let core = Arc::new(Core::new(
        store.clone(),
        worker.sink(),
        std::env::temp_dir().join("whatsapp-rune-message-ops-tests"),
    ));
    core.set_own(jid::parse("15559999999@s.whatsapp.net").as_ref(), None);
    (core, store, app)
}

fn outgoing_text(chat: &ChatId, id: &str, body: &str, receipt: ReceiptState) -> MessageItem {
    MessageItem {
        id: MessageId::new(id),
        chat_id: chat.clone(),
        sender_id: UserId::new("15559999999@s.whatsapp.net"),
        sender_name: "You".into(),
        outgoing: true,
        timestamp: now(),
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

#[test]
fn document_caption_edit_builds_document_proto_and_updates_sqlite() {
    let (core, store, app) = sqlite_core();
    let chat = ChatId::new(ANA);
    let id = MessageId::new("DOC1");
    store.upsert_chat(&core.blank_chat(&chat)).unwrap();
    let mut doc = wa::message::DocumentMessage::default();
    doc.title = Some("report.pdf".into());
    doc.caption = Some("old caption".into());
    let mut original_raw = wa::Message::default();
    original_raw.document_message = MessageField::some(doc);
    let original_bytes = whatsapp_rust::waproto::protobuf::Message::encode_to_vec(&original_raw);
    let item = MessageItem {
        kind: MessageKind::Document {
            media: MediaMeta {
                mime_type: "application/pdf".into(),
                ..MediaMeta::default()
            },
            file_name: "report.pdf".into(),
            caption: Some("old caption".into()),
        },
        ..outgoing_text(&chat, "DOC1", "", ReceiptState::Sent)
    };
    store.upsert_message(&item).unwrap();
    store.set_raw_message(&chat, &id, &original_bytes).unwrap();

    let edited = edited_message_content(&item.kind, Some(original_raw), "new caption")
        .expect("document edit proto");
    assert_eq!(
        edited
            .document_message
            .as_option()
            .and_then(|d| d.caption.as_deref()),
        Some("new caption")
    );
    let encoded = whatsapp_rust::waproto::protobuf::Message::encode_to_vec(&edited);
    apply_edit_result(
        &core,
        &chat,
        &id,
        "EDIT-STANZA-1".into(),
        "new caption",
        &encoded,
    );
    let unacked = store.get_message(&chat, &id).unwrap().unwrap();
    match unacked.kind {
        MessageKind::Document { caption, .. } => {
            assert_eq!(caption.as_deref(), Some("old caption"));
        }
        other => panic!("expected document, got {other:?}"),
    }
    assert!(!unacked.edited);
    assert_eq!(store.get_raw_message(&chat, &id).unwrap().unwrap(), original_bytes);
    crate::whatsapp::ingest::server_ack(
        &core,
        &whatsapp_rust::types::events::ServerAck::builder()
            .id("EDIT-STANZA-1".into())
            .class("message".into())
            .build(),
    );
    let updated = store.get_message(&chat, &id).unwrap().unwrap();
    match updated.kind {
        MessageKind::Document { caption, .. } => {
            assert_eq!(caption.as_deref(), Some("new caption"));
        }
        other => panic!("expected document, got {other:?}"),
    }
    assert!(updated.edited);
    let stored_raw = store.get_raw_message(&chat, &id).unwrap().unwrap();
    let decoded = whatsapp_rust::waproto::codec::message_decode(&stored_raw).unwrap();
    assert_eq!(
        decoded
            .document_message
            .as_option()
            .and_then(|d| d.caption.as_deref()),
        Some("new caption")
    );
    let mut events = Vec::new();
    app.drain_events(&mut events);
    assert!(events.iter().any(|event| matches!(
        event,
        BackendEvent::MessageUpserted(msg) if msg.id == id && msg.edited
    )));
}

#[test]
fn pre_nack_and_write_lock_ordering_prevent_toctou_for_react_edit_and_revoke() {
    let (core, store, app) = sqlite_core();
    let chat = ChatId::new(ANA);
    store.upsert_chat(&core.blank_chat(&chat)).unwrap();
    let id = MessageId::new("MSG1");
    let item = outgoing_text(&chat, "MSG1", "original", ReceiptState::Sent);
    let raw = whatsapp_rust::waproto::protobuf::Message::encode_to_vec(&wa::Message::text("original"));
    store.upsert_message(&item).unwrap();
    store.set_raw_message(&chat, &id, &raw).unwrap();

    assert!(core.record_nack("R-PRE", "403").is_none());
    apply_react_result(
        &core,
        &chat,
        &id,
        "R-PRE".into(),
        "👍".into(),
        UserId::new("15559999999@s.whatsapp.net"),
    );
    assert!(store.get_message(&chat, &id).unwrap().unwrap().reactions.is_empty());

    assert!(core.record_nack("E-PRE", "403").is_none());
    let edited_raw =
        whatsapp_rust::waproto::protobuf::Message::encode_to_vec(&wa::Message::text("changed"));
    apply_edit_result(
        &core,
        &chat,
        &id,
        "E-PRE".into(),
        "changed",
        &edited_raw,
    );
    assert_eq!(
        store.get_message(&chat, &id).unwrap().unwrap().kind,
        MessageKind::Text("original".into())
    );

    assert!(core.record_nack("D-PRE", "403").is_none());
    apply_revoke_result(&core, &chat, &id, "D-PRE".into());
    assert!(!store.get_message(&chat, &id).unwrap().unwrap().deleted);

    let guard = lock(&core.writes);
    let worker_core = core.clone();
    let worker_chat = chat.clone();
    let worker_id = id.clone();
    let handle = std::thread::spawn(move || {
        apply_edit_result(
            &worker_core,
            &worker_chat,
            &worker_id,
            "E-RACE".into(),
            "changed",
            &edited_raw,
        );
    });
    std::thread::sleep(std::time::Duration::from_millis(25));
    assert_eq!(
        store.get_message(&chat, &id).unwrap().unwrap().kind,
        MessageKind::Text("original".into())
    );
    drop(guard);
    handle.join().unwrap();

    let action = core.record_nack("E-RACE", "403").expect("pending edit action");
    crate::whatsapp::ingest::rollback_action(&core, action, "403");
    assert_eq!(
        store.get_message(&chat, &id).unwrap().unwrap().kind,
        MessageKind::Text("original".into())
    );

    let mut events = Vec::new();
    app.drain_events(&mut events);
    assert!(events.iter().any(|event| matches!(
        event,
        BackendEvent::Error { chat: Some(c), .. } if c == &chat
    )));
}

#[tokio::test]
async fn unpin_message_keeps_pin_when_group_message_is_missing() {
    let rig = Rig::new();
    let chat = ChatId::new(GROUP);
    let id = MessageId::new("MISSING");
    let mut summary = rig.core.blank_chat(&chat);
    summary.kind = ChatKind::Group;
    rig.store.upsert_chat(&summary).unwrap();
    rig.core.pin_chat_message(&chat, &id, 86_400, now());
    let _ = rig.events();

    unpin_message(rig.core.clone(), None, chat.clone(), id.clone()).await;
    assert_eq!(rig.chat(GROUP).pinned_message_id.as_ref(), Some(&id));
    assert!(rig.events().iter().any(|event| matches!(
        event,
        BackendEvent::Error { chat: Some(c), message }
            if c == &chat && message.contains("no longer available")
    )));
}

#[tokio::test]
async fn set_starred_keeps_local_state_and_queues_when_offline() {
    let (core, store, app) = sqlite_core();
    let chat = ChatId::new(ANA);
    let id = MessageId::new("ST1");
    store.upsert_chat(&core.blank_chat(&chat)).unwrap();
    store
        .upsert_message(&outgoing_text(&chat, "ST1", "star me", ReceiptState::Sent))
        .unwrap();

    set_starred(core.clone(), None, chat.clone(), id.clone(), true).await;
    assert!(store.get_message(&chat, &id).unwrap().unwrap().starred);
    let mut events = Vec::new();
    app.drain_events(&mut events);
    assert!(events.iter().any(|event| matches!(
        event,
        BackendEvent::Toast { message, is_error: false }
            if message == "Saved locally — will sync when connected"
    )));
    assert_eq!(
        store
            .list_offline_actions()
            .unwrap()
            .into_iter()
            .map(|item| item.kind)
            .collect::<Vec<_>>(),
        vec![crate::storage::OfflineActionKind::SetStarred {
            message_id: id.clone(),
            starred: true,
            from_me: true,
            wire_sender: None,
        }]
    );

    set_starred(core, None, chat.clone(), id.clone(), false).await;
    assert!(!store.get_message(&chat, &id).unwrap().unwrap().starred);
    assert_eq!(
        store
            .list_offline_actions()
            .unwrap()
            .into_iter()
            .map(|item| item.kind)
            .collect::<Vec<_>>(),
        vec![crate::storage::OfflineActionKind::SetStarred {
            message_id: id,
            starred: false,
            from_me: true,
            wire_sender: None,
        }]
    );
}

#[tokio::test]
async fn delete_for_everyone_on_failed_outgoing_message_does_not_skip_remote() {
    let (core, store, app) = sqlite_core();
    let chat = ChatId::new(ANA);
    let id = MessageId::new("FAIL1");
    store.upsert_chat(&core.blank_chat(&chat)).unwrap();
    store
        .upsert_message(&outgoing_text(&chat, "FAIL1", "maybe sent", ReceiptState::Failed))
        .unwrap();

    delete_message(core.clone(), None, chat.clone(), id.clone(), true).await;
    assert!(store.get_message(&chat, &id).unwrap().is_some());
    let mut events = Vec::new();
    app.drain_events(&mut events);
    assert!(events.iter().any(|event| matches!(
        event,
        BackendEvent::Error { message, .. } if message.contains("offline")
    )));

    delete_message(core.clone(), None, chat.clone(), id.clone(), false).await;
    assert!(store.get_message(&chat, &id).unwrap().is_none());

    let sent_id = MessageId::new("SENT1");
    store
        .upsert_message(&outgoing_text(&chat, "SENT1", "sent", ReceiptState::Sent))
        .unwrap();
    delete_message(core, None, chat, sent_id.clone(), false).await;
    assert!(store.get_message(&ChatId::new(ANA), &sent_id).unwrap().is_none());
    let queued = store.list_offline_actions().unwrap();
    assert_eq!(queued.len(), 1);
    assert!(matches!(
        &queued[0].kind,
        crate::storage::OfflineActionKind::DeleteMessageForMe { message_id, from_me: true, .. }
            if message_id == &sent_id
    ));
    events.clear();
    app.drain_events(&mut events);
    assert!(events.iter().any(|event| matches!(
        event,
        BackendEvent::Toast { message, is_error: false }
            if message == "Deleted locally — will sync when connected"
    )));
}

#[test]
fn apply_edit_and_react_persist_monotonic_timestamps() {
    let (core, store, _) = sqlite_core();
    let chat = ChatId::new(ANA);
    let id = MessageId::new("MONO-1");
    store.upsert_chat(&core.blank_chat(&chat)).unwrap();
    store
        .upsert_message(&outgoing_text(&chat, "MONO-1", "v1", ReceiptState::Sent))
        .unwrap();
    let server_now = 1_800_000_000;
    core.observe_authoritative_server_timestamp(server_now);
    let raw = whatsapp_rust::waproto::protobuf::Message::encode_to_vec(&wa::Message::text("v2"));
    apply_edit_result(
        &core,
        &chat,
        &id,
        "EDIT-MONO".into(),
        "v2",
        &raw,
    );
    assert_eq!(
        store.get_message(&chat, &id).unwrap().unwrap().kind,
        MessageKind::Text("v1".into())
    );
    crate::whatsapp::ingest::server_ack(
        &core,
        &whatsapp_rust::types::events::ServerAck::builder()
            .id("EDIT-MONO".into())
            .class("message".into())
            .build(),
    );
    let edited_at = store.get_message_edited_at(&chat, &id).unwrap().unwrap();
    assert!(edited_at >= server_now - 5);
    assert!(!store.update_body_at(&chat, &id, "stale", edited_at - 10).unwrap());
    assert_eq!(
        store.get_message(&chat, &id).unwrap().unwrap().kind,
        MessageKind::Text("v2".into())
    );

    let own = UserId::new("15559999999@s.whatsapp.net");
    apply_react_result(&core, &chat, &id, "REACT-MONO".into(), "🔥".into(), own.clone());
    assert!(store.get_message(&chat, &id).unwrap().unwrap().reactions.is_empty());
    crate::whatsapp::ingest::server_ack(
        &core,
        &whatsapp_rust::types::events::ServerAck::builder()
            .id("REACT-MONO".into())
            .class("message".into())
            .build(),
    );
    assert!(
        !store
            .set_reaction_at(
                &chat,
                &id,
                &Reaction {
                    emoji: "👎".into(),
                    sender_id: own,
                    sender_name: Some("You".into()),
                },
                edited_at - 10,
            )
            .unwrap()
    );
    let saved = store.get_message(&chat, &id).unwrap().unwrap();
    assert_eq!(saved.reactions.len(), 1);
    assert_eq!(saved.reactions[0].emoji, "🔥");
}

#[test]
fn poll_vote_and_event_rsvp_preserve_concurrent_peer_updates() {
    let (core, store, app) = sqlite_core();
    let chat = ChatId::new(GROUP);
    store.upsert_chat(&core.blank_chat(&chat)).unwrap();
    let poll_id = MessageId::new("POLL-1");
    let mut poll = outgoing_text(&chat, "POLL-1", "", ReceiptState::Sent);
    poll.kind = MessageKind::Poll {
        question: "Lunch?".into(),
        options: vec![
            PollOption {
                name: "Tacos".into(),
            },
            PollOption {
                name: "Ramen".into(),
            },
        ],
        selectable_count: 1,
        is_quiz: false,
        correct_option: None,
        votes: Vec::new(),
    };
    store.upsert_message(&poll).unwrap();
    let mut peer_poll_kind = poll.kind.clone();
    assert!(peer_poll_kind.apply_poll_vote(PollVote {
        voter_id: UserId::new(ANA),
        voter_name: Some("Ana".into()),
        selected: vec!["Ramen".into()],
        timestamp: 100,
    }));
    store
        .update_message_kind(&chat, &poll_id, &peer_poll_kind)
        .unwrap();
    apply_local_poll_vote(&core, &chat, &poll_id, vec!["Tacos".into()]);
    let saved_poll = store.get_message(&chat, &poll_id).unwrap().unwrap();
    match saved_poll.kind {
        MessageKind::Poll { votes, .. } => {
            assert_eq!(votes.len(), 2);
            assert!(votes.iter().any(|v| v.voter_id == UserId::new(ANA) && v.selected == ["Ramen"]));
            assert!(
                votes
                    .iter()
                    .any(|v| v.voter_id == UserId::new("15559999999@s.whatsapp.net")
                        && v.selected == ["Tacos"])
            );
        }
        other => panic!("expected poll, got {other:?}"),
    }

    let event_id = MessageId::new("EVT-1");
    let mut event_msg = outgoing_text(&chat, "EVT-1", "", ReceiptState::Sent);
    event_msg.kind = event_kind("Demo".into(), None, 1_800_000_000, None, None, None, true);
    store.upsert_message(&event_msg).unwrap();
    let mut peer_event_kind = event_msg.kind.clone();
    assert!(peer_event_kind.apply_event_rsvp(EventRsvp {
        user_id: UserId::new(BOB),
        user_name: Some("Bob".into()),
        status: EventRsvpStatus::Maybe,
        extra_guests: 0,
        timestamp: 100,
    }));
    store
        .update_message_kind(&chat, &event_id, &peer_event_kind)
        .unwrap();
    apply_local_event_rsvp(&core, &chat, &event_id, EventRsvpStatus::Going, 3);
    let saved_event = store.get_message(&chat, &event_id).unwrap().unwrap();
    match saved_event.kind {
        MessageKind::Event { responses, .. } => {
            assert_eq!(responses.len(), 2);
            assert!(
                responses
                    .iter()
                    .any(|r| r.user_id == UserId::new(BOB) && r.status == EventRsvpStatus::Maybe)
            );
            assert!(responses.iter().any(|r| {
                r.user_id == UserId::new("15559999999@s.whatsapp.net")
                    && r.status == EventRsvpStatus::Going
                    && r.extra_guests == 1
            }));
        }
        other => panic!("expected event, got {other:?}"),
    }
    let mut events = Vec::new();
    app.drain_events(&mut events);
    assert!(events.iter().any(|e| matches!(e, BackendEvent::MessageUpserted(m) if m.id == poll_id)));
    assert!(events.iter().any(|e| matches!(e, BackendEvent::MessageUpserted(m) if m.id == event_id)));
}

#[test]
fn h6_early_ack_scrubs_revoke_and_avoids_stale_pending_actions() {
    let (core, store, _app) = sqlite_core();
    let chat = ChatId::new(ANA);
    store.upsert_chat(&core.blank_chat(&chat)).unwrap();
    std::fs::create_dir_all(&core.media_dir).unwrap();
    let media_path = core.media_dir.join("early-ack-revoke.jpg");
    std::fs::write(&media_path, b"secret-bytes").unwrap();

    let id = MessageId::new("REV-EARLY");
    let mut item = outgoing_text(&chat, "REV-EARLY", "", ReceiptState::Sent);
    item.kind = MessageKind::Image {
        media: MediaMeta {
            mime_type: "image/jpeg".into(),
            local_path: Some(media_path.clone()),
            status: MediaStatus::Ready,
            ..MediaMeta::default()
        },
        caption: Some("sensitive".into()),
    };
    let raw =
        whatsapp_rust::waproto::protobuf::Message::encode_to_vec(&wa::Message::text("sensitive"));
    store.upsert_message(&item).unwrap();
    store.set_raw_message(&chat, &id, &raw).unwrap();

    assert!(core.record_ack("REV-STANZA-EARLY").is_none());
    apply_revoke_result(&core, &chat, &id, "REV-STANZA-EARLY".into());
    let saved = store.get_message(&chat, &id).unwrap().unwrap();
    assert!(saved.deleted);
    assert_eq!(saved.kind, MessageKind::Text(String::new()));
    assert!(store.get_raw_message(&chat, &id).unwrap().is_none());
    assert!(!media_path.exists());
    assert!(core.take_pending_action("REV-STANZA-EARLY").is_none());

    let edit_id = MessageId::new("EDIT-EARLY");
    store
        .upsert_message(&outgoing_text(&chat, "EDIT-EARLY", "v1", ReceiptState::Sent))
        .unwrap();
    let edited_raw =
        whatsapp_rust::waproto::protobuf::Message::encode_to_vec(&wa::Message::text("v2"));
    assert!(core.record_ack("EDIT-STANZA-EARLY").is_none());
    apply_edit_result(
        &core,
        &chat,
        &edit_id,
        "EDIT-STANZA-EARLY".into(),
        "v2",
        &edited_raw,
    );
    assert_eq!(
        store.get_message(&chat, &edit_id).unwrap().unwrap().kind,
        MessageKind::Text("v2".into())
    );
    assert!(core.take_pending_action("EDIT-STANZA-EARLY").is_none());

    assert!(core.record_ack("REACT-STANZA-EARLY").is_none());
    apply_react_result(
        &core,
        &chat,
        &edit_id,
        "REACT-STANZA-EARLY".into(),
        "👍".into(),
        UserId::new("15559999999@s.whatsapp.net"),
    );
    assert_eq!(
        store.get_message(&chat, &edit_id).unwrap().unwrap().reactions[0].emoji,
        "👍"
    );
    assert!(core.take_pending_action("REACT-STANZA-EARLY").is_none());
}
