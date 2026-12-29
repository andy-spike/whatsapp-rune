use crate::whatsapp::test_support::*;
use crate::whatsapp::{ingest, jid};

#[test]
fn out_of_order_peer_receipts_replay_after_outgoing_message_arrives() {
    use whatsapp_rust::types::presence::ReceiptType;
    let rig = Rig::new();
    let chat = ChatId::new(ANA);
    for (kind, ts) in [
        (ReceiptType::Delivered, 1_000),
        (ReceiptType::Read, 1_100),
        (ReceiptType::Played, 1_200),
    ] {
        ingest::handle(
            &rig.core,
            &receipt_event(ANA, ANA, None, false, kind, &["OUT1"], ts),
        );
    }
    assert_eq!(rig.store.data().pending_mutations.len(), 3);
    rig.receive_at(
        Incoming {
            id: "OUT1",
            chat: ANA,
            sender: ANA,
            sender_alt: None,
            from_me: true,
        },
        500,
        wa::Message::text("reply"),
    );
    let stored = rig.stored(ANA, "OUT1").unwrap();
    assert!(stored.outgoing);
    assert_eq!(stored.receipt, ReceiptState::Read);
    let summary = rig.chat(ANA);
    assert_eq!(summary.last_receipt, Some(ReceiptState::Read));
    assert!(summary.last_message_outgoing);
    let entries = rig
        .store
        .list_message_receipts(&chat, &MessageId::new("OUT1"))
        .unwrap();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].user_id, UserId::new(ANA));
    assert_eq!(entries[0].delivered_at, Some(1_000));
    assert_eq!(entries[0].read_at, Some(1_100));
    assert_eq!(entries[0].played_at, Some(1_200));
    assert!(rig.store.data().pending_mutations.is_empty());
    assert!(
        rig.store
            .take_pending_mutations(&chat, &MessageId::new("OUT1"))
            .unwrap()
            .is_empty()
    );
}

#[test]
fn receipt_under_merged_lid_chat_resolves_to_canonical_phone_chat() {
    use whatsapp_rust::types::presence::ReceiptType;
    let rig = Rig::new();
    rig.receive_at(
        Incoming {
            id: "M1",
            chat: ANA,
            sender: ANA,
            sender_alt: None,
            from_me: true,
        },
        100,
        wa::Message::text("hello"),
    );
    let lid = "777000@lid";
    rig.core.merge_chats(&ChatId::new(lid), &ChatId::new(ANA));
    ingest::handle(
        &rig.core,
        &receipt_event(
            lid,
            lid,
            None,
            false,
            ReceiptType::Delivered,
            &["M1"],
            1_000,
        ),
    );
    assert_eq!(
        rig.stored(ANA, "M1").unwrap().receipt,
        ReceiptState::Delivered
    );
    assert_eq!(rig.chat(ANA).last_receipt, Some(ReceiptState::Delivered));
    let entries = rig
        .store
        .list_message_receipts(&ChatId::new(ANA), &MessageId::new("M1"))
        .unwrap();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].delivered_at, Some(1_000));
    assert!(rig.store.data().pending_mutations.is_empty());
}

#[test]
fn incoming_messages_older_than_outgoing_reply_stay_read() {
    let rig = Rig::new();
    rig.receive_at(
        Incoming {
            id: "OUT",
            chat: ANA,
            sender: ANA,
            sender_alt: None,
            from_me: true,
        },
        200,
        wa::Message::text("reply"),
    );
    for (id, ts) in [("IN1", 100), ("IN2", 105), ("IN3", 110)] {
        rig.receive_at(dm(id), ts, wa::Message::text(id));
    }
    for id in ["IN1", "IN2", "IN3"] {
        assert_eq!(rig.stored(ANA, id).unwrap().receipt, ReceiptState::Read);
    }
    let summary = rig.chat(ANA);
    assert_eq!(summary.unread_count, 0);
    assert!(summary.last_message_outgoing);
    assert_eq!(summary.last_message_ts, 200);
    assert_eq!(summary.last_message_preview, "reply");
}

#[test]
fn read_self_before_offline_message_marks_it_read_and_keeps_newer_unread() {
    use whatsapp_rust::types::presence::ReceiptType;
    let rig = Rig::new();
    ingest::handle(
        &rig.core,
        &receipt_event(ANA, ANA, None, true, ReceiptType::ReadSelf, &["OFF1"], 200),
    );
    assert_eq!(rig.store.data().pending_mutations.len(), 1);
    rig.receive_at(dm("OFF1"), 150, wa::Message::text("old offline"));
    assert_eq!(rig.stored(ANA, "OFF1").unwrap().receipt, ReceiptState::Read);
    assert_eq!(rig.chat(ANA).unread_count, 0);
    assert!(rig.store.data().pending_mutations.is_empty());

    rig.receive_at(dm("NEW1"), 250, wa::Message::text("genuinely new"));
    assert_ne!(rig.stored(ANA, "NEW1").unwrap().receipt, ReceiptState::Read);
    assert_eq!(rig.chat(ANA).unread_count, 1);
}

