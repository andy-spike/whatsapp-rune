use crate::bridge;
use crate::domain::*;
use crate::media::test_dir::TestDir;
use crate::storage::{ChatStore, SqliteChatStore};
use crate::whatsapp::core::Core;
use crate::whatsapp::test_support::*;
use crate::whatsapp::{ingest, jid};
use std::sync::Arc;
use whatsapp_rust::Timestamp;
use whatsapp_rust::types::events::{
    DecryptFailMode, InboundMessage, ScheduledMessageRevealed, UnavailableType,
    UndecryptableMessage,
};
use whatsapp_rust::types::message::{EditAttribute, MessageInfo, MessageSource};
use whatsapp_rust::waproto::protobuf::Message as _;

fn sqlite_core() -> (TestDir, Arc<SqliteChatStore>, Arc<Core>, bridge::AppBridge) {
    let dir = TestDir::new();
    let store = Arc::new(SqliteChatStore::open_in_memory().unwrap());
    let (app, worker) = bridge::channel(None);
    let core = Arc::new(Core::new(
        store.clone(),
        worker.sink(),
        dir.path().join("cache"),
    ));
    core.set_own(jid::parse("15559999999@s.whatsapp.net").as_ref(), None);
    (dir, store, core, app)
}

fn inbound_with_edit_attr(
    id: &str,
    chat: &str,
    sender: &str,
    from_me: bool,
    ts: i64,
    edit_attr: EditAttribute,
    message: wa::Message,
) -> InboundMessage {
    let source = MessageSource {
        chat: jid::parse(chat).unwrap(),
        sender: jid::parse(sender).unwrap(),
        is_from_me: from_me,
        is_group: chat.ends_with("@g.us"),
        ..Default::default()
    };
    let info = MessageInfo {
        id: id.into(),
        source,
        timestamp: Timestamp::from_secs(ts).unwrap(),
        edit: edit_attr,
        ..Default::default()
    };
    InboundMessage::builder()
        .info(Arc::new(info))
        .message(Arc::new(message))
        .build()
}

fn history_entry(id: &str, ts: u64, from_me: bool, message: wa::Message) -> wa::HistorySyncMsg {
    let mut key = wa::MessageKey::default();
    key.id = Some(id.into());
    key.from_me = Some(from_me);
    key.remote_jid = Some(ANA.into());
    let mut info = wa::WebMessageInfo::default();
    info.key = MessageField::some(key);
    info.message_timestamp = Some(ts);
    info.message = MessageField::some(message);
    let mut outer = wa::HistorySyncMsg::default();
    outer.message = MessageField::some(info);
    outer
}

fn wrapped_ephemeral_doc(expiration: u32, caption: &str) -> wa::Message {
    let mut ctx = wa::ContextInfo::default();
    ctx.expiration = Some(expiration);
    let mut doc = wa::message::DocumentMessage::default();
    doc.mimetype = Some("application/pdf".into());
    doc.file_name = Some("secret.pdf".into());
    doc.caption = Some(caption.into());
    doc.context_info = MessageField::some(ctx);
    let mut inner = wa::Message::default();
    inner.document_message = MessageField::some(doc);
    let mut doc_wrapper = wa::message::FutureProofMessage::default();
    doc_wrapper.message = MessageField::some(inner);
    let mut with_caption = wa::Message::default();
    with_caption.document_with_caption_message = MessageField::some(doc_wrapper);
    let mut eph_wrapper = wa::message::FutureProofMessage::default();
    eph_wrapper.message = MessageField::some(with_caption);
    let mut outer = wa::Message::default();
    outer.ephemeral_message = MessageField::some(eph_wrapper);
    outer
}

