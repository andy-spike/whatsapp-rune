use crate::bridge::{self, AppBridge, BackendEvent};
use crate::domain::*;
use crate::media::test_dir::TestDir;
use crate::storage::{ChatStore, SqliteChatStore};
use crate::whatsapp::core::{Core, PendingAction, now};
use crate::whatsapp::test_support::*;
use crate::whatsapp::{ingest, jid};
use std::sync::{Arc, Barrier};
use std::thread;
use whatsapp_rust::Timestamp;
use whatsapp_rust::types::events::{
    DisableLinkPreviewsUpdate, Event, InboundMessage, ScheduledMessageRevealed, ServerAck,
    UnarchiveChatsSettingUpdate,
};
use whatsapp_rust::types::message::{EditAttribute, MessageInfo, MessageSource};
use whatsapp_rust::wacore::scheduled::ScheduledRevealKey;
use whatsapp_rust::waproto::protobuf::Message as _;

const OWN_PN: &str = "15559999999@s.whatsapp.net";
const CAROL: &str = "15553333333@s.whatsapp.net";

fn sqlite_core() -> (TestDir, Arc<SqliteChatStore>, Arc<Core>, AppBridge) {
    let dir = TestDir::new();
    let store = Arc::new(SqliteChatStore::open_in_memory().unwrap());
    let (app, worker) = bridge::channel(None);
    let core = Arc::new(Core::new(
        store.clone(),
        worker.sink(),
        dir.path().join("cache"),
    ));
    core.set_own(jid::parse(OWN_PN).as_ref(), None);
    (dir, store, core, app)
}

fn drain(app: &AppBridge) -> Vec<BackendEvent> {
    let mut out = Vec::new();
    app.drain_events(&mut out);
    out
}

