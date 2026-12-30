use crate::bridge::{self, AppBridge, BackendEvent};
use crate::domain::*;
use crate::media::test_dir::TestDir;
use crate::storage::{ChatStore, SqliteChatStore};
use crate::whatsapp::core::{Core, PendingAction, now};
use crate::whatsapp::test_support::*;
use crate::whatsapp::{ingest, jid, notifications};
use std::path::PathBuf;
use std::sync::Arc;
use whatsapp_rust::Timestamp;
use whatsapp_rust::types::events::{InboundMessage, ServerAck};
use whatsapp_rust::types::message::{EditAttribute, MessageInfo, MessageSource};

fn sqlite_core() -> (TestDir, Arc<SqliteChatStore>, Arc<Core>, AppBridge) {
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

fn drain(app: &AppBridge) -> Vec<BackendEvent> {
    let mut out = Vec::new();
    app.drain_events(&mut out);
    out
}

#[allow(clippy::too_many_arguments)]
fn inbound(
    id: &str,
    chat: &str,
    sender: &str,
    from_me: bool,
    ts: i64,
    edit_attr: EditAttribute,
    push_name: &str,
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
        push_name: push_name.into(),
        timestamp: Timestamp::from_secs(ts).unwrap(),
        edit: edit_attr,
        ..Default::default()
    };
    let builder = InboundMessage::builder()
        .info(Arc::new(info))
        .message(Arc::new(message));
    if let Some(parent_id) = comment_target {
        let mut parent_key = wa::MessageKey::default();
        parent_key.id = Some(parent_id.into());
        builder.comment_target(Box::new(parent_key)).build()
    } else {
        builder.build()
    }
}