fn sealed_hey(
    reveal_key_id: &str,
    secret: [u8; 32],
) -> (wa::Message, whatsapp_rust::wacore::scheduled::ScheduledRevealKey) {
    let mut reveal = wa::message::ConditionalRevealMessage::default();
    reveal.conditional_reveal_message_type = Some(
        wa::message::conditional_reveal_message::ConditionalRevealMessageType::SCHEDULED_MESSAGE,
    );
    reveal.reveal_key_id = Some(reveal_key_id.into());
    reveal.enc_iv = Some(vec![0x5a; 12]);
    reveal.enc_payload = Some(vec![
        0x8d, 0x33, 0x8c, 0x3b, 0xcb, 0x28, 0x6b, 0x3e, 0x8b, 0xa2, 0xda, 0x1a, 0x3e, 0x1a,
        0x8e, 0xa7, 0xf4, 0x69, 0x99, 0x6d, 0xd3,
    ]);
    let mut ctx = wa::MessageContextInfo::default();
    ctx.message_secret = Some(secret.to_vec());
    let mut outer = wa::Message::default();
    outer.conditional_reveal_message = MessageField::some(reveal);
    outer.message_context_info = MessageField::some(ctx);
    let key = whatsapp_rust::wacore::scheduled::ScheduledRevealKey::from_bytes(
        std::array::from_fn(|i| i as u8),
    );
    (outer, key)
}

#[test]
fn h3_live_edit_rejects_forwarded_and_out_of_window_except_note_to_self() {
    let rig = Rig::new();
    let base_ts = 1_700_000_000;
    rig.receive_at(dm("FWD-1"), base_ts, wa::Message::text("forwarded"));
    let mut fwd = rig.stored(ANA, "FWD-1").unwrap();
    fwd.forwarded = true;
    rig.store.upsert_message(&fwd).unwrap();
    rig.receive_at(dm("E-FWD"), base_ts + 10, edit("FWD-1", "tampered"));
    assert_eq!(
        rig.stored(ANA, "FWD-1").unwrap().kind,
        MessageKind::Text("forwarded".into())
    );

    rig.receive_at(dm("WIN-1"), base_ts, wa::Message::text("orig"));
    rig.receive_at(dm("E-LATE"), base_ts + 1200, edit("WIN-1", "too late"));
    assert_eq!(
        rig.stored(ANA, "WIN-1").unwrap().kind,
        MessageKind::Text("orig".into())
    );
    rig.receive_at(dm("E-OK"), base_ts + 1199, edit("WIN-1", "in time"));
    assert_eq!(
        rig.stored(ANA, "WIN-1").unwrap().kind,
        MessageKind::Text("in time".into())
    );

    let own = "15559999999@s.whatsapp.net";
    let note_in = Incoming {
        id: "SELF-1",
        chat: own,
        sender: own,
        sender_alt: None,
        from_me: true,
    };
    let note_edit = Incoming {
        id: "E-SELF",
        chat: own,
        sender: own,
        sender_alt: None,
        from_me: true,
    };
    rig.receive_at(note_in, base_ts, wa::Message::text("self note"));
    rig.receive_at(note_edit, base_ts + 100_000, edit("SELF-1", "edited later"));
    assert_eq!(
        rig.stored(own, "SELF-1").unwrap().kind,
        MessageKind::Text("edited later".into())
    );

    let nl_chat = ChatId::new("120363999@newsletter");
    let nl_author = ingest::Author {
        id: "120363999@newsletter".into(),
        from_me: false,
    };
    let nl_msg = MessageItem {
        id: MessageId::new("NL-1"),
        chat_id: nl_chat.clone(),
        sender_id: UserId::new("120363999@newsletter"),
        sender_name: "Channel".into(),
        outgoing: false,
        timestamp: base_ts,
        seq: 0,
        kind: MessageKind::Text("post".into()),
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
    };
    rig.store.upsert_message(&nl_msg).unwrap();
    ingest::edit(
        &rig.core,
        &nl_chat,
        &MessageId::new("NL-1"),
        &nl_author,
        "nl too late",
        base_ts + 30 * 86_400,
    );
    assert_eq!(
        rig.stored("120363999@newsletter", "NL-1").unwrap().kind,
        MessageKind::Text("post".into())
    );
    ingest::edit(
        &rig.core,
        &nl_chat,
        &MessageId::new("NL-1"),
        &nl_author,
        "nl ok",
        base_ts + 30 * 86_400 - 1,
    );
    assert_eq!(
        rig.stored("120363999@newsletter", "NL-1").unwrap().kind,
        MessageKind::Text("nl ok".into())
    );
}