fn sample_msg(
    chat: &ChatId,
    id: &str,
    sender: &str,
    ts: i64,
    outgoing: bool,
    kind: MessageKind,
) -> MessageItem {
    MessageItem {
        id: MessageId::new(id),
        chat_id: chat.clone(),
        sender_id: UserId::new(sender),
        sender_name: if outgoing { "You".into() } else { "Ana".into() },
        outgoing,
        timestamp: ts,
        seq: 0,
        kind,
        reply_to: None,
        reactions: Vec::new(),
        receipt: if outgoing {
            ReceiptState::Sent
        } else {
            ReceiptState::Delivered
        },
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

fn quoted_msg(target_chat: &ChatId, target_id: &str, preview: &str) -> QuotedMessage {
    QuotedMessage {
        message_id: MessageId::new(target_id),
        sender_name: "Ana".into(),
        preview: preview.into(),
        thumbnail_path: None,
        remote_jid: Some(target_chat.clone()),
        from_me: false,
    }
}

fn raw_reply_proto(body: &str, quoted_secret: &str) -> wa::Message {
    let mut ctx = wa::ContextInfo::default();
    ctx.quoted_message = MessageField::some(wa::Message::text(quoted_secret));
    let mut ext = wa::message::ExtendedTextMessage::default();
    ext.text = Some(body.to_owned());
    ext.context_info = MessageField::some(ctx);
    let mut msg = wa::Message::default();
    msg.extended_text_message = MessageField::some(ext);
    msg
}

fn sealed_hey(reveal_key_id: &str, secret: [u8; 32]) -> (wa::Message, ScheduledRevealKey) {
    let mut reveal = wa::message::ConditionalRevealMessage::default();
    reveal.conditional_reveal_message_type = Some(
        wa::message::conditional_reveal_message::ConditionalRevealMessageType::SCHEDULED_MESSAGE,
    );
    reveal.reveal_key_id = Some(reveal_key_id.into());
    reveal.enc_iv = Some(vec![0x5a; 12]);
    reveal.enc_payload = Some(vec![
        0x8d, 0x33, 0x8c, 0x3b, 0xcb, 0x28, 0x6b, 0x3e, 0x8b, 0xa2, 0xda, 0x1a, 0x3e, 0x1a, 0x8e,
        0xa7, 0xf4, 0x69, 0x99, 0x6d, 0xd3,
    ]);
    let mut ctx = wa::MessageContextInfo::default();
    ctx.message_secret = Some(secret.to_vec());
    let mut outer = wa::Message::default();
    outer.conditional_reveal_message = MessageField::some(reveal);
    outer.message_context_info = MessageField::some(ctx);
    let key = ScheduledRevealKey::from_bytes(std::array::from_fn(|i| i as u8));
    (outer, key)
}

#[allow(clippy::too_many_arguments)]
fn inbound_builder(
    id: &str,
    chat: &str,
    sender: &str,
    from_me: bool,
    ts: i64,
    is_offline: bool,
    unavailable_request_id: Option<&str>,
    stanza_eph: Option<u32>,
    comment_target: Option<&str>,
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
        push_name: "Sender".into(),
        timestamp: Timestamp::from_secs(ts).unwrap(),
        is_offline,
        unavailable_request_id: unavailable_request_id.map(str::to_owned),
        server_timestamp_us: unavailable_request_id.map(|_| ts * 1_000_000),
        edit: EditAttribute::Empty,
        ..Default::default()
    };
    let builder = InboundMessage::builder()
        .info(Arc::new(info))
        .message(Arc::new(message))
        .maybe_ephemeral_expiration(stanza_eph);
    if let Some(parent_id) = comment_target {
        let mut parent_key = wa::MessageKey::default();
        parent_key.id = Some(parent_id.into());
        builder.comment_target(Box::new(parent_key)).build()
    } else {
        builder.build()
    }
}

#[test]
fn opus_l2_update_settings_preserves_app_lock_hash_and_serializes_updates() {
    let (_dir, store, core, app) = sqlite_core();
    let _ = drain(&app);

    assert!(!core.update_settings(|_| false));
    assert!(drain(&app).is_empty());

    let ts = Timestamp::from_secs(1_700_000_000).unwrap();
    for iter in 0..32 {
        let hash = format!("$argon2id$iter-{iter}");
        let disable_previews = iter % 2 == 0;
        let unarchive = iter % 3 == 0;
        let barrier = Arc::new(Barrier::new(3));
        let (c1, c2, c3) = (core.clone(), core.clone(), core.clone());
        let (b1, b2, b3) = (barrier.clone(), barrier.clone(), barrier.clone());
        let h = hash.clone();

        let t1 = thread::spawn(move || {
            b1.wait();
            assert!(c1.update_settings(|s| {
                s.app_lock_hash = Some(h);
                true
            }));
        });
        let t2 = thread::spawn(move || {
            b2.wait();
            let mut action = wa::sync_action_value::PrivacySettingDisableLinkPreviewsAction::default();
            action.is_previews_disabled = Some(disable_previews);
            let update = DisableLinkPreviewsUpdate::builder()
                .previews_disabled(disable_previews).timestamp(ts)
                .action(Box::new(action)).from_full_sync(false).build();
            ingest::handle_app_state_event(&c2, &Event::DisableLinkPreviewsUpdate(update));
        });
        let t3 = thread::spawn(move || {
            b3.wait();
            let mut action = wa::sync_action_value::UnarchiveChatsSetting::default();
            action.unarchive_chats = Some(unarchive);
            let update = UnarchiveChatsSettingUpdate::builder()
                .unarchive_chats(unarchive).timestamp(ts)
                .action(Box::new(action)).from_full_sync(false).build();
            ingest::handle_app_state_event(&c3, &Event::UnarchiveChatsSettingUpdate(update));
        });
        for t in [t1, t2, t3] {
            t.join().unwrap();
        }
        let (mem, db) = (core.settings(), store.load_settings().unwrap());
        assert_eq!(mem.app_lock_hash.as_deref(), Some(hash.as_str()));
        assert_eq!(db.app_lock_hash.as_deref(), Some(hash.as_str()));
        assert_eq!(mem.disable_link_previews, disable_previews);
        assert_eq!(db.disable_link_previews, disable_previews);
        assert_eq!(mem.keep_chats_archived, !unarchive);
        assert_eq!(db.keep_chats_archived, !unarchive);
    }
}

#[test]
fn neon_h1_remove_chat_redacts_surviving_and_cross_chat_quotes_and_emits_upserts() {
    let (_dir, store, core, app) = sqlite_core();
    let ana = ChatId::new(ANA);
    let bob = ChatId::new(BOB);
    let ts = now() - 100;

    store.upsert_chat(&core.blank_chat(&ana)).unwrap();
    store.upsert_chat(&core.blank_chat(&bob)).unwrap();

    store
        .upsert_message(&sample_msg(
            &ana,
            "ANA-CLEAR",
            ANA,
            ts,
            false,
            MessageKind::Text("clear me".into()),
        ))
        .unwrap();
    let mut starred = sample_msg(
        &ana,
        "ANA-STAR",
        ANA,
        ts + 1,
        false,
        MessageKind::Text("surviving star".into()),
    );
    starred.starred = true;
    starred.reply_to = Some(quoted_msg(&ana, "ANA-CLEAR", "clear me"));
    store.upsert_message(&starred).unwrap();

    let mut cross_clear = sample_msg(
        &bob,
        "BOB-Q-CLEAR",
        BOB,
        ts + 2,
        false,
        MessageKind::Text("quoting cleared".into()),
    );
    cross_clear.reply_to = Some(quoted_msg(&ana, "ANA-CLEAR", "clear me"));
    store.upsert_message(&cross_clear).unwrap();

    let _ = drain(&app);
    ingest::remove_chat(&core, &ana, ts, true, false);
    let events = drain(&app);

    let star_after = store
        .get_message(&ana, &MessageId::new("ANA-STAR"))
        .unwrap()
        .unwrap();
    assert_eq!(
        star_after.reply_to.as_ref().map(|q| q.preview.as_str()),
        Some("This message was deleted")
    );
    let cross_after = store
        .get_message(&bob, &MessageId::new("BOB-Q-CLEAR"))
        .unwrap()
        .unwrap();
    assert_eq!(
        cross_after.reply_to.as_ref().map(|q| q.preview.as_str()),
        Some("This message was deleted")
    );
    assert!(events.iter().any(|e| matches!(
        e,
        BackendEvent::MessageUpserted(m)
            if m.chat_id == ana
                && m.id == MessageId::new("ANA-STAR")
                && m.reply_to.as_ref().is_some_and(|q| q.preview == "This message was deleted")
    )));
    assert!(events.iter().any(|e| matches!(
        e,
        BackendEvent::MessageUpserted(m)
            if m.chat_id == bob
                && m.id == MessageId::new("BOB-Q-CLEAR")
                && m.reply_to.as_ref().is_some_and(|q| q.preview == "This message was deleted")
    )));

    let carol = ChatId::new(CAROL);
    store.upsert_chat(&core.blank_chat(&carol)).unwrap();
    store
        .upsert_message(&sample_msg(
            &carol,
            "CAROL-GONE",
            CAROL,
            ts,
            false,
            MessageKind::Text("bye".into()),
        ))
        .unwrap();
    let mut cross_del = sample_msg(
        &bob,
        "BOB-Q-CAROL",
        BOB,
        ts + 5,
        false,
        MessageKind::Text("quoting deleted chat".into()),
    );
    cross_del.reply_to = Some(quoted_msg(&carol, "CAROL-GONE", "bye"));
    store.upsert_message(&cross_del).unwrap();

    let _ = drain(&app);
    ingest::remove_chat(&core, &carol, ts, false, true);
    let del_events = drain(&app);

    assert!(store.get_chat(&carol).unwrap().is_none());
    let cross_del_after = store
        .get_message(&bob, &MessageId::new("BOB-Q-CAROL"))
        .unwrap()
        .unwrap();
    assert_eq!(
        cross_del_after.reply_to.as_ref().map(|q| q.preview.as_str()),
        Some("This message was deleted")
    );
    assert!(del_events.iter().any(|e| matches!(
        e,
        BackendEvent::ChatRemoved(c) if c == &carol
    )));
    assert!(del_events.iter().any(|e| matches!(
        e,
        BackendEvent::CommentCountsUpdated { chat, counts }
            if chat == &carol && counts.is_empty()
    )));
    assert!(del_events.iter().any(|e| matches!(
        e,
        BackendEvent::MessageUpserted(m)
            if m.chat_id == bob
                && m.id == MessageId::new("BOB-Q-CAROL")
                && m.reply_to.as_ref().is_some_and(|q| q.preview == "This message was deleted")
    )));
    assert!(!del_events.iter().any(|e| matches!(
        e,
        BackendEvent::MessageUpserted(m) if m.chat_id == carol
    )));
}

#[test]
fn neon_h2_server_ack_and_receipts_strip_raw_proto_quote_keeping_body() {
    let (_dir, store, core, _app) = sqlite_core();
    let chat = ChatId::new(ANA);
    let ts = now() - 60;
    store.upsert_chat(&core.blank_chat(&chat)).unwrap();

    let mut ack_msg = sample_msg(&chat, "M-ACK-QUOTE", OWN_PN, ts, true, MessageKind::Text("ack reply".into()));
    ack_msg.receipt = ReceiptState::Pending;
    let ack_raw = raw_reply_proto("ack reply", "secret ack quote").encode_to_vec();
    store.save_message_with_chat(&ack_msg, Some(&ack_raw), &core.blank_chat(&chat)).unwrap();
    ingest::server_ack(
        &core,
        &ServerAck::builder().id("M-ACK-QUOTE".into()).class("message".into()).from(jid::parse(ANA).unwrap()).build(),
    );
    let ack_bytes = store.get_raw_message(&chat, &MessageId::new("M-ACK-QUOTE")).unwrap().unwrap();
    let ack_decoded = whatsapp_rust::waproto::codec::message_decode(&ack_bytes).unwrap();
    let ack_ext = ack_decoded.extended_text_message.as_option().unwrap();
    assert_eq!(ack_ext.text.as_deref(), Some("ack reply"));
    assert!(ack_ext.context_info.as_option().and_then(|c| c.quoted_message.as_option()).is_none());

    let mut del_msg = sample_msg(&chat, "M-DEL-QUOTE", OWN_PN, ts + 1, true, MessageKind::Text("delivered reply".into()));
    del_msg.receipt = ReceiptState::Sent;
    let del_raw = raw_reply_proto("delivered reply", "secret delivered quote").encode_to_vec();
    store.save_message_with_chat(&del_msg, Some(&del_raw), &core.blank_chat(&chat)).unwrap();
    core.receipts(&chat, &[MessageId::new("M-DEL-QUOTE")], ReceiptState::Delivered);
    let del_bytes = store.get_raw_message(&chat, &MessageId::new("M-DEL-QUOTE")).unwrap().unwrap();
    let del_decoded = whatsapp_rust::waproto::codec::message_decode(&del_bytes).unwrap();
    let del_ext = del_decoded.extended_text_message.as_option().unwrap();
    assert_eq!(del_ext.text.as_deref(), Some("delivered reply"));
    assert!(del_ext.context_info.as_option().and_then(|c| c.quoted_message.as_option()).is_none());

    let incoming_msg = sample_msg(&chat, "M-IN-QUOTE", ANA, ts + 2, false, MessageKind::Text("incoming reply".into()));
    let incoming_raw = raw_reply_proto("incoming reply", "incoming quote").encode_to_vec();
    store.save_message_with_chat(&incoming_msg, Some(&incoming_raw), &core.blank_chat(&chat)).unwrap();
    core.receipts(&chat, &[MessageId::new("M-IN-QUOTE")], ReceiptState::Delivered);
    let in_bytes = store.get_raw_message(&chat, &MessageId::new("M-IN-QUOTE")).unwrap().unwrap();
    let in_decoded = whatsapp_rust::waproto::codec::message_decode(&in_bytes).unwrap();
    assert!(in_decoded.extended_text_message.as_option().and_then(|e| e.context_info.as_option()).and_then(|c| c.quoted_message.as_option()).is_some());

    let mut vo_msg = sample_msg(&chat, "M-VO-ACK", OWN_PN, ts + 3, true, MessageKind::Text("vo secret".into()));
    vo_msg.view_once = true;
    vo_msg.receipt = ReceiptState::Pending;
    let vo_raw = raw_reply_proto("vo secret", "vo quoted").encode_to_vec();
    store.save_message_with_chat(&vo_msg, Some(&vo_raw), &core.blank_chat(&chat)).unwrap();
    ingest::server_ack(
        &core,
        &ServerAck::builder().id("M-VO-ACK".into()).class("message".into()).from(jid::parse(ANA).unwrap()).build(),
    );
    assert!(store.get_raw_message(&chat, &MessageId::new("M-VO-ACK")).unwrap().is_none());
}

#[test]
fn opus_l3_unkeep_rollback_emits_message_upserted_with_kept_true() {
    let (_dir, store, core, app) = sqlite_core();
    let chat = ChatId::new(ANA);
    let target = MessageId::new("M-KEEP-1");
    store.upsert_chat(&core.blank_chat(&chat)).unwrap();
    let mut msg = sample_msg(
        &chat,
        "M-KEEP-1",
        ANA,
        now() - 60,
        false,
        MessageKind::Text("kept note".into()),
    );
    msg.kept = true;
    store.upsert_message(&msg).unwrap();

    let _ = drain(&app);
    ingest::rollback_action(
        &core,
        PendingAction::Keep {
            chat: chat.clone(),
            target: target.clone(),
            previous_kept: true,
            target_kept: false,
        },
        "403",
    );
    let events = drain(&app);

    let stored = store.get_message(&chat, &target).unwrap().unwrap();
    assert!(stored.kept);
    assert!(events.iter().any(|e| matches!(
        e,
        BackendEvent::MessageUpserted(m)
            if m.chat_id == chat && m.id == target && m.kept
    )));
    assert!(events.iter().any(|e| matches!(e, BackendEvent::Error { .. })));
}

#[test]
fn neon_m3_scheduled_envelope_persists_and_propagates_stanza_ephemeral_expiration() {
    let (_dir, store, core, _app) = sqlite_core();
    let chat = ChatId::new(ANA);
    let current = now();
    let (proto, key) = sealed_hey("rk-r16-m3", [9u8; 32]);
    assert_eq!(ingest::ephemeral_expiration_of(&proto), 0);

    let env_inbound = inbound_builder(
        "SCHED-M3-1",
        ANA,
        ANA,
        false,
        current,
        false,
        None,
        Some(86_400),
        None,
        proto,
    );
    ingest::message(&core, &env_inbound, true);

    let saved_env = store
        .get_incoming_scheduled_envelope_for_chat(&chat, "rk-r16-m3")
        .unwrap()
        .unwrap();
    assert_eq!(saved_env.ephemeral_expiration, 86_400);

    let revealed = ScheduledMessageRevealed::builder()
        .reveal_key_id("rk-r16-m3".into())
        .reveal_key(key)
        .chat(jid::parse(ANA).unwrap())
        .scheduled_at((current + 60) as u64)
        .build();
    ingest::scheduled_revealed(&core, &revealed);

    let msg = store
        .get_message(&chat, &MessageId::new("SCHED-M3-1"))
        .unwrap()
        .unwrap();
    assert_eq!(msg.kind, MessageKind::Text("hey".into()));
    assert_eq!(msg.ephemeral_expiration, 86_400);
}

#[test]
fn neon_m4_cross_chat_quote_to_locked_chat_returns_uniform_placeholder() {
    let (_dir, store, core, _app) = sqlite_core();
    let locked_chat = ChatId::new(ANA);
    let unlocked_chat = ChatId::new(BOB);
    let server_now = now();
    core.observe_authoritative_server_timestamp(server_now);

    let mut locked_summary = core.blank_chat(&locked_chat);
    locked_summary.locked = true;
    store.upsert_chat(&locked_summary).unwrap();
    store.upsert_chat(&core.blank_chat(&unlocked_chat)).unwrap();

    let normal = sample_msg(&locked_chat, "L-NORMAL", ANA, server_now - 30, false, MessageKind::Text("secret normal".into()));
    store.upsert_message(&normal).unwrap();
    let mut deleted = sample_msg(&locked_chat, "L-DELETED", ANA, server_now - 29, false, MessageKind::Text("secret deleted".into()));
    deleted.deleted = true;
    store.upsert_message(&deleted).unwrap();
    let mut view_once = sample_msg(&locked_chat, "L-VO", ANA, server_now - 28, false, MessageKind::Text("secret vo".into()));
    view_once.view_once = true;
    store.upsert_message(&view_once).unwrap();
    let mut expired = sample_msg(&locked_chat, "L-EXPIRED", ANA, server_now - 200, false, MessageKind::Text("secret expired".into()));
    expired.ephemeral_expiration = 60;
    expired.ephemeral_start = server_now - 200;
    store.upsert_message(&expired).unwrap();

    for target_id in ["L-NORMAL", "L-DELETED", "L-VO", "L-EXPIRED", "L-MISSING"] {
        let mut ctx = wa::ContextInfo::default();
        ctx.stanza_id = Some(target_id.into());
        ctx.remote_jid = Some(ANA.into());
        ctx.participant = Some(ANA.into());
        ctx.quoted_message = MessageField::some(wa::Message::text("leaked wire preview"));
        let mut ext = wa::message::ExtendedTextMessage::default();
        ext.text = Some("reply".into());
        ext.context_info = MessageField::some(ctx);
        let mut msg = wa::Message::default();
        msg.extended_text_message = MessageField::some(ext);

        let quoted = ingest::quoted(&core, &unlocked_chat, &msg).unwrap();
        assert_eq!(quoted.message_id, MessageId::new(target_id));
        assert_eq!(quoted.sender_name, "");
        assert!(!quoted.from_me);
        assert_eq!(quoted.preview, "Message from a locked chat");
        assert!(quoted.thumbnail_path.is_none());
        assert_eq!(quoted.remote_jid, Some(locked_chat.clone()));
    }
}

#[test]
fn neon_m1_ingest_comment_at_preserves_stanza_ephemeral_and_enforces_guards() {
    let (_dir, store, core, _app) = sqlite_core();
    let chat = ChatId::new(GROUP);
    let server_now = now();
    core.observe_authoritative_server_timestamp(server_now);
    store.upsert_chat(&core.blank_chat(&chat)).unwrap();
    store
        .upsert_message(&sample_msg(
            &chat,
            "PARENT-1",
            ANA,
            server_now - 500,
            false,
            MessageKind::Text("root".into()),
        ))
        .unwrap();

    let live_eph = inbound_builder(
        "C-LIVE-EPH",
        GROUP,
        ANA,
        false,
        server_now - 10,
        false,
        None,
        Some(3600),
        Some("PARENT-1"),
        wa::Message::text("ephemeral comment"),
    );
    ingest::message(&core, &live_eph, true);
    let saved = store
        .get_community_comment(&chat, &MessageId::new("C-LIVE-EPH"))
        .unwrap()
        .unwrap();
    assert_eq!(saved.ephemeral_expiration, 3600);
    assert_eq!(saved.ephemeral_start, server_now - 10);

    let mut tomb_msg = sample_msg(
        &chat,
        "C-TOMB",
        ANA,
        server_now - 200,
        false,
        MessageKind::Text("gone".into()),
    );
    tomb_msg.ephemeral_expiration = 60;
    tomb_msg.ephemeral_start = server_now - 200;
    store.upsert_message(&tomb_msg).unwrap();
    let (deleted, _) = store
        .delete_expired_message_collecting_quotes(
            &chat,
            &MessageId::new("C-TOMB"),
            &[],
            server_now,
        )
        .unwrap();
    assert!(deleted);

    let tomb_comment = inbound_builder(
        "C-TOMB",
        GROUP,
        ANA,
        false,
        server_now - 10,
        false,
        None,
        Some(3600),
        Some("PARENT-1"),
        wa::Message::text("resurrected"),
    );
    ingest::message(&core, &tomb_comment, true);
    assert!(
        store
            .get_community_comment(&chat, &MessageId::new("C-TOMB"))
            .unwrap()
            .is_none()
    );

    let expired_comment = inbound_builder(
        "C-EXP",
        GROUP,
        ANA,
        false,
        server_now - 120,
        false,
        None,
        Some(60),
        Some("PARENT-1"),
        wa::Message::text("already expired"),
    );
    ingest::message(&core, &expired_comment, true);
    assert!(
        store
            .get_community_comment(&chat, &MessageId::new("C-EXP"))
            .unwrap()
            .is_none()
    );

    let cutoff = server_now - 30;
    store.set_chat_cleared_before(&chat, cutoff).unwrap();
    for (id, ts, is_offline, req_id) in [
        ("C-CUT-OLD", cutoff - 1, false, None),
        ("C-CUT-OFF-EQ", cutoff, true, None),
        ("C-CUT-REC-EQ", cutoff, false, Some("req-c1")),
    ] {
        let inbound = inbound_builder(
            id,
            GROUP,
            ANA,
            false,
            ts,
            is_offline,
            req_id,
            None,
            Some("PARENT-1"),
            wa::Message::text("blocked"),
        );
        ingest::message(&core, &inbound, true);
        assert!(
            store
                .get_community_comment(&chat, &MessageId::new(id))
                .unwrap()
                .is_none()
        );
    }

    let cutoff_live = inbound_builder(
        "C-CUT-LIVE-EQ",
        GROUP,
        ANA,
        false,
        cutoff,
        false,
        None,
        None,
        Some("PARENT-1"),
        wa::Message::text("allowed"),
    );
    ingest::message(&core, &cutoff_live, true);
    assert!(
        store
            .get_community_comment(&chat, &MessageId::new("C-CUT-LIVE-EQ"))
            .unwrap()
            .is_some()
    );
}