#[test]
fn read_self_with_older_message_keeps_newer_incoming_unread() {
    use whatsapp_rust::types::presence::ReceiptType;
    let rig = Rig::new();
    rig.receive_at(dm("M1"), 100, wa::Message::text("one"));
    rig.receive_at(dm("M2"), 250, wa::Message::text("two"));
    assert_eq!(rig.chat(ANA).unread_count, 2);
    ingest::handle(
        &rig.core,
        &receipt_event(ANA, ANA, None, true, ReceiptType::ReadSelf, &["M1"], 260),
    );
    assert_eq!(rig.stored(ANA, "M1").unwrap().receipt, ReceiptState::Read);
    assert_ne!(rig.stored(ANA, "M2").unwrap().receipt, ReceiptState::Read);
    assert_eq!(rig.chat(ANA).unread_count, 1);
}

fn mark_chat_as_read(chat: &str, read: bool, range_ts: Option<i64>, action_ts: i64) -> Event {
    let mut action = wa::sync_action_value::MarkChatAsReadAction::default();
    action.read = Some(read);
    if let Some(range_ts) = range_ts {
        let mut range = wa::sync_action_value::SyncActionMessageRange::default();
        range.last_message_timestamp = Some(range_ts);
        action.message_range = MessageField::some(range);
    }
    Event::MarkChatAsReadUpdate(
        whatsapp_rust::types::events::MarkChatAsReadUpdate::builder()
            .jid(jid::parse(chat).unwrap())
            .timestamp(whatsapp_rust::Timestamp::from_secs(action_ts).unwrap())
            .action(Box::new(action))
            .from_full_sync(false)
            .build(),
    )
}

#[test]
fn mark_chat_as_read_range_marks_existing_and_future_older_incoming_read() {
    let rig = Rig::new();
    rig.receive_at(dm("M1"), 100, wa::Message::text("one"));
    rig.receive_at(dm("M2"), 150, wa::Message::text("two"));
    assert_eq!(rig.chat(ANA).unread_count, 2);
    ingest::handle(&rig.core, &mark_chat_as_read(ANA, true, Some(150), 200));
    assert_eq!(rig.stored(ANA, "M1").unwrap().receipt, ReceiptState::Read);
    assert_eq!(rig.stored(ANA, "M2").unwrap().receipt, ReceiptState::Read);
    assert_eq!(rig.chat(ANA).unread_count, 0);

    rig.receive_at(dm("M3"), 140, wa::Message::text("late offline"));
    assert_eq!(rig.stored(ANA, "M3").unwrap().receipt, ReceiptState::Read);
    assert_eq!(rig.chat(ANA).unread_count, 0);
}

#[test]
fn mark_chat_as_read_range_does_not_wipe_newer_incoming() {
    let rig = Rig::new();
    rig.receive_at(dm("M1"), 100, wa::Message::text("old"));
    rig.receive_at(dm("M2"), 250, wa::Message::text("new"));
    ingest::handle(&rig.core, &mark_chat_as_read(ANA, true, Some(150), 300));
    assert_eq!(rig.stored(ANA, "M1").unwrap().receipt, ReceiptState::Read);
    assert_ne!(rig.stored(ANA, "M2").unwrap().receipt, ReceiptState::Read);
    assert_eq!(rig.chat(ANA).unread_count, 1);

    rig.receive_at(dm("M3"), 140, wa::Message::text("offline older than range"));
    assert_eq!(rig.stored(ANA, "M3").unwrap().receipt, ReceiptState::Read);
    assert_eq!(rig.chat(ANA).unread_count, 1);

    rig.receive_at(dm("M4"), 260, wa::Message::text("newer than range"));
    assert_ne!(rig.stored(ANA, "M4").unwrap().receipt, ReceiptState::Read);
    assert_eq!(rig.chat(ANA).unread_count, 2);
}

#[test]
fn old_mark_unread_update_does_not_clobber_newer_read_state() {
    let rig = Rig::new();
    rig.receive_at(dm("M1"), 250, wa::Message::text("hello"));
    ingest::handle(&rig.core, &mark_chat_as_read(ANA, true, Some(250), 300));
    assert_eq!(rig.chat(ANA).unread_count, 0);
    ingest::handle(&rig.core, &mark_chat_as_read(ANA, false, Some(100), 310));
    assert_eq!(rig.chat(ANA).unread_count, 0);
    ingest::handle(&rig.core, &mark_chat_as_read(ANA, false, Some(300), 320));
    assert_eq!(rig.chat(ANA).unread_count, 1);
}