#[test]
fn h3_live_revoke_window_enforced_except_admin_and_history_replay() {
    let rig = Rig::new();
    let base_ts = 1_700_000_000;
    let group_ana = Incoming {
        id: "GR-1",
        chat: GROUP,
        sender: ANA,
        sender_alt: None,
        from_me: false,
    };
    rig.receive_at(group_ana, base_ts, wa::Message::text("stay"));
    let late_sender = inbound_with_edit_attr(
        "R-LATE",
        GROUP,
        ANA,
        false,
        base_ts + 259_201,
        EditAttribute::SenderRevoke,
        revoke("GR-1"),
    );
    ingest::message(&rig.core, &late_sender, true);
    assert!(!rig.stored(GROUP, "GR-1").unwrap().deleted);

    let late_admin = inbound_with_edit_attr(
        "R-ADMIN",
        GROUP,
        BOB,
        false,
        base_ts + 500_000,
        EditAttribute::AdminRevoke,
        revoke("GR-1"),
    );
    ingest::message(&rig.core, &late_admin, true);
    assert!(rig.stored(GROUP, "GR-1").unwrap().deleted);

    let mut conv = wa::Conversation::default();
    conv.id = ANA.into();
    conv.conversation_timestamp = Some((base_ts + 500_000) as u64);
    conv.messages = vec![
        history_entry("H-EDIT", base_ts as u64, false, wa::Message::text("orig")),
        history_entry(
            "H-EDIT-OP",
            (base_ts + 500_000) as u64,
            false,
            edit("H-EDIT", "history edited"),
        ),
        history_entry("H-FWD", base_ts as u64, false, {
            let mut msg = wa::Message::text("fwd orig");
            let mut ext = wa::message::ExtendedTextMessage::default();
            ext.text = Some("fwd orig".into());
            let mut ctx = wa::ContextInfo::default();
            ctx.is_forwarded = Some(true);
            ext.context_info = MessageField::some(ctx);
            msg.conversation = None;
            msg.extended_text_message = MessageField::some(ext);
            msg
        }),
        history_entry(
            "H-FWD-OP",
            (base_ts + 10) as u64,
            false,
            edit("H-FWD", "fwd edited"),
        ),
        history_entry("H-REV", base_ts as u64, false, wa::Message::text("rev orig")),
        history_entry(
            "H-REV-OP",
            (base_ts + 500_000) as u64,
            false,
            revoke("H-REV"),
        ),
    ];
    let mut sync = wa::HistorySync::default();
    sync.conversations = vec![conv];
    ingest::history(&rig.core, &sync);

    assert_eq!(
        rig.stored(ANA, "H-EDIT").unwrap().kind,
        MessageKind::Text("history edited".into())
    );
    assert_eq!(
        rig.stored(ANA, "H-FWD").unwrap().kind,
        MessageKind::Text("fwd orig".into())
    );
    assert!(rig.stored(ANA, "H-REV").unwrap().deleted);
}

#[test]
fn m3_wrapped_ephemeral_and_scheduled_reveal_preserve_expiration() {
    let (_dir, store, core, _app) = sqlite_core();
    let chat = ChatId::new(ANA);
    let current = crate::whatsapp::core::now();
    let doc_msg = wrapped_ephemeral_doc(86_400, "disappearing doc");
    let inbound = inbound_with_edit_attr(
        "EPH-DOC-1",
        ANA,
        ANA,
        false,
        current,
        EditAttribute::Empty,
        doc_msg,
    );
    ingest::message(&core, &inbound, true);
    let saved = store
        .get_message(&chat, &MessageId::new("EPH-DOC-1"))
        .unwrap()
        .unwrap();
    assert_eq!(saved.ephemeral_expiration, 86_400);

    let (mut proto, key) = sealed_hey("rk-eph-1", [7u8; 32]);
    let mut ctx = wa::ContextInfo::default();
    ctx.expiration = Some(604_800);
    let mut ext = wa::message::ExtendedTextMessage::default();
    ext.text = Some("carrier".into());
    ext.context_info = MessageField::some(ctx);
    proto.extended_text_message = MessageField::some(ext);
    let env = crate::storage::IncomingScheduledEnvelope {
        reveal_key_id: "rk-eph-1".into(),
        chat_id: chat.clone(),
        message_id: MessageId::new("SCHED-EPH-1"),
        sender_id: UserId::new(ANA),
        sender_name: "Ana".into(),
        wire_sender: Some(ANA.into()),
        outgoing: false,
        timestamp: current,
        scheduled_at: current + 60,
        raw_proto: proto.encode_to_vec(),
        created_at: current,
        ephemeral_expiration: 0,
    };
    store.save_incoming_scheduled_envelope(&env).unwrap();
    let revealed = ScheduledMessageRevealed::builder()
        .reveal_key_id("rk-eph-1".into())
        .reveal_key(key)
        .chat(jid::parse(ANA).unwrap())
        .scheduled_at((current + 60) as u64)
        .build();
    ingest::scheduled_revealed(&core, &revealed);
    let revealed_msg = store
        .get_message(&chat, &MessageId::new("SCHED-EPH-1"))
        .unwrap()
        .unwrap();
    assert_eq!(revealed_msg.kind, MessageKind::Text("hey".into()));
    assert_eq!(revealed_msg.ephemeral_expiration, 604_800);
}

