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
