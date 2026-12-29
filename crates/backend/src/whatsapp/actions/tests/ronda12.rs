use super::*;
use crate::bridge;
use crate::domain::{
    ChatKind, ChatPin, ChatSummary, MessageId, MessageItem, MessageKind, PollOption, QuotedMessage,
    ReceiptState, STATUS_TTL_SECS, StatusContent, StatusItem, UserId,
};
use crate::media::test_dir::TestDir;
use crate::storage::{ChatStore, SqliteChatStore};
use crate::whatsapp::convert::Content;
use crate::whatsapp::test_support::*;
use sha2::{Digest, Sha256};
use std::path::PathBuf;
use std::sync::Arc;

fn sqlite_rig() -> (TestDir, Arc<Core>, Arc<SqliteChatStore>, bridge::AppBridge) {
    let dir = TestDir::new();
    let store = Arc::new(SqliteChatStore::open_in_memory().unwrap());
    let (app, worker) = bridge::channel(None);
    let core = Arc::new(Core::new(
        store.clone(),
        worker.sink(),
        dir.path().join("cache"),
    ));
    core.set_own(jid::parse("15559999999@s.whatsapp.net").as_ref(), None);
    (dir, core, store, app)
}

fn sample_chat(chat: &ChatId, ephemeral_expiration: u32) -> ChatSummary {
    ChatSummary {
        id: chat.clone(),
        kind: ChatKind::Direct,
        title: "Ana".into(),
        avatar_path: None,
        initials: "A".into(),
        last_message_preview: String::new(),
        last_mentions: Vec::new(),
        last_sender: None,
        last_media: None,
        last_message_ts: 0,
        last_message_outgoing: false,
        last_receipt: None,
        unread_count: 0,
        pinned: false,
        muted_until: None,
        archived: false,
        typing_users: Vec::new(),
        ephemeral_expiration,
        pinned_message_id: None,
        pinned_until: None,
        favorite: false,
        locked: false,
        label_ids: Vec::new(),
        notify_for: Default::default(),
        pinned_messages: Vec::new(),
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
        kind: MessageKind::Text(id.into()),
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

fn sha256_hex(input: &str) -> String {
    Sha256::digest(input.as_bytes())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

#[test]
fn h1_scheduled_and_comment_builders_apply_ephemeral_expiration() {
    let plain_sched = build_scheduled_message("hello", None, 0);
    assert_eq!(plain_sched.get_ephemeral_expiration(), None);

    let eph_sched = build_scheduled_message("secret", None, 86_400);
    assert_eq!(eph_sched.get_ephemeral_expiration(), Some(86_400));
    assert_eq!(
        eph_sched
            .extended_text_message
            .as_option()
            .and_then(|m| m.text.as_deref()),
        Some("secret")
    );

    let mut ctx = wa::ContextInfo::default();
    ctx.mentioned_jid = vec![ANA.into()];
    let with_ctx = build_scheduled_message("ping", Some(ctx), 604_800);
    assert_eq!(with_ctx.get_ephemeral_expiration(), Some(604_800));
    assert_eq!(
        with_ctx
            .extended_text_message
            .as_option()
            .and_then(|m| m.context_info.as_option())
            .map(|c| c.mentioned_jid.as_slice()),
        Some(&[ANA.to_owned()][..])
    );

    let plain_comment = build_comment_message("nice", 0);
    assert_eq!(plain_comment.get_ephemeral_expiration(), None);
    assert!(
        plain_comment
            .extended_text_message
            .as_option()
            .is_some_and(|m| m.context_info.is_unset())
    );

    let eph_comment = build_comment_message("ephemeral note", 7_776_000);
    assert_eq!(eph_comment.get_ephemeral_expiration(), Some(7_776_000));
    assert_eq!(
        eph_comment
            .extended_text_message
            .as_option()
            .and_then(|m| m.text.as_deref()),
        Some("ephemeral note")
    );
}

#[test]
fn h1_ephemeral_poll_quiz_and_event_builders_match_wire_and_classify() {
    let options = vec!["A".to_owned(), "B".to_owned(), "C".to_owned()];
    let secret = [0x42u8; 32];

    let single = build_ephemeral_poll_message("One?", &options, 1, None, secret, 86_400).unwrap();
    assert!(single.poll_creation_message_v3.is_set());
    assert!(single.poll_creation_message.is_unset());
    assert_eq!(single.get_ephemeral_expiration(), Some(86_400));
    assert_eq!(
        single
            .message_context_info
            .as_option()
            .and_then(|c| c.message_secret.as_deref()),
        Some(&secret[..])
    );
    assert_eq!(
        single
            .poll_creation_message_v3
            .as_option()
            .and_then(|p| p.poll_content_type),
        Some(wa::message::PollContentType::TEXT)
    );
    assert!(matches!(
        convert::classify(&single),
        Content::Message {
            kind: MessageKind::Poll {
                question,
                selectable_count: 1,
                is_quiz: false,
                correct_option: None,
                options: parsed_opts,
                ..
            },
            view_once: false,
        } if question == "One?"
            && parsed_opts == vec![
                PollOption { name: "A".into() },
                PollOption { name: "B".into() },
                PollOption { name: "C".into() },
            ]
    ));

    let multi = build_ephemeral_poll_message("Many?", &options, 2, None, secret, 604_800).unwrap();
    assert!(multi.poll_creation_message.is_set());
    assert!(multi.poll_creation_message_v3.is_unset());
    assert_eq!(multi.get_ephemeral_expiration(), Some(604_800));
    assert_eq!(
        multi
            .poll_creation_message
            .as_option()
            .and_then(|p| p.selectable_options_count),
        Some(2)
    );
    assert!(matches!(
        convert::classify(&multi),
        Content::Message {
            kind: MessageKind::Poll {
                selectable_count: 2,
                is_quiz: false,
                ..
            },
            ..
        }
    ));

    let quiz = build_ephemeral_poll_message("Quiz?", &options, 1, Some(1), secret, 86_400).unwrap();
    assert!(quiz.poll_creation_message_v3.is_set());
    assert_eq!(quiz.get_ephemeral_expiration(), Some(86_400));
    let quiz_proto = quiz.poll_creation_message_v3.as_option().unwrap();
    assert_eq!(quiz_proto.poll_type, Some(wa::message::PollType::QUIZ));
    let correct = quiz_proto.correct_answer.as_option().unwrap();
    assert_eq!(correct.option_name.as_deref(), Some("B"));
    assert_eq!(correct.option_hash.as_deref(), Some(sha256_hex("B").as_str()));
    assert!(matches!(
        convert::classify(&quiz),
        Content::Message {
            kind: MessageKind::Poll {
                is_quiz: true,
                correct_option: Some(ans),
                selectable_count: 1,
                ..
            },
            ..
        } if ans == "B"
    ));

    assert!(build_ephemeral_poll_message("Bad", &["A".into()], 1, None, secret, 86_400).is_err());
    assert!(
        build_ephemeral_poll_message(
            "Dup",
            &["A".into(), "A".into()],
            1,
            None,
            secret,
            86_400
        )
        .is_err()
    );
    assert!(build_ephemeral_poll_message("Bad", &options, 0, None, secret, 86_400).is_err());
    assert!(build_ephemeral_poll_message("Bad", &options, 4, None, secret, 86_400).is_err());
    assert!(build_ephemeral_poll_message("Bad", &options, 1, Some(9), secret, 86_400).is_err());

    let mut location = wa::message::LocationMessage::default();
    location.name = Some("HQ".into());
    let params = EventCreationParams::builder()
        .name("Standup".into())
        .description("Daily sync".into())
        .start_time(1_700_000_000)
        .end_time(1_700_001_800)
        .join_link("https://meet.example".into())
        .location(location)
        .extra_guests_allowed(true)
        .build();
    let event = build_ephemeral_event_message(params.clone(), secret, 86_400);
    assert_eq!(event.get_ephemeral_expiration(), Some(86_400));
    assert_eq!(
        event
            .message_context_info
            .as_option()
            .and_then(|c| c.message_secret.as_deref()),
        Some(&secret[..])
    );
    assert!(matches!(
        convert::classify(&event),
        Content::Message {
            kind: MessageKind::Event {
                name,
                description: Some(desc),
                start_time: 1_700_000_000,
                end_time: Some(1_700_001_800),
                location_name: Some(loc),
                join_link: Some(link),
                extra_guests_allowed: true,
                ..
            },
            view_once: false,
        } if name == "Standup" && desc == "Daily sync" && loc == "HQ" && link == "https://meet.example"
    ));

    let plain_event = build_ephemeral_event_message(params, secret, 0);
    assert_eq!(plain_event.get_ephemeral_expiration(), None);
}

#[test]
fn m7_list_statuses_checked_skips_pruning_before_server_clock() {
    let (_dir, core, store, _app) = sqlite_rig();
    assert!(!core.has_server_clock());
    let current = now();
    let old_ts = current - STATUS_TTL_SECS - 3_600;
    let status = StatusItem {
        id: MessageId::new("ST-R12-1"),
        author: UserId::new(ANA),
        author_name: "Ana".into(),
        wire_author: None,
        outgoing: false,
        timestamp: old_ts,
        content: StatusContent::Text {
            text: "old".into(),
            background_argb: 0xff00_0000,
            font: 0,
        },
        viewed: false,
        raw_proto: None,
        audience: None,
    };
    store.upsert_status(&status, None).unwrap();

    let since = current - STATUS_TTL_SECS;
    assert!(core.list_statuses_checked(since).unwrap().is_empty());
    assert_eq!(store.list_statuses_unpruned(0).unwrap().len(), 1);

    core.observe_authoritative_server_timestamp(current);
    assert!(core.has_server_clock());
    assert!(core.list_statuses_checked(since).unwrap().is_empty());
    assert!(store.list_statuses_unpruned(0).unwrap().is_empty());
}

#[test]
fn m9_early_nack_rolls_back_pin_and_keep_actions() {
    let (_dir, core, store, app) = sqlite_rig();
    let chat = ChatId::new(ANA);
    let current = now();
    let mut summary = sample_chat(&chat, 86_400);
    let old_pin = ChatPin {
        message_id: MessageId::new("OLD-PIN"),
        pinned_at: current - 100,
        pinned_until: Some(current + 1_000),
    };
    summary.pinned_messages = vec![old_pin.clone()];
    summary.sync_legacy_pin();
    store.upsert_chat(&summary).unwrap();
    let previous = core.get_chat(&chat);

    let msg_id = MessageId::new("M-KEEP-1");
    let mut msg = sample_msg(&chat, msg_id.as_str(), current, true);
    msg.ephemeral_expiration = 86_400;
    msg.kept = true;
    store.upsert_message(&msg).unwrap();

    core.pin_chat_message(&chat, &msg_id, 86_400, current);
    assert!(
        core.get_chat(&chat)
            .unwrap()
            .pinned_messages
            .iter()
            .any(|p| p.message_id == msg_id)
    );
    core.record_nack("EARLY-PIN", "479");
    track_pin_result(&core, &chat, "EARLY-PIN".into(), previous, "pin");
    assert_eq!(
        core.get_chat(&chat).unwrap().pinned_messages,
        vec![old_pin]
    );

    core.record_nack("EARLY-KEEP", "479");
    track_keep_result(&core, &chat, &msg_id, "EARLY-KEEP".into(), false, true);
    assert!(!store.get_message(&chat, &msg_id).unwrap().unwrap().kept);

    let mut events = Vec::new();
    app.drain_events(&mut events);
    assert!(events.iter().any(|e| matches!(
        e,
        BackendEvent::Error { chat: Some(c), message }
            if c == &chat && message.contains("pin")
    )));
    assert!(events.iter().any(|e| matches!(
        e,
        BackendEvent::Error { chat: Some(c), message }
            if c == &chat && message.contains("keep")
    )));
}

#[test]
fn l1_confirmed_revoke_reemits_redacted_quoting_messages() {
    let (_dir, core, store, app) = sqlite_rig();
    let chat = ChatId::new(ANA);
    let other = ChatId::new(BOB);
    store.upsert_chat(&sample_chat(&chat, 0)).unwrap();
    store.upsert_chat(&sample_chat(&other, 0)).unwrap();

    let target_id = MessageId::new("REV-TARGET");
    store
        .upsert_message(&sample_msg(&chat, target_id.as_str(), 100, true))
        .unwrap();

    let mut quoter = sample_msg(&chat, "Q-SAME", 110, false);
    quoter.reply_to = Some(QuotedMessage {
        message_id: target_id.clone(),
        sender_name: "You".into(),
        preview: "secret".into(),
        thumbnail_path: Some(PathBuf::from("/tmp/thumb.jpg")),
        remote_jid: None,
        from_me: true,
    });
    store.upsert_message(&quoter).unwrap();

    let mut cross = sample_msg(&other, "Q-CROSS", 120, false);
    cross.reply_to = Some(QuotedMessage {
        message_id: target_id.clone(),
        sender_name: "You".into(),
        preview: "cross secret".into(),
        thumbnail_path: Some(PathBuf::from("/tmp/cross.jpg")),
        remote_jid: Some(chat.clone()),
        from_me: true,
    });
    store.upsert_message(&cross).unwrap();

    commit_confirmed_action(
        &core,
        PendingAction::Revoke {
            chat: chat.clone(),
            id: target_id,
        },
    );

    let mut events = Vec::new();
    app.drain_events(&mut events);
    assert!(events.iter().any(|e| matches!(
        e,
        BackendEvent::MessageUpserted(m)
            if m.chat_id == chat
                && m.id == MessageId::new("Q-SAME")
                && m.reply_to.as_ref().is_some_and(|r| {
                    r.preview == "This message was deleted" && r.thumbnail_path.is_none()
                })
    )));
    assert!(events.iter().any(|e| matches!(
        e,
        BackendEvent::MessageUpserted(m)
            if m.chat_id == other
                && m.id == MessageId::new("Q-CROSS")
                && m.reply_to.as_ref().is_some_and(|r| {
                    r.preview == "This message was deleted" && r.thumbnail_path.is_none()
                })
    )));
}