#[test]
fn m2_sanitize_synced_outgoing_view_once_clears_text_and_link_preview() {
    let mut item = MessageItem {
        id: MessageId::new("VO-SYNC-TEXT"),
        chat_id: ChatId::new(ANA),
        sender_id: UserId::new("15559999999@s.whatsapp.net"),
        sender_name: "You".into(),
        outgoing: true,
        timestamp: 1_700_000_000,
        seq: 0,
        kind: MessageKind::Text("secret https://example.invalid".into()),
        reply_to: None,
        reactions: Vec::new(),
        receipt: ReceiptState::Sent,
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
        link_preview: Some(LinkPreview {
            url: "https://example.invalid".into(),
            title: Some("Secret".into()),
            description: Some("Hidden".into()),
            canonical_url: None,
            thumbnail_path: None,
        }),
        label_ids: Vec::new(),
    };
    ingest::sanitize_synced_outgoing_view_once(&mut item);
    assert!(item.view_once_opened);
    assert_eq!(item.kind, MessageKind::Text(String::new()));
    assert!(item.link_preview.is_none());
}

#[test]
fn l1_l2_tombstones_and_cutoffs_block_call_sync_and_undecryptable_placeholders() {
    let (_dir, store, core, _app) = sqlite_core();
    let chat = ChatId::new(ANA);
    store.upsert_chat(&core.blank_chat(&chat)).unwrap();
    let call_msg_id = MessageId::new("call:CALL-TOMB");
    store.upsert_message(&MessageItem {
        id: call_msg_id.clone(),
        chat_id: chat.clone(),
        sender_id: UserId::new(ANA),
        sender_name: "Ana".into(),
        outgoing: false,
        timestamp: 1_000,
        seq: 0,
        kind: MessageKind::Text("temp".into()),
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
    }).unwrap();
    store.delete_message(&chat, &call_msg_id).unwrap();
    assert!(store.is_message_deleted_tombstone(&chat, &call_msg_id).unwrap());

    let tomb_record = CallRecord {
        call_id: "CALL-TOMB".into(),
        peer_id: UserId::new(ANA),
        peer_name: "Ana".into(),
        chat_id: Some(chat.clone()),
        direction: CallDirection::Incoming,
        is_video: false,
        is_group: false,
        outcome: CallOutcome::Missed,
        started_at: 2_000,
        duration_secs: None,
        participants: vec![UserId::new(ANA)],
    };
    ingest::sync_call_to_chat_message(&core, &tomb_record, true);
    assert!(store.get_message(&chat, &call_msg_id).unwrap().is_none());

    store.set_chat_cleared_before(&chat, 5_000).unwrap();
    let old_record = CallRecord {
        call_id: "CALL-OLD".into(),
        started_at: 5_000,
        ..tomb_record.clone()
    };
    ingest::sync_call_to_chat_message(&core, &old_record, true);
    assert!(
        store
            .get_message(&chat, &MessageId::new("call:CALL-OLD"))
            .unwrap()
            .is_none()
    );
    let new_record = CallRecord {
        call_id: "CALL-NEW".into(),
        started_at: 5_001,
        ..tomb_record
    };
    ingest::sync_call_to_chat_message(&core, &new_record, true);
    assert!(
        store
            .get_message(&chat, &MessageId::new("call:CALL-NEW"))
            .unwrap()
            .is_some()
    );

    let und_id = MessageId::new("UND-TOMB");
    store.upsert_message(&MessageItem {
        id: und_id.clone(),
        chat_id: chat.clone(),
        sender_id: UserId::new(ANA),
        sender_name: "Ana".into(),
        outgoing: false,
        timestamp: 6_000,
        seq: 0,
        kind: MessageKind::Text("gone".into()),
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
    }).unwrap();
    store.delete_message(&chat, &und_id).unwrap();
    let info = Arc::new(MessageInfo {
        source: MessageSource {
            chat: jid::parse(ANA).unwrap(),
            sender: jid::parse(ANA).unwrap(),
            ..Default::default()
        },
        id: "UND-TOMB".into(),
        push_name: "Ana".into(),
        timestamp: Timestamp::from_secs(6_000).unwrap(),
        ..Default::default()
    });
    let event = UndecryptableMessage::builder()
        .info(info)
        .is_unavailable(true)
        .unavailable_type(UnavailableType::Unknown)
        .decrypt_fail_mode(DecryptFailMode::Show)
        .build();
    ingest::undecryptable(&core, &event);
    assert!(store.get_message(&chat, &und_id).unwrap().is_none());
}