#[test]
fn read_elsewhere_for_unknown_old_message_keeps_newer_unread() {
    use whatsapp_rust::types::presence::ReceiptType;
    let rig = Rig::new();
    rig.receive_at(dm("OLD"), 100, wa::Message::text("old"));
    rig.receive_at(dm("NEW"), 250, wa::Message::text("new"));
    assert_eq!(rig.chat(ANA).unread_count, 2);
    ingest::handle(
        &rig.core,
        &receipt_event(ANA, ANA, None, true, ReceiptType::ReadSelf, &["MISSING"], 150),
    );
    assert_eq!(rig.stored(ANA, "OLD").unwrap().receipt, ReceiptState::Read);
    assert_ne!(rig.stored(ANA, "NEW").unwrap().receipt, ReceiptState::Read);
    assert_eq!(rig.chat(ANA).unread_count, 1);

    ingest::handle(
        &rig.core,
        &receipt_event(ANA, ANA, None, true, ReceiptType::ReadSelf, &["MISSING2"], 0),
    );
    assert_ne!(rig.stored(ANA, "NEW").unwrap().receipt, ReceiptState::Read);
    assert_eq!(rig.chat(ANA).unread_count, 1);
}

#[test]
fn positive_server_ack_scrubs_outgoing_view_once_media_and_updates_preview() {
    use crate::bridge;
    use crate::storage::{OfflineActionKind, SqliteChatStore};
    use crate::whatsapp::core::{Core, lock};
    use std::sync::Arc;
    use whatsapp_rust::types::events::ServerAck;

    let store = Arc::new(SqliteChatStore::open_in_memory().unwrap());
    let (_app, worker) = bridge::channel(None);
    let root = std::env::temp_dir().join(format!(
        "wr-vo-ack-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let core = Core::new(store.clone(), worker.sink(), root.clone());
    std::fs::create_dir_all(&core.media_dir).unwrap();
    let local_path = core.media_dir.join("vo.jpg");
    let thumb_path = core.media_dir.join("vo.thumb.jpg");
    std::fs::write(&local_path, b"secret-image").unwrap();
    std::fs::write(&thumb_path, b"secret-thumb").unwrap();
    let chat = ChatId::new(ANA);
    let id = MessageId::new("VO-ACK-1");
    let mut summary = core.blank_chat(&chat);
    summary.last_message_ts = 100;
    summary.last_message_preview = "secret caption".into();
    summary.last_message_outgoing = true;
    summary.last_receipt = Some(ReceiptState::Pending);
    store.upsert_chat(&summary).unwrap();

    let item = MessageItem {
        id: id.clone(),
        chat_id: chat.clone(),
        sender_id: UserId::new("15559990000@s.whatsapp.net"),
        sender_name: "You".into(),
        outgoing: true,
        timestamp: 100,
        seq: 0,
        kind: MessageKind::Image {
            media: MediaMeta {
                mime_type: "image/jpeg".into(),
                size_bytes: Some(12),
                width: Some(10),
                height: Some(10),
                local_path: Some(local_path.clone()),
                thumbnail_path: Some(thumb_path.clone()),
                status: MediaStatus::Ready,
                remote_ref: None,
            },
            caption: Some("secret caption".into()),
        },
        reply_to: None,
        reactions: Vec::new(),
        receipt: ReceiptState::Pending,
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
    store.set_raw_message(&chat, &id, b"raw-vo-proto").unwrap();
    store
        .enqueue_offline_action(
            &chat,
            &OfflineActionKind::SendMessage {
                message_id: id.clone(),
                handed_to_socket: false,
            },
            100,
        )
        .unwrap();
    lock(&core.sending).insert(id.0.clone(), chat.clone());

    ingest::server_ack(
        &core,
        &ServerAck::builder()
            .id(id.0.clone())
            .class("message".into())
            .from(jid::parse(ANA).unwrap())
            .timestamp(whatsapp_rust::time::from_secs_or_now(200))
            .build(),
    );

    assert!(!lock(&core.sending).contains_key(id.as_str()));
    assert!(!store.has_queued_offline_send(&chat, &id).unwrap());
    let stored = store.get_message(&chat, &id).unwrap().unwrap();
    assert_eq!(stored.receipt, ReceiptState::Sent);
    assert!(stored.view_once_opened);
    assert!(store.get_raw_message(&chat, &id).unwrap().is_none());
    match &stored.kind {
        MessageKind::Image { media, caption } => {
            assert_eq!(*caption, None);
            assert_eq!(media.local_path, None);
            assert_eq!(media.thumbnail_path, None);
            assert_eq!(media.status, MediaStatus::DeletedPermanently);
        }
        other => panic!("expected image message, got {other:?}"),
    }
    assert!(!local_path.exists());
    assert!(!thumb_path.exists());
    let updated_chat = store.get_chat(&chat).unwrap().unwrap();
    assert!(!updated_chat.last_message_preview.contains("secret caption"));
    assert_eq!(updated_chat.last_receipt, Some(ReceiptState::Sent));

    let _ = std::fs::remove_dir_all(&root);
}