fn sample_msg(chat: &ChatId, id: &str, ts: i64, outgoing: bool) -> MessageItem {
    MessageItem {
        id: MessageId::new(id),
        chat_id: chat.clone(),
        sender_id: UserId::new(if outgoing { "15559999999@s.whatsapp.net" } else { ANA }),
        sender_name: if outgoing { "You".into() } else { "Ana".into() },
        outgoing,
        timestamp: ts,
        seq: 0,
        kind: MessageKind::Text("secret body".into()),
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

#[test]
fn m6_reaction_payload_hides_expired_deleted_and_view_once_captions() {
    let (_dir, store, core, app) = sqlite_core();
    let chat_id = ChatId::new(ANA);
    let summary = core.blank_chat(&chat_id);
    store.upsert_chat(&summary).unwrap();
    let current = now();

    let mut expired = sample_msg(&chat_id, "EXP-RX", current - 120, true);
    expired.ephemeral_expiration = 60;
    expired.ephemeral_start = current - 120;
    assert!(
        notifications::reaction_payload(&core, &summary, &expired, "Ana", "👍", current).is_none()
    );

    let mut deleted = sample_msg(&chat_id, "DEL-RX", current - 10, true);
    deleted.deleted = true;
    assert!(
        notifications::reaction_payload(&core, &summary, &deleted, "Ana", "👍", current).is_none()
    );

    let mut vo = sample_msg(&chat_id, "VO-RX", current - 10, true);
    vo.view_once = true;
    vo.kind = MessageKind::Image {
        media: MediaMeta {
            mime_type: "image/jpeg".into(),
            status: MediaStatus::Ready,
            ..MediaMeta::default()
        },
        caption: Some("TOP SECRET CAPTION".into()),
    };
    let payload =
        notifications::reaction_payload(&core, &summary, &vo, "Ana", "❤️", current).unwrap();
    assert!(!payload.body.contains("TOP SECRET CAPTION"));
    assert!(payload.body.contains("Photo"));

    store.upsert_message(&expired).unwrap();
    core.observe_authoritative_server_timestamp(current);
    drain(&app);
    let rx = inbound(
        "RX-ON-EXP",
        ANA,
        ANA,
        false,
        current,
        EditAttribute::Empty,
        "Ana",
        None,
        reaction("EXP-RX", "🔥"),
    );
    ingest::message(&core, &rx, true);
    assert!(
        !drain(&app)
            .iter()
            .any(|event| matches!(event, BackendEvent::Notify(_)))
    );
}

#[test]
fn m9_server_ack_nack_rolls_back_pin_and_keep_and_disconnect_reports_error() {
    let (_dir, store, core, app) = sqlite_core();
    let chat = ChatId::new(ANA);
    let current = now();
    let mut summary = core.blank_chat(&chat);
    let original_pin = ChatPin {
        message_id: MessageId::new("P-ORIG"),
        pinned_at: current - 100,
        pinned_until: Some(current + 500),
    };
    summary.pinned_messages = vec![original_pin.clone()];
    summary.sync_legacy_pin();
    store.upsert_chat(&summary).unwrap();

    let mut msg = sample_msg(&chat, "M-PIN-KEEP", current, true);
    msg.ephemeral_expiration = 86_400;
    msg.kept = true;
    store.upsert_message(&msg).unwrap();
    drain(&app);

    core.pin_chat_message(&chat, &msg.id, 86_400, current);
    assert_eq!(core.get_chat(&chat).unwrap().pinned_messages.len(), 2);
    assert!(
        core.take_nack_or_register(
            "ST-PIN-NACK".into(),
            PendingAction::PinChange {
                chat: chat.clone(),
                previous_pins: vec![original_pin.clone()],
                previous_legacy_id: Some(MessageId::new("P-ORIG")),
                previous_legacy_until: Some(current + 500),
                label: "pin",
            },
        )
        .is_none()
    );
    ingest::server_ack(
        &core,
        &ServerAck::builder()
            .id("ST-PIN-NACK".into())
            .class("message".into())
            .error("479".into())
            .build(),
    );
    let restored_chat = core.get_chat(&chat).unwrap();
    assert_eq!(restored_chat.pinned_messages, vec![original_pin.clone()]);
    assert_eq!(restored_chat.pinned_message_id, Some(MessageId::new("P-ORIG")));
    assert_eq!(restored_chat.pinned_until, Some(current + 500));

    core.unpin_chat_message(&chat, &MessageId::new("P-ORIG"));
    assert!(core.get_chat(&chat).unwrap().pinned_messages.is_empty());
    assert!(
        core.take_nack_or_register(
            "ST-UNPIN-NACK".into(),
            PendingAction::PinChange {
                chat: chat.clone(),
                previous_pins: vec![original_pin.clone()],
                previous_legacy_id: Some(MessageId::new("P-ORIG")),
                previous_legacy_until: Some(current + 500),
                label: "unpin",
            },
        )
        .is_none()
    );
    ingest::server_ack(
        &core,
        &ServerAck::builder()
            .id("ST-UNPIN-NACK".into())
            .class("message".into())
            .error("500".into())
            .build(),
    );
    assert_eq!(core.get_chat(&chat).unwrap().pinned_messages, vec![original_pin]);

    assert!(
        core.take_nack_or_register(
            "ST-KEEP-NACK".into(),
            PendingAction::Keep {
                chat: chat.clone(),
                target: msg.id.clone(),
                previous_kept: false,
                target_kept: true,
            },
        )
        .is_none()
    );
    ingest::server_ack(
        &core,
        &ServerAck::builder()
            .id("ST-KEEP-NACK".into())
            .class("message".into())
            .error("403".into())
            .build(),
    );
    assert!(!store.get_message(&chat, &msg.id).unwrap().unwrap().kept);

    let events = drain(&app);
    assert!(events.iter().any(|e| matches!(e, BackendEvent::ChatUpserted(_))));
    assert!(events.iter().any(|e| matches!(
        e,
        BackendEvent::MessageUpserted(m) if m.id == msg.id && !m.kept
    )));
    assert!(events.iter().filter(|e| matches!(e, BackendEvent::Error { .. })).count() >= 3);

    assert!(
        core.take_nack_or_register(
            "DC-PIN".into(),
            PendingAction::PinChange {
                chat: chat.clone(),
                previous_pins: Vec::new(),
                previous_legacy_id: None,
                previous_legacy_until: None,
                label: "pin",
            },
        )
        .is_none()
    );
    store.set_message_kept(&chat, &msg.id, true).unwrap();
    assert!(
        core.take_nack_or_register(
            "DC-KEEP".into(),
            PendingAction::Keep {
                chat: chat.clone(),
                target: msg.id.clone(),
                previous_kept: true,
                target_kept: false,
            },
        )
        .is_none()
    );
    ingest::fail_pending_actions_on_disconnect(&core);
    let dc_events = drain(&app);
    assert!(core.get_chat(&chat).unwrap().pinned_messages.is_empty());
    assert!(store.get_message(&chat, &msg.id).unwrap().unwrap().kept);
    assert!(dc_events.iter().any(|e| matches!(
        e,
        BackendEvent::Error { message, .. } if message.contains("pin")
    )));
    assert!(dc_events.iter().any(|e| matches!(
        e,
        BackendEvent::Error { message, .. } if message.contains("unkeep")
    )));
}

#[test]
fn l2_inbound_keep_changed_rejects_deleted_view_once_and_non_ephemeral() {
    let (_dir, store, core, _app) = sqlite_core();
    let chat = ChatId::new(ANA);
    let author = ingest::Author {
        id: ANA.into(),
        from_me: false,
    };

    let current = now();
    let mut plain = sample_msg(&chat, "K-PLAIN", current, false);
    plain.ephemeral_expiration = 0;
    store.upsert_message(&plain).unwrap();
    ingest::keep_changed(&core, &chat, &plain.id, true, false, &author);
    assert!(!store.get_message(&chat, &plain.id).unwrap().unwrap().kept);

    let mut vo = sample_msg(&chat, "K-VO", current, false);
    vo.ephemeral_expiration = 86_400;
    vo.view_once = true;
    store.upsert_message(&vo).unwrap();
    ingest::keep_changed(&core, &chat, &vo.id, true, false, &author);
    assert!(!store.get_message(&chat, &vo.id).unwrap().unwrap().kept);

    let mut del = sample_msg(&chat, "K-DEL", current, false);
    del.ephemeral_expiration = 86_400;
    del.deleted = true;
    store.upsert_message(&del).unwrap();
    ingest::keep_changed(&core, &chat, &del.id, true, false, &author);
    assert!(!store.get_message(&chat, &del.id).unwrap().unwrap().kept);

    let mut eph = sample_msg(&chat, "K-EPH", current, false);
    eph.ephemeral_expiration = 86_400;
    store.upsert_message(&eph).unwrap();
    ingest::keep_changed(&core, &chat, &eph.id, true, false, &author);
    assert!(store.get_message(&chat, &eph.id).unwrap().unwrap().kept);
    ingest::keep_changed(&core, &chat, &eph.id, false, false, &author);
    assert!(!store.get_message(&chat, &eph.id).unwrap().unwrap().kept);

    let mut legacy_kept = sample_msg(&chat, "K-UNDO", current, false);
    legacy_kept.ephemeral_expiration = 0;
    legacy_kept.kept = true;
    store.upsert_message(&legacy_kept).unwrap();
    ingest::keep_changed(&core, &chat, &legacy_kept.id, false, false, &author);
    assert!(!store.get_message(&chat, &legacy_kept.id).unwrap().unwrap().kept);
}

#[test]
fn l1_inbound_revoke_reemits_redacted_quoting_messages() {
    let (_dir, store, core, app) = sqlite_core();
    let chat = ChatId::new(ANA);
    let other = ChatId::new(BOB);
    store.upsert_chat(&core.blank_chat(&chat)).unwrap();
    store.upsert_chat(&core.blank_chat(&other)).unwrap();

    let target = sample_msg(&chat, "REV-IN-1", 100, false);
    store.upsert_message(&target).unwrap();

    let mut same_q = sample_msg(&chat, "Q-IN-SAME", 110, true);
    same_q.reply_to = Some(QuotedMessage {
        message_id: target.id.clone(),
        sender_name: "Ana".into(),
        preview: "sensitive".into(),
        thumbnail_path: Some(PathBuf::from("/tmp/in.jpg")),
        remote_jid: None,
        from_me: false,
    });
    store.upsert_message(&same_q).unwrap();

    let mut cross_q = sample_msg(&other, "Q-IN-CROSS", 120, false);
    cross_q.reply_to = Some(QuotedMessage {
        message_id: target.id.clone(),
        sender_name: "Ana".into(),
        preview: "sensitive cross".into(),
        thumbnail_path: Some(PathBuf::from("/tmp/in-cross.jpg")),
        remote_jid: Some(chat.clone()),
        from_me: false,
    });
    store.upsert_message(&cross_q).unwrap();
    drain(&app);

    let author = ingest::Author {
        id: ANA.into(),
        from_me: false,
    };
    ingest::revoke(&core, &chat, &target.id, &author, false, 130);

    let events = drain(&app);
    assert!(events.iter().any(|e| matches!(
        e,
        BackendEvent::MessageUpserted(m)
            if m.chat_id == chat
                && m.id == MessageId::new("Q-IN-SAME")
                && m.reply_to.as_ref().is_some_and(|r| {
                    r.preview == "This message was deleted" && r.thumbnail_path.is_none()
                })
    )));
    assert!(events.iter().any(|e| matches!(
        e,
        BackendEvent::MessageUpserted(m)
            if m.chat_id == other
                && m.id == MessageId::new("Q-IN-CROSS")
                && m.reply_to.as_ref().is_some_and(|r| {
                    r.preview == "This message was deleted" && r.thumbnail_path.is_none()
                })
    )));
}

#[test]
fn l1_fenced_epoch_drops_inbound_community_comments() {
    let (_dir, store, core, app) = sqlite_core();
    drain(&app);
    let chat = ChatId::new(GROUP);
    let stale_epoch = core.wipe_epoch();
    core.advance_wipe_epoch();

    let comment = inbound(
        "C-FENCED-1",
        GROUP,
        BOB,
        false,
        1_700_000_010,
        EditAttribute::Empty,
        "Bob",
        Some("POST-1"),
        wa::Message::text("should be fenced"),
    );
    ingest::message_with_mode_at(&core, &comment, ingest::IngestMode::Live, stale_epoch);
    assert!(
        store
            .get_community_comment(&chat, &MessageId::new("C-FENCED-1"))
            .unwrap()
            .is_none()
    );
    assert!(drain(&app).is_empty());

    let author = ingest::Author {
        id: BOB.into(),
        from_me: false,
    };
    ingest::ingest_comment_at(&core, &comment, &chat, &author, "POST-1", 1_700_000_010, stale_epoch);
    assert!(
        store
            .get_community_comment(&chat, &MessageId::new("C-FENCED-1"))
            .unwrap()
            .is_none()
    );
    assert!(drain(&app).is_empty());
}

#[test]
fn l3_community_comment_edits_enforce_auth_window_and_replay_out_of_order() {
    let (_dir, store, core, app) = sqlite_core();
    let chat = ChatId::new(GROUP);
    let parent = MessageId::new("POST-ED");
    let base_ts = 1_700_000_000;

    let early_edit = inbound(
        "ED-EARLY",
        GROUP,
        BOB,
        false,
        base_ts + 30,
        EditAttribute::Empty,
        "Bob",
        None,
        edit("C-OOO-ED", "edited before arrival"),
    );
    ingest::message(&core, &early_edit, true);
    assert_eq!(
        store
            .list_pending_mutations(&chat, &MessageId::new("C-OOO-ED"))
            .unwrap()
            .len(),
        1
    );

    let arriving = inbound(
        "C-OOO-ED",
        GROUP,
        BOB,
        false,
        base_ts + 10,
        EditAttribute::Empty,
        "Bob",
        Some("POST-ED"),
        wa::Message::text("initial"),
    );
    ingest::message(&core, &arriving, true);
    assert_eq!(
        store
            .get_community_comment(&chat, &MessageId::new("C-OOO-ED"))
            .unwrap()
            .unwrap()
            .text,
        "edited before arrival"
    );
    assert!(
        store
            .list_pending_mutations(&chat, &MessageId::new("C-OOO-ED"))
            .unwrap()
            .is_empty()
    );
    drain(&app);

    let unauth_edit = inbound(
        "ED-UNAUTH",
        GROUP,
        ANA,
        false,
        base_ts + 40,
        EditAttribute::Empty,
        "Ana",
        None,
        edit("C-OOO-ED", "spoofed"),
    );
    ingest::message(&core, &unauth_edit, true);
    assert_eq!(
        store
            .get_community_comment(&chat, &MessageId::new("C-OOO-ED"))
            .unwrap()
            .unwrap()
            .text,
        "edited before arrival"
    );

    let late_edit = inbound(
        "ED-LATE",
        GROUP,
        BOB,
        false,
        base_ts + 10 + 1_200,
        EditAttribute::Empty,
        "Bob",
        None,
        edit("C-OOO-ED", "too late"),
    );
    ingest::message(&core, &late_edit, true);
    assert_eq!(
        store
            .get_community_comment(&chat, &MessageId::new("C-OOO-ED"))
            .unwrap()
            .unwrap()
            .text,
        "edited before arrival"
    );

    let valid_edit = inbound(
        "ED-OK",
        GROUP,
        BOB,
        false,
        base_ts + 100,
        EditAttribute::Empty,
        "Bob",
        None,
        edit("C-OOO-ED", "updated live"),
    );
    ingest::message(&core, &valid_edit, true);
    assert_eq!(
        store
            .get_community_comment(&chat, &MessageId::new("C-OOO-ED"))
            .unwrap()
            .unwrap()
            .text,
        "updated live"
    );
    let events = drain(&app);
    assert!(events.iter().any(|ev| matches!(
        ev,
        BackendEvent::MessageCommentsLoaded {
            chat: ev_chat,
            parent_message_id,
            comments,
        } if ev_chat == &chat
            && parent_message_id == &parent
            && comments.len() == 1
            && comments[0].text == "updated live"
    )));
    assert!(events.iter().any(|ev| matches!(
        ev,
        BackendEvent::CommentCountsUpdated { chat: ev_chat, counts }
            if ev_chat == &chat && counts == &vec![(parent.clone(), 1)]
    )));
}
