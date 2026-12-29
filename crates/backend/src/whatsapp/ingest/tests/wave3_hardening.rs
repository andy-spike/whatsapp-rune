use crate::storage::StorageError;
use crate::whatsapp::test_support::*;
use crate::whatsapp::{ingest, jid};
use std::path::PathBuf;
use whatsapp_rust::types::events::{
    BatchOrigin, InboundMessage, LazyHistorySync, MessageBatch,
};
use whatsapp_rust::waproto::protobuf::Message as _;

pub(super) fn temp_dir(prefix: &str) -> PathBuf {
    static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let dir = std::env::temp_dir().join(format!(
        "{prefix}-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

pub(super) fn sqlite_core() -> (Arc<SqliteChatStore>, Arc<Core>, AppBridge, PathBuf) {
    let dir = temp_dir("wr-wave3-hardening");
    let db = dir.join("app.db");
    let store = Arc::new(SqliteChatStore::open(&db).unwrap());
    let (app, worker) = bridge::channel(None);
    let core = Arc::new(Core::new(store.clone(), worker.sink(), dir.join("cache")));
    core.set_own(jid::parse("15559999999@s.whatsapp.net").as_ref(), None);
    (store, core, app, db)
}

pub(super) fn drain_events(app: &AppBridge) -> Vec<BackendEvent> {
    let mut out = Vec::new();
    app.drain_events(&mut out);
    out
}

pub(super) fn zlib_stored(raw: &[u8]) -> Vec<u8> {
    let mut out = vec![0x78, 0x01];
    let chunks: Vec<&[u8]> = if raw.is_empty() {
        vec![&[][..]]
    } else {
        raw.chunks(u16::MAX as usize).collect()
    };
    for (idx, chunk) in chunks.iter().enumerate() {
        out.push(if idx + 1 == chunks.len() { 0x01 } else { 0x00 });
        let len = chunk.len() as u16;
        out.extend_from_slice(&len.to_le_bytes());
        out.extend_from_slice(&(!len).to_le_bytes());
        out.extend_from_slice(chunk);
    }
    let (mut a, mut b) = (1u32, 0u32);
    for &byte in raw {
        a = (a + u32::from(byte)) % 65_521;
        b = (b + a) % 65_521;
    }
    out.extend_from_slice(&((b << 16) | a).to_be_bytes());
    out
}

pub(super) fn history_entry(id: &str, ts: u64, from_me: bool, msg: wa::Message) -> wa::HistorySyncMsg {
    let mut msg_key = wa::MessageKey::default();
    msg_key.id = Some(id.into());
    msg_key.from_me = Some(from_me);
    let mut info = wa::WebMessageInfo::default();
    info.key = MessageField::some(msg_key);
    info.message = MessageField::some(msg);
    info.message_timestamp = Some(ts);
    let mut entry = wa::HistorySyncMsg::default();
    entry.message = MessageField::some(info);
    entry
}

pub(super) fn text_with_secret(body: &str, secret: [u8; 32]) -> wa::Message {
    let mut msg = wa::Message::text(body);
    let mut ctx = wa::MessageContextInfo::default();
    ctx.message_secret = Some(secret.to_vec());
    msg.message_context_info = MessageField::some(ctx);
    msg
}

pub(super) fn receive_live(core: &Core, source: MessageSource, id: &str, ts: i64, msg: wa::Message) {
    let info = MessageInfo {
        source,
        id: id.into(),
        push_name: "Ana".into(),
        timestamp: whatsapp_rust::time::from_secs_or_now(ts),
        ..MessageInfo::default()
    };
    let inbound = InboundMessage::builder()
        .message(Arc::new(msg))
        .info(Arc::new(info))
        .build();
    ingest::handle(
        core,
        &Event::Messages(
            MessageBatch::builder()
                .messages(Arc::from(vec![inbound]))
                .origin(BatchOrigin::Live)
                .build(),
        ),
    );
}

pub(super) fn sealed_hey(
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

pub(super) fn live_location_msg(lat: f64, lng: f64) -> wa::Message {
    let mut live = wa::message::LiveLocationMessage::default();
    live.degrees_latitude = Some(lat);
    live.degrees_longitude = Some(lng);
    let mut msg = wa::Message::default();
    msg.live_location_message = MessageField::some(live);
    msg
}

pub(super) fn live_location_edit_msg(target: &str, lat: f64, lng: f64) -> wa::Message {
    let mut inner = live_location_msg(lat, lng);
    inner.message_context_info = MessageField::none();
    let mut proto = wa::message::ProtocolMessage::default();
    proto.r#type = Some(wa::message::protocol_message::Type::MessageEdit);
    proto.key = key(target);
    proto.edited_message = MessageField::some(inner);
    let mut outer = wa::Message::default();
    outer.protocol_message = MessageField::some(proto);
    outer
}

pub(super) fn live_location_cancel(target: &str) -> wa::Message {
    let mut cancel = wa::message::RequestLocationUpdateMessage::default();
    cancel.key = key(target);
    cancel.update_type = Some(wa::message::request_location_update_message::UpdateType::Cancel);
    let mut msg = wa::Message::default();
    msg.request_location_update_message = MessageField::some(cancel);
    msg
}

pub(super) fn make_text_item(chat: &ChatId, id: &str, ts: i64, outgoing: bool, text: &str) -> MessageItem {
    MessageItem {
        id: MessageId::new(id),
        chat_id: chat.clone(),
        sender_id: UserId::new(if outgoing { "15559999999@s.whatsapp.net" } else { ANA }),
        sender_name: if outgoing { "You" } else { "Ana" }.into(),
        outgoing,
        timestamp: ts,
        seq: 0,
        kind: MessageKind::Text(text.into()),
        reply_to: None,
        reactions: Vec::new(),
        receipt: if outgoing { ReceiptState::Sent } else { ReceiptState::Delivered },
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

pub(super) fn event_edit_msg(target: &str, new_name: &str) -> wa::Message {
    let mut ev = wa::message::EventMessage::default();
    ev.name = Some(new_name.into());
    ev.start_time = Some(1_700_020_000);
    let mut inner = wa::Message::default();
    inner.event_message = MessageField::some(ev);
    let mut proto = wa::message::ProtocolMessage::default();
    proto.r#type = Some(wa::message::protocol_message::Type::MESSAGE_EDIT);
    proto.key = key(target);
    proto.edited_message = MessageField::some(inner);
    let mut outer = wa::Message::default();
    outer.protocol_message = MessageField::some(proto);
    outer
}

#[test]
fn history_fencing_blocks_commit_and_batches_secrets_atomically() {
    let (store, core, _app, db) = sqlite_core();
    let chat = ChatId::new(ANA);

    let mut conv = wa::Conversation::default();
    conv.id = ANA.into();
    conv.messages = vec![history_entry("F1", 100, false, text_with_secret("one", [0x11; 32]))];
    let mut sync = wa::HistorySync::default();
    sync.conversations = vec![conv.clone()];
    let raw = sync.encode_to_vec();
    let compressed = zlib_stored(&raw);
    let staged_key = StagedHistoryKey {
        chat: ANA.into(),
        sender: ANA.into(),
        id: "chunk-fence".into(),
    };
    let staged_meta = StagedHistoryMeta {
        sync_type: Some(0),
        chunk_order: Some(1),
        progress: Some(100),
        session_id: None,
    };
    store.stage_history_chunk(&staged_key, &staged_meta, &compressed, 10).unwrap();

    core.set_quarantined(true);
    let event = Event::HistorySync(Box::new(LazyHistorySync::new(
        compressed.clone().into(),
        raw.len(),
        0,
        Some(1),
        Some(100),
    )));
    ingest::handle(&core, &event);
    assert!(store.get_chat(&chat).unwrap().is_none());
    assert_eq!(store.list_pending_staged_history_chunks().unwrap().len(), 1);
    core.set_quarantined(false);

    let write_guard = crate::whatsapp::core::lock(&core.writes);
    let core_bg = core.clone();
    let conv_bg = conv.clone();
    let handle = std::thread::spawn(move || {
        ingest::history_conversation_for_sync(&core_bg, &conv_bg, None)
    });
    std::thread::sleep(std::time::Duration::from_millis(50));
    core.advance_wipe_epoch();
    drop(write_guard);
    assert!(handle.join().unwrap().is_none());
    assert!(store.get_chat(&chat).unwrap().is_none());
    assert!(store.get_message(&chat, &MessageId::new("F1")).unwrap().is_none());

    let conn = rusqlite::Connection::open(&db).unwrap();
    conn.execute_batch(
        "CREATE TRIGGER fail_secret_insert BEFORE INSERT ON message_secrets
         WHEN NEW.message_id = 'S2'
         BEGIN SELECT RAISE(ABORT, 'secret fail'); END;",
    )
    .unwrap();
    let mut atomic_conv = wa::Conversation::default();
    atomic_conv.id = BOB.into();
    atomic_conv.messages = vec![
        history_entry("S1", 100, false, text_with_secret("first", [0x21; 32])),
        history_entry("S2", 200, false, text_with_secret("second", [0x22; 32])),
    ];
    let mut atomic_sync = wa::HistorySync::default();
    atomic_sync.conversations = vec![atomic_conv.clone()];
    ingest::history(&core, &atomic_sync);
    assert!(store.get_message(&ChatId::new(BOB), &MessageId::new("S1")).unwrap().is_none());
    assert!(store.get_message_secret(&ChatId::new(BOB), &MessageId::new("S1")).unwrap().is_none());

    conn.execute_batch("DROP TRIGGER fail_secret_insert;").unwrap();
    ingest::history(&core, &atomic_sync);
    assert_eq!(
        store.get_message_secret(&ChatId::new(BOB), &MessageId::new("S1")).unwrap(),
        Some(vec![0x21; 32])
    );
    assert_eq!(
        store.get_message_secret(&ChatId::new(BOB), &MessageId::new("S2")).unwrap(),
        Some(vec![0x22; 32])
    );
}

#[test]
fn corrupt_live_history_sync_marks_staged_chunk_ingested_unless_fenced_and_scopes_failures() {
    let (store, core, _app, _db) = sqlite_core();
    let corrupt = b"not-valid-zlib".to_vec();
    let key_corrupt = StagedHistoryKey {
        chat: ANA.into(),
        sender: ANA.into(),
        id: "chunk-corrupt".into(),
    };
    let meta = StagedHistoryMeta {
        sync_type: Some(0),
        chunk_order: Some(2),
        progress: Some(100),
        session_id: None,
    };
    store.stage_history_chunk(&key_corrupt, &meta, &corrupt, 20).unwrap();
    let corrupt_event = Event::HistorySync(Box::new(LazyHistorySync::new(
        corrupt.clone().into(),
        128,
        0,
        Some(2),
        Some(100),
    )));
    core.set_quarantined(true);
    ingest::handle(&core, &corrupt_event);
    assert_eq!(store.list_pending_staged_history_chunks().unwrap().len(), 1);
    core.set_quarantined(false);

    ingest::handle(&core, &corrupt_event);
    assert!(store.list_pending_staged_history_chunks().unwrap().is_empty());

    let mut conv = wa::Conversation::default();
    conv.id = ANA.into();
    conv.messages = vec![history_entry("H-SCOPE", 100, false, wa::Message::text("ok"))];
    let mut sync = wa::HistorySync::default();
    sync.conversations = vec![conv];
    let raw = sync.encode_to_vec();
    let compressed = zlib_stored(&raw);
    let key_ok = StagedHistoryKey {
        chat: ANA.into(),
        sender: ANA.into(),
        id: "chunk-ok".into(),
    };
    store.stage_history_chunk(&key_ok, &meta, &compressed, 30).unwrap();
    let event = Event::HistorySync(Box::new(LazyHistorySync::new(
        compressed.into(),
        raw.len(),
        0,
        Some(3),
        Some(100),
    )));
    let _ = core.scope_storage_failures(|| {
        let _: Option<()> = core.checked(Err(StorageError::Corrupt("unrelated".into())));
        ingest::handle(&core, &event);
    });
    assert!(store.list_pending_staged_history_chunks().unwrap().is_empty());
}

#[test]
fn status_revoke_and_live_location_enforce_author_and_resolve_merged_chat() {
    let (store, core, _app, _db) = sqlite_core();
    let status_item = StatusItem {
        id: MessageId::new("ST1"),
        author: UserId::new(ANA),
        author_name: "Ana".into(),
        wire_author: Some(ANA.into()),
        outgoing: false,
        timestamp: 100,
        content: StatusContent::Text {
            text: "Ana status".into(),
            background_argb: 0xFF000000,
            font: 0,
        },
        viewed: false,
        raw_proto: None,
        audience: None,
    };
    store.upsert_status(&status_item, None).unwrap();

    let status_revoke = |sender: &str, from_me: bool| {
        let info = MessageInfo {
            source: MessageSource {
                chat: jid::parse("status@broadcast").unwrap(),
                sender: jid::parse(sender).unwrap(),
                is_from_me: from_me,
                ..MessageSource::default()
            },
            id: "REV-ST".into(),
            timestamp: whatsapp_rust::time::from_secs_or_now(120),
            ..MessageInfo::default()
        };
        let inbound = InboundMessage::builder()
            .message(Arc::new(revoke("ST1")))
            .info(Arc::new(info))
            .build();
        ingest::message_with_mode(&core, &inbound, ingest::IngestMode::Live);
    };

    status_revoke(BOB, false);
    assert_eq!(store.list_active_statuses(0).unwrap().len(), 1);
    status_revoke(ANA, true);
    assert_eq!(store.list_active_statuses(0).unwrap().len(), 1);
    status_revoke(ANA, false);
    assert!(store.list_active_statuses(0).unwrap().is_empty());

    let group = jid::parse(GROUP).unwrap();
    let ana_source = MessageSource {
        chat: group.clone(),
        sender: jid::parse(ANA).unwrap(),
        ..MessageSource::default()
    };
    let bob_source = MessageSource {
        chat: group,
        sender: jid::parse(BOB).unwrap(),
        ..MessageSource::default()
    };
    receive_live(&core, ana_source.clone(), "LOC1", 100, live_location_msg(1.0, 2.0));
    receive_live(&core, bob_source.clone(), "LOC-BAD-UPD", 110, live_location_edit_msg("LOC1", 9.0, 9.0));
    receive_live(&core, bob_source, "LOC-BAD-END", 120, live_location_cancel("LOC1"));
    let stored = store.get_message(&ChatId::new(GROUP), &MessageId::new("LOC1")).unwrap().unwrap();
    assert!(matches!(
        stored.kind,
        MessageKind::Location {
            latitude,
            longitude,
            live: true,
            live_ended: false,
            ..
        } if latitude == 1.0 && longitude == 2.0
    ));

    receive_live(&core, ana_source.clone(), "LOC-OK-UPD", 130, live_location_edit_msg("LOC1", 3.0, 4.0));
    receive_live(&core, ana_source, "LOC-OK-END", 140, live_location_cancel("LOC1"));
    let updated = store.get_message(&ChatId::new(GROUP), &MessageId::new("LOC1")).unwrap().unwrap();
    assert!(matches!(
        updated.kind,
        MessageKind::Location {
            latitude,
            longitude,
            live: true,
            live_ended: true,
            ..
        } if latitude == 3.0 && longitude == 4.0
    ));

    let lid = ChatId::new("777001@lid");
    let pn = ChatId::new(ANA);
    receive_live(
        &core,
        MessageSource {
            chat: jid::parse(ANA).unwrap(),
            sender: jid::parse(ANA).unwrap(),
            ..MessageSource::default()
        },
        "LOC-DM",
        100,
        live_location_msg(10.0, 20.0),
    );
    core.merge_chats(&lid, &pn);
    let ana_author = ingest::Author { id: ANA.into(), from_me: false };
    ingest::live_location_update(&core, &lid, &MessageId::new("LOC-DM"), &ana_author, 11.0, 22.0, 150);
    ingest::live_location_ended(&core, &lid, &MessageId::new("LOC-DM"), &ana_author);
    let dm_loc = store.get_message(&pn, &MessageId::new("LOC-DM")).unwrap().unwrap();
    assert!(matches!(
        dm_loc.kind,
        MessageKind::Location {
            latitude,
            longitude,
            live: true,
            live_ended: true,
            ..
        } if latitude == 11.0 && longitude == 22.0
    ));
}

#[test]
fn poll_vote_event_response_and_event_edit_resolve_merged_chat_and_hold_write_lock() {
    let (store, core, _app, _db) = sqlite_core();
    let pn = ChatId::new(ANA);
    let lid = ChatId::new("888002@lid");
    let ana = jid::parse(ANA).unwrap();
    let src = MessageSource {
        chat: ana.clone(),
        sender: ana.clone(),
        ..MessageSource::default()
    };
    let secret = [0x44u8; 32];
    receive_live(&core, src.clone(), "POLL1", 100, poll_message(&secret));
    receive_live(&core, src, "EV1", 100, event_message(&secret));
    core.merge_chats(&lid, &pn);

    let vote_msg = poll_update("POLL1", &secret, ANA, ANA, &["Yes"]);
    let (poll_enc, poll_iv) = match crate::whatsapp::convert::classify(&vote_msg) {
        crate::whatsapp::convert::Content::PollVote { enc_payload, enc_iv, .. } => (enc_payload, enc_iv),
        _ => panic!("expected poll vote"),
    };
    let resp_msg = event_response(
        "EV1",
        &secret,
        ANA,
        ANA,
        wa::message::event_response_message::EventResponseType::Going,
        150_000,
        1,
    );
    let (ev_enc, ev_iv) = match crate::whatsapp::convert::classify(&resp_msg) {
        crate::whatsapp::convert::Content::EventResponse { enc_payload, enc_iv, .. } => (enc_payload, enc_iv),
        _ => panic!("expected event response"),
    };
    let edited_kind = match crate::whatsapp::convert::classify(&event_edit_msg("EV1", "Renamed")) {
        crate::whatsapp::convert::Content::EventEdit { kind, .. } => kind,
        _ => panic!("expected event edit"),
    };

    let guard = crate::whatsapp::core::lock(&core.writes);
    let c1 = core.clone();
    let l1 = lid.clone();
    let t1 = std::thread::spawn(move || {
        let author = ingest::Author { id: ANA.into(), from_me: false };
        ingest::poll_vote(&c1, &l1, &MessageId::new("POLL1"), &author, ANA, &poll_enc, &poll_iv, 120);
    });
    let c2 = core.clone();
    let l2 = lid.clone();
    let t2 = std::thread::spawn(move || {
        let author = ingest::Author { id: ANA.into(), from_me: false };
        ingest::event_response(&c2, &l2, &MessageId::new("EV1"), &author, ANA, &ev_enc, &ev_iv, 130);
    });
    let c3 = core.clone();
    let l3 = lid.clone();
    let t3 = std::thread::spawn(move || {
        let author = ingest::Author { id: ANA.into(), from_me: false };
        ingest::event_edit(&c3, &l3, &MessageId::new("EV1"), &author, edited_kind, 140);
    });
    std::thread::sleep(std::time::Duration::from_millis(60));
    if let MessageKind::Poll { votes, .. } = store.get_message(&pn, &MessageId::new("POLL1")).unwrap().unwrap().kind {
        assert!(votes.is_empty());
    }
    if let MessageKind::Event { name, responses, .. } = store.get_message(&pn, &MessageId::new("EV1")).unwrap().unwrap().kind {
        assert_eq!(name, "Launch");
        assert!(responses.is_empty());
    }
    drop(guard);
    t1.join().unwrap();
    t2.join().unwrap();
    t3.join().unwrap();

    if let MessageKind::Poll { votes, .. } = store.get_message(&pn, &MessageId::new("POLL1")).unwrap().unwrap().kind {
        assert_eq!(votes.len(), 1);
    } else {
        panic!("expected poll");
    }
    if let MessageKind::Event { name, responses, .. } = store.get_message(&pn, &MessageId::new("EV1")).unwrap().unwrap().kind {
        assert_eq!(name, "Renamed");
        assert_eq!(responses.len(), 1);
    } else {
        panic!("expected event");
    }
}

