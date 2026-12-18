use crate::whatsapp::test_support::*;
use crate::whatsapp::{ingest, jid};

fn stub_entry(
    id: &str,
    ts: u64,
    stub: wa::web_message_info::StubType,
) -> wa::HistorySyncMsg {
    let mut key = wa::MessageKey::default();
    key.id = Some(id.into());
    key.from_me = Some(false);
    let mut info = wa::WebMessageInfo::default();
    info.key = MessageField::some(key);
    info.message_timestamp = Some(ts);
    info.message_stub_type = Some(stub);
    let mut entry = wa::HistorySyncMsg::default();
    entry.message = MessageField::some(info);
    entry
}

#[test]
fn history_conversation_parses_call_stubs_into_call_messages() {
    let rig = Rig::new();
    let mut direct = wa::Conversation::default();
    direct.id = ANA.into();
    direct.messages = vec![
        stub_entry("S1", 1_700_000_100, wa::web_message_info::StubType::CALL_MISSED_VOICE),
        stub_entry("S2", 1_700_000_200, wa::web_message_info::StubType::CALL_MISSED_VIDEO),
    ];
    let mut group = wa::Conversation::default();
    group.id = GROUP.into();
    group.messages = vec![stub_entry(
        "S3",
        1_700_000_300,
        wa::web_message_info::StubType::CALL_MISSED_GROUP_VOICE,
    )];
    let mut sync = wa::HistorySync::default();
    sync.conversations = vec![direct, group];
    ingest::history(&rig.core, &sync);
    assert_eq!(
        rig.stored(ANA, "S1").unwrap().kind,
        MessageKind::Call {
            call_id: None,
            is_video: false,
            is_group: false,
            outcome: CallOutcome::Missed,
            duration_secs: None,
        }
    );
    assert_eq!(
        rig.stored(ANA, "S2").unwrap().kind,
        MessageKind::Call {
            call_id: None,
            is_video: true,
            is_group: false,
            outcome: CallOutcome::Missed,
            duration_secs: None,
        }
    );
    assert_eq!(
        rig.stored(GROUP, "S3").unwrap().kind,
        MessageKind::Call {
            call_id: None,
            is_video: false,
            is_group: true,
            outcome: CallOutcome::Missed,
            duration_secs: None,
        }
    );
}

#[test]
fn call_ended_elsewhere_then_call_log_sync_updates_same_message_in_place() {
    let rig = Rig::new();
    rig.core.update_contact(ANA, Some("Ana Lovelace"), None);
    rig.events();
    let ts = 1_700_002_000;
    ingest::handle(
        &rig.core,
        &incoming_call_event("elsewhere-1", ANA, Some("Ana"), false, None, ts),
    );
    let ended = whatsapp_rust::types::call::CallEndedElsewhere::new(
        jid::parse(ANA).unwrap(),
        "elsewhere-1".into(),
        whatsapp_rust::Timestamp::from_secs(ts + 12).unwrap(),
        whatsapp_rust::types::call::ElsewhereOutcome::Accepted,
    );
    ingest::handle(&rig.core, &Event::CallEndedElsewhere(ended));
    let chat = ChatId::new(ANA);
    let message_id = MessageId::new("call:elsewhere-1");
    let message = rig.store.get_message(&chat, &message_id).unwrap().unwrap();
    assert_eq!(
        message.kind,
        MessageKind::Call {
            call_id: Some("elsewhere-1".into()),
            is_video: false,
            is_group: false,
            outcome: CallOutcome::AcceptedElsewhere,
            duration_secs: None,
        }
    );
    assert_eq!(message.sender_id, UserId::new(ANA));
    assert_eq!(message.sender_name, "Ana Lovelace");
    assert!(!message.outgoing);
    assert_eq!(message.receipt, ReceiptState::Read);
    let summary = rig.chat(ANA);
    assert_eq!(summary.unread_count, 0);
    assert_eq!(summary.last_message_preview, "Voice call · Answered on another device");
    assert_eq!(summary.last_media, Some(MediaPreview::VoiceCall));
    rig.events();
    let mut record = call_proto_record(
        "elsewhere-1",
        ANA,
        wa::call_log_record::CallResult::CONNECTED,
        ts,
        Some(160),
        false,
        None,
        &[ANA],
    );
    record.is_incoming = Some(false);
    ingest::handle(
        &rig.core,
        &call_sync_event("elsewhere-1", ANA, false, record),
    );
    let updated = rig.store.get_message(&chat, &message_id).unwrap().unwrap();
    assert_eq!(
        updated.kind,
        MessageKind::Call {
            call_id: Some("elsewhere-1".into()),
            is_video: false,
            is_group: false,
            outcome: CallOutcome::AcceptedElsewhere,
            duration_secs: Some(160),
        }
    );
    let calls = rig
        .store
        .list_messages(&chat, None, 50)
        .unwrap()
        .into_iter()
        .filter(|item| matches!(item.kind, MessageKind::Call { .. }))
        .count();
    assert_eq!(calls, 1);
    assert_eq!(rig.chat(ANA).unread_count, 0);
    assert_eq!(rig.chat(ANA).last_message_preview, "Voice call · 2m 40s");
}