#[test]
fn l3_group_member_cannot_hijack_another_members_unavailable_placeholder() {
    let rig = Rig::new();
    let info = Arc::new(MessageInfo {
        source: MessageSource {
            chat: jid::parse(GROUP).unwrap(),
            sender: jid::parse(ANA).unwrap(),
            is_group: true,
            ..Default::default()
        },
        id: "PH-GRP-1".into(),
        push_name: "Ana".into(),
        timestamp: Timestamp::from_secs(1_700_000_000).unwrap(),
        ..Default::default()
    });
    let event = UndecryptableMessage::builder()
        .info(info)
        .is_unavailable(true)
        .unavailable_type(UnavailableType::Unknown)
        .decrypt_fail_mode(DecryptFailMode::Show)
        .build();
    ingest::undecryptable(&rig.core, &event);
    assert_eq!(
        rig.stored(GROUP, "PH-GRP-1").unwrap().kind,
        MessageKind::Unavailable
    );

    rig.receive_at(
        from("PH-GRP-1", GROUP, BOB),
        1_700_000_010,
        wa::Message::text("spoofed"),
    );
    assert_eq!(
        rig.stored(GROUP, "PH-GRP-1").unwrap().kind,
        MessageKind::Unavailable
    );

    rig.receive_at(
        from("PH-GRP-1", GROUP, ANA),
        1_700_000_020,
        wa::Message::text("real message"),
    );
    assert_eq!(
        rig.stored(GROUP, "PH-GRP-1").unwrap().kind,
        MessageKind::Text("real message".into())
    );

    let mut empty_sender_ph = rig.stored(GROUP, "PH-GRP-1").unwrap();
    empty_sender_ph.id = MessageId::new("PH-EMPTY");
    empty_sender_ph.sender_id = UserId::new("");
    empty_sender_ph.kind = MessageKind::Unavailable;
    rig.store.upsert_message(&empty_sender_ph).unwrap();
    rig.receive_at(
        from("PH-EMPTY", GROUP, BOB),
        1_700_000_030,
        wa::Message::text("filled empty"),
    );
    assert_eq!(
        rig.stored(GROUP, "PH-EMPTY").unwrap().kind,
        MessageKind::Text("filled empty".into())
    );

    let mut group_sender_ph = rig.stored(GROUP, "PH-GRP-1").unwrap();
    group_sender_ph.id = MessageId::new("PH-GROUP-SENDER");
    group_sender_ph.sender_id = UserId::new(GROUP);
    group_sender_ph.kind = MessageKind::Unavailable;
    rig.store.upsert_message(&group_sender_ph).unwrap();
    rig.receive_at(
        from("PH-GROUP-SENDER", GROUP, ANA),
        1_700_000_040,
        wa::Message::text("filled group"),
    );
    assert_eq!(
        rig.stored(GROUP, "PH-GROUP-SENDER").unwrap().kind,
        MessageKind::Text("filled group".into())
    );
}