#[test]
fn missed_call_event_adds_chat_card_without_unread_bump() {
    let rig = Rig::new();
    rig.core.update_contact(ANA, Some("Ana Lovelace"), None);
    rig.receive_at(dm("M1"), 1_700_003_000, wa::Message::text("hi"));
    assert_eq!(rig.chat(ANA).unread_count, 1);
    rig.events();
    let ts = 1_700_003_100;
    ingest::handle(
        &rig.core,
        &incoming_call_event("miss-1", ANA, Some("Ana"), false, None, ts),
    );
    let events = rig.events();
    assert!(
        !events
            .iter()
            .any(|event| matches!(event, BackendEvent::MessageUpserted(_)))
    );
    let missed = whatsapp_rust::types::call::MissedCall::new(
        jid::parse(ANA).unwrap(),
        "miss-1".into(),
        whatsapp_rust::Timestamp::from_secs(ts + 10).unwrap(),
        whatsapp_rust::types::call::MissedReason::Remote,
    );
    ingest::handle(&rig.core, &Event::MissedCall(missed));
    let message = rig.stored(ANA, "call:miss-1").unwrap();
    assert_eq!(
        message.kind,
        MessageKind::Call {
            call_id: Some("miss-1".into()),
            is_video: false,
            is_group: false,
            outcome: CallOutcome::Missed,
            duration_secs: None,
        }
    );
    assert_eq!(message.receipt, ReceiptState::Read);
    let summary = rig.chat(ANA);
    assert_eq!(summary.unread_count, 1);
    assert_eq!(summary.last_message_preview, "Missed voice call");
    assert_eq!(summary.last_media, Some(MediaPreview::VoiceCall));
}

#[test]
fn sync_call_skips_nearby_whatsapp_call_and_ongoing_and_missing_chats() {
    let rig = Rig::new();
    rig.core.update_contact(ANA, Some("Ana Lovelace"), None);
    let ts = 1_700_004_000;
    rig.receive_at(
        dm("WA-CALL"),
        ts,
        call_log_message(
            wa::message::call_log_message::CallOutcome::MISSED,
            false,
            None,
            &[ANA],
        ),
    );
    assert!(rig.stored(ANA, "WA-CALL").is_some());
    rig.events();
    let record = call_proto_record(
        "dup-call",
        ANA,
        wa::call_log_record::CallResult::MISSED,
        ts + 5,
        None,
        false,
        None,
        &[ANA],
    );
    ingest::handle(&rig.core, &call_sync_event("dup-call", ANA, false, record));
    assert!(rig.store.get_call_log("dup-call").unwrap().is_some());
    assert!(
        rig.store
            .get_message(&ChatId::new(ANA), &MessageId::new("call:dup-call"))
            .unwrap()
            .is_none()
    );
    let video = call_proto_record(
        "video-call",
        ANA,
        wa::call_log_record::CallResult::CONNECTED,
        ts + 5,
        Some(80),
        true,
        None,
        &[ANA],
    );
    ingest::handle(&rig.core, &call_sync_event("video-call", ANA, false, video));
    assert!(rig.stored(ANA, "call:video-call").is_some());
    let ongoing = call_proto_record(
        "ongoing-call",
        BOB,
        wa::call_log_record::CallResult::ONGOING,
        ts + 20,
        None,
        false,
        None,
        &[BOB],
    );
    ingest::handle(&rig.core, &call_sync_event("ongoing-call", BOB, false, ongoing));
    assert!(
        rig.store
            .get_message(&ChatId::new(BOB), &MessageId::new("call:ongoing-call"))
            .unwrap()
            .is_none()
    );
    let ghost = call_history_event(
        Some(BOB),
        Some(false),
        call_proto_record(
            "ghost-call",
            BOB,
            wa::call_log_record::CallResult::MISSED,
            ts + 30,
            None,
            false,
            None,
            &[BOB],
        ),
    );
    ingest::handle(&rig.core, &ghost);
    assert!(
        rig.store
            .get_message(&ChatId::new(BOB), &MessageId::new("call:ghost-call"))
            .unwrap()
            .is_none()
    );
    assert!(rig.store.get_chat(&ChatId::new(BOB)).unwrap().is_none());
}

#[test]
fn sync_call_inserts_outgoing_video_call_card_without_unread() {
    let rig = Rig::new();
    rig.core.update_contact(ANA, Some("Ana Lovelace"), None);
    let record = CallRecord {
        call_id: "local-call".into(),
        peer_id: UserId::new(ANA),
        peer_name: "Ana Lovelace".into(),
        chat_id: Some(ChatId::new(ANA)),
        direction: CallDirection::Outgoing,
        is_video: true,
        is_group: false,
        outcome: CallOutcome::Connected,
        started_at: 1_700_005_000,
        duration_secs: Some(495),
        participants: vec![UserId::new(ANA)],
    };
    ingest::sync_call_to_chat_message(&rig.core, &record, true);
    let message = rig.stored(ANA, "call:local-call").unwrap();
    assert!(message.outgoing);
    assert_eq!(message.sender_id, UserId::new("15559999999@s.whatsapp.net"));
    assert_eq!(message.sender_name, "You");
    assert_eq!(message.receipt, ReceiptState::Sent);
    assert_eq!(
        message.kind,
        MessageKind::Call {
            call_id: Some("local-call".into()),
            is_video: true,
            is_group: false,
            outcome: CallOutcome::Connected,
            duration_secs: Some(495),
        }
    );
    let summary = rig.chat(ANA);
    assert_eq!(summary.unread_count, 0);
    assert_eq!(summary.last_message_preview, "Video call · 8m 15s");
    assert_eq!(summary.last_media, Some(MediaPreview::VideoCall));
}
