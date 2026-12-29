use crate::bridge::{self, AppBridge, BackendEvent};
use crate::domain::*;
use crate::media::test_dir::TestDir;
use crate::storage::{ChatStore, SqliteChatStore};
use crate::whatsapp::core::{Core, PendingAction, now};
use crate::whatsapp::test_support::*;
use crate::whatsapp::{actions, ingest, jid};
use std::sync::Arc;
use whatsapp_rust::Timestamp;
use whatsapp_rust::types::events::{InboundMessage, ScheduledMessageRevealed, ServerAck};
use whatsapp_rust::types::message::{EditAttribute, MessageInfo, MessageSource};
use whatsapp_rust::wacore::event::encrypt_event_response_with_secret;
use whatsapp_rust::wacore::poll::{compute_option_hash, encrypt_poll_vote_with_secret};
use whatsapp_rust::wacore::scheduled::ScheduledRevealKey;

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

fn inbound(
    id: &str,
    chat: &str,
    sender: &str,
    from_me: bool,
    ts: i64,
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
        edit: EditAttribute::Empty,
        ..Default::default()
    };
    InboundMessage::builder()
        .info(Arc::new(info))
        .message(Arc::new(message))
        .build()
}

fn history_entry(
    id: &str,
    ts: i64,
    from_me: bool,
    participant: Option<&str>,
    message: wa::Message,
) -> wa::HistorySyncMsg {
    let mut k = wa::MessageKey::default();
    k.id = Some(id.into());
    k.from_me = Some(from_me);
    k.participant = participant.map(str::to_owned);
    let mut info = wa::WebMessageInfo::default();
    info.key = MessageField::some(k);
    info.message = MessageField::some(message);
    info.message_timestamp = Some(ts as u64);
    let mut outer = wa::HistorySyncMsg::default();
    outer.message = MessageField::some(info);
    outer
}

fn keep_for_all() -> wa::KeepInChat {
    let mut keep = wa::KeepInChat::default();
    keep.keep_type = Some(wa::KeepType::KeepForAll);
    keep
}

fn keep_in_chat_msg(target: &str, keep_type: wa::KeepType) -> wa::Message {
    let mut keep = wa::message::KeepInChatMessage::default();
    keep.key = key(target);
    keep.keep_type = Some(keep_type);
    let mut msg = wa::Message::default();
    msg.keep_in_chat_message = MessageField::some(keep);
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

fn sample_msg(chat: &ChatId, id: &str, sender: &str, ts: i64, outgoing: bool) -> MessageItem {
    MessageItem {
        id: MessageId::new(id),
        chat_id: chat.clone(),
        sender_id: UserId::new(sender),
        sender_name: if outgoing { "You".into() } else { "Sender".into() },
        outgoing,
        timestamp: ts,
        seq: 0,
        kind: MessageKind::Text("disappearing".into()),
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
        ephemeral_expiration: 60,
        ephemeral_start: ts,
        link_preview: None,
        label_ids: Vec::new(),
    }
}

fn poll_message(question: &str, options: &[&str]) -> wa::Message {
    let mut poll = wa::message::PollCreationMessage::default();
    poll.name = Some(question.into());
    poll.options = options
        .iter()
        .map(|name| {
            let mut opt = wa::message::poll_creation_message::Option::default();
            opt.option_name = Some((*name).into());
            opt
        })
        .collect();
    let mut msg = wa::Message::default();
    msg.poll_creation_message = MessageField::some(poll);
    msg
}

fn event_message(name: &str, start_time: i64) -> wa::Message {
    let mut event = wa::message::EventMessage::default();
    event.name = Some(name.into());
    event.start_time = Some(start_time);
    let mut msg = wa::Message::default();
    msg.event_message = MessageField::some(event);
    msg
}

fn reply_message(body: &str, quoted_text: &str, quoted_id: &str) -> wa::Message {
    let mut ctx = wa::ContextInfo::default();
    ctx.stanza_id = Some(quoted_id.into());
    ctx.quoted_message = MessageField::some(wa::Message::text(quoted_text));
    wa::Message::text_with_context(body, ctx)
}

fn group_with_non_admin_owner(chat: ChatId) -> GroupInfo {
    let member = |id: &str, is_admin: bool| GroupParticipant {
        id: UserId::new(id),
        name: None,
        is_admin,
        is_super_admin: false,
        wire: None,
        label: None,
    };
    GroupInfo {
        id: chat,
        subject: "G".into(),
        description: None,
        owner: Some(UserId::new(CAROL)),
        created_at: None,
        participants: vec![
            member(OWN_PN, false),
            member(ANA, false),
            member(BOB, true),
            member(CAROL, false),
        ],
        admins_only: false,
        ephemeral_expiration: 0,
        locked: false,
        membership_approval: false,
        member_add_mode_all: false,
        invite_link: None,
        is_community: false,
        is_announcement_group: false,
        linked_parent_id: None,
        member_link_mode_all: false,
        member_share_history_all: false,
        allow_admin_reports: false,
        limit_sharing: false,
        has_group_history: false,
        participant_label_enabled: false,
        join_request_pending: false,
    }
}

#[test]
fn h1_history_sync_preserves_keep_in_chat_new_edit_and_existing() {
    let (_dir, store, core, _app) = sqlite_core();
    let chat = ChatId::new(ANA);
    let current = now();
    let start = current - 120;

    store.upsert_chat(&core.blank_chat(&chat)).unwrap();
    let existing = sample_msg(&chat, "H1-EXIST", ANA, start, false);
    store.upsert_message(&existing).unwrap();

    let mut new_kept = history_entry("H1-NEW", start, false, None, wa::Message::text("keep new"));
    {
        let info = new_kept.message.as_option_mut().unwrap();
        info.ephemeral_duration = Some(60);
        info.ephemeral_start_timestamp = Some(start as u64);
        info.keep_in_chat = MessageField::some(keep_for_all());
    }

    let mut edit_kept =
        history_entry("H1-EDIT", start, false, None, edit("H1-EDIT", "keep edited"));
    {
        let info = edit_kept.message.as_option_mut().unwrap();
        info.ephemeral_duration = Some(60);
        info.ephemeral_start_timestamp = Some(start as u64);
        info.keep_in_chat = MessageField::some(keep_for_all());
    }

    let mut existing_kept =
        history_entry("H1-EXIST", start, false, None, wa::Message::text("disappearing"));
    {
        let info = existing_kept.message.as_option_mut().unwrap();
        info.ephemeral_duration = Some(60);
        info.ephemeral_start_timestamp = Some(start as u64);
        info.keep_in_chat = MessageField::some(keep_for_all());
    }

    let mut drop_unkept =
        history_entry("H1-DROP", start, false, None, wa::Message::text("expire me"));
    {
        let info = drop_unkept.message.as_option_mut().unwrap();
        info.ephemeral_duration = Some(60);
        info.ephemeral_start_timestamp = Some(start as u64);
    }

    let mut conv = wa::Conversation::default();
    conv.id = ANA.into();
    conv.messages = vec![new_kept, edit_kept, existing_kept, drop_unkept];
    ingest::history_conversation(&core, &conv);

    assert!(store.get_message(&chat, &MessageId::new("H1-NEW")).unwrap().unwrap().kept);
    assert!(store.get_message(&chat, &MessageId::new("H1-EDIT")).unwrap().unwrap().kept);
    assert!(store.get_message(&chat, &MessageId::new("H1-EXIST")).unwrap().unwrap().kept);
    assert!(store.get_message(&chat, &MessageId::new("H1-DROP")).unwrap().is_none());

    let expired = store.expired_messages(current, 20).unwrap();
    let expired_ids: Vec<String> = expired.into_iter().map(|e| e.message.id.0).collect();
    assert_eq!(expired_ids, vec!["H1-DROP"]);
}

#[test]
fn h3_scheduled_reveal_enforces_canonical_chat_binding() {
    let (_dir, store, core, _app) = sqlite_core();
    let group_chat = ChatId::new(GROUP);
    let mallory_chat = ChatId::new(CAROL);
    let ts = now();

    let (proto_a, key_a) = sealed_hey("rk-1", [1u8; 32]);
    ingest::message(&core, &inbound("MALLORY-1", CAROL, CAROL, false, ts, proto_a.clone()), true);
    let reveal_a = ScheduledMessageRevealed::builder()
        .reveal_key_id("rk-1".into())
        .reveal_key(key_a)
        .chat(jid::parse(GROUP).unwrap())
        .scheduled_at((ts + 60) as u64)
        .build();
    ingest::scheduled_revealed(&core, &reveal_a);
    assert!(store.get_message(&mallory_chat, &MessageId::new("MALLORY-1")).unwrap().is_none());
    assert!(store.get_incoming_scheduled_envelope_for_chat(&mallory_chat, "rk-1").unwrap().is_some());
    assert_eq!(store.get_pending_scheduled_reveal_for_chat(&group_chat, "rk-1").unwrap().unwrap().chat_id, Some(group_chat.clone()));
    ingest::message(&core, &inbound("GROUP-1", GROUP, ANA, false, ts, proto_a), true);
    assert!(store.get_message(&group_chat, &MessageId::new("GROUP-1")).unwrap().is_some());
    assert!(store.get_pending_scheduled_reveal_for_chat(&group_chat, "rk-1").unwrap().is_none());

    let (proto_b, key_b) = sealed_hey("rk-2", [2u8; 32]);
    ingest::message(&core, &inbound("MALLORY-2", CAROL, CAROL, false, ts, proto_b.clone()), true);
    ingest::message(&core, &inbound("GROUP-2", GROUP, ANA, false, ts, proto_b), true);
    let reveal_b = ScheduledMessageRevealed::builder()
        .reveal_key_id("rk-2".into())
        .reveal_key(key_b)
        .chat(jid::parse(GROUP).unwrap())
        .scheduled_at((ts + 60) as u64)
        .build();
    ingest::scheduled_revealed(&core, &reveal_b);
    assert!(store.get_message(&group_chat, &MessageId::new("GROUP-2")).unwrap().is_some());
    assert!(store.get_message(&mallory_chat, &MessageId::new("MALLORY-2")).unwrap().is_none());
    assert!(store.get_incoming_scheduled_envelope_for_chat(&group_chat, "rk-2").unwrap().is_none());
    assert!(store.get_incoming_scheduled_envelope_for_chat(&mallory_chat, "rk-2").unwrap().is_some());

    let (proto_c, key_c) = sealed_hey("rk-3", [3u8; 32]);
    let reveal_c = ScheduledMessageRevealed::builder()
        .reveal_key_id("rk-3".into())
        .reveal_key(key_c)
        .chat(jid::parse(GROUP).unwrap())
        .scheduled_at((ts + 60) as u64)
        .build();
    ingest::scheduled_revealed(&core, &reveal_c);
    ingest::message(&core, &inbound("MALLORY-3", CAROL, CAROL, false, ts, proto_c.clone()), true);
    assert!(store.get_message(&mallory_chat, &MessageId::new("MALLORY-3")).unwrap().is_none());
    assert!(store.get_pending_scheduled_reveal_for_chat(&group_chat, "rk-3").unwrap().is_some());
    ingest::message(&core, &inbound("GROUP-3", GROUP, ANA, false, ts, proto_c), true);
    assert!(store.get_message(&group_chat, &MessageId::new("GROUP-3")).unwrap().is_some());
    assert!(store.get_pending_scheduled_reveal_for_chat(&group_chat, "rk-3").unwrap().is_none());

    let (proto_amb, key_amb) = sealed_hey("rk-amb", [4u8; 32]);
    ingest::message(&core, &inbound("MALLORY-AMB", CAROL, CAROL, false, ts, proto_amb.clone()), true);
    ingest::message(&core, &inbound("GROUP-AMB", GROUP, ANA, false, ts, proto_amb), true);
    let reveal_amb = ScheduledMessageRevealed::builder()
        .reveal_key_id("rk-amb".into())
        .reveal_key(key_amb)
        .scheduled_at((ts + 60) as u64)
        .build();
    ingest::scheduled_revealed(&core, &reveal_amb);
    assert!(store.get_message(&group_chat, &MessageId::new("GROUP-AMB")).unwrap().is_none());
    assert!(store.get_message(&mallory_chat, &MessageId::new("MALLORY-AMB")).unwrap().is_none());
    assert!(store.get_incoming_scheduled_envelope_for_chat(&group_chat, "rk-amb").unwrap().is_some());
    assert!(store.get_incoming_scheduled_envelope_for_chat(&mallory_chat, "rk-amb").unwrap().is_some());
}

#[test]
fn h4_ingest_strips_quoted_message_from_live_and_history_raw_proto() {
    let (_dir, store, core, _app) = sqlite_core();
    let chat = ChatId::new(ANA);
    let ts = now();

    ingest::message(
        &core,
        &inbound(
            "LIVE-IN",
            ANA,
            ANA,
            false,
            ts,
            reply_message("live reply in", "SENSITIVE QUOTE", "Q1"),
        ),
        true,
    );
    ingest::message(
        &core,
        &inbound(
            "LIVE-OUT",
            ANA,
            OWN_PN,
            true,
            ts + 1,
            reply_message("live reply out", "SENSITIVE QUOTE", "Q1"),
        ),
        true,
    );
    let mut conv = wa::Conversation::default();
    conv.id = ANA.into();
    conv.messages = vec![
        history_entry(
            "HIST-IN",
            ts + 2,
            false,
            None,
            reply_message("hist reply in", "SENSITIVE QUOTE", "Q1"),
        ),
        history_entry(
            "HIST-OUT",
            ts + 3,
            true,
            None,
            reply_message("hist reply out", "SENSITIVE QUOTE", "Q1"),
        ),
    ];
    ingest::history_conversation(&core, &conv);

    for id in ["LIVE-IN", "LIVE-OUT", "HIST-IN", "HIST-OUT"] {
        let mid = MessageId::new(id);
        let msg = store.get_message(&chat, &mid).unwrap().unwrap();
        assert!(msg.reply_to.is_some());
        let raw = store.get_raw_message(&chat, &mid).unwrap().unwrap();
        assert!(!raw.windows(b"SENSITIVE QUOTE".len()).any(|w| w == b"SENSITIVE QUOTE"));
        let decoded = whatsapp_rust::waproto::codec::message_decode(&raw).unwrap();
        assert!(
            decoded
                .context_info()
                .and_then(|c| c.quoted_message.as_option())
                .is_none()
        );
    }
}

#[test]
fn m1_history_secret_poll_updates_event_responses_and_deferred_live_vote() {
    let (_dir, store, core, _app) = sqlite_core();
    let chat = ChatId::new(ANA);
    let ts = now();
    let poll_secret = [0x11u8; 32];
    let event_secret = [0x22u8; 32];

    let mut poll_entry =
        history_entry("P-HIST", ts, false, None, poll_message("Dinner?", &["Pizza", "Tacos"]));
    {
        let info = poll_entry.message.as_option_mut().unwrap();
        info.message_secret = Some(poll_secret.to_vec());
        let mut vote_key = wa::MessageKey::default();
        vote_key.from_me = Some(false);
        let mut vote = wa::message::PollVoteMessage::default();
        vote.selected_options = vec![compute_option_hash("Pizza").to_vec()];
        let mut update = wa::PollUpdate::default();
        update.poll_update_message_key = MessageField::some(vote_key);
        update.vote = MessageField::some(vote);
        update.sender_timestamp_ms = Some((ts + 10) * 1000);
        info.poll_updates = vec![update];
    }

    let mut event_entry = history_entry("E-HIST", ts + 1, false, None, event_message("Party", ts + 3600));
    {
        let info = event_entry.message.as_option_mut().unwrap();
        info.message_secret = Some(event_secret.to_vec());
        let mut rsvp_key = wa::MessageKey::default();
        rsvp_key.from_me = Some(false);
        let mut rsvp_msg = wa::message::EventResponseMessage::default();
        rsvp_msg.response = Some(wa::message::event_response_message::EventResponseType::Going);
        rsvp_msg.timestamp_ms = Some((ts + 15) * 1000);
        rsvp_msg.extra_guest_count = Some(2);
        let mut resp = wa::EventResponse::default();
        resp.event_response_message_key = MessageField::some(rsvp_key);
        resp.event_response_message = MessageField::some(rsvp_msg);
        info.event_responses = vec![resp];
    }

    let mut conv = wa::Conversation::default();
    conv.id = ANA.into();
    conv.messages = vec![poll_entry, event_entry];
    ingest::history_conversation(&core, &conv);

    assert_eq!(
        store.get_message_secret(&chat, &MessageId::new("P-HIST")).unwrap(),
        Some(poll_secret.to_vec())
    );
    assert_eq!(
        store.get_message_secret(&chat, &MessageId::new("E-HIST")).unwrap(),
        Some(event_secret.to_vec())
    );
    match store.get_message(&chat, &MessageId::new("P-HIST")).unwrap().unwrap().kind {
        MessageKind::Poll { votes, .. } => {
            assert_eq!(votes.len(), 1);
            assert_eq!(votes[0].selected, vec!["Pizza"]);
        }
        other => panic!("expected poll, got {other:?}"),
    }
    match store.get_message(&chat, &MessageId::new("E-HIST")).unwrap().unwrap().kind {
        MessageKind::Event { responses, .. } => {
            assert_eq!(responses.len(), 1);
            assert_eq!(responses[0].status, EventRsvpStatus::Going);
            assert_eq!(responses[0].extra_guests, 2);
        }
        other => panic!("expected event, got {other:?}"),
    }

    let live_poll_secret = [0x33u8; 32];
    let live_event_secret = [0x44u8; 32];
    ingest::message(
        &core,
        &inbound("P-LIVE", ANA, ANA, false, ts + 2, poll_message("Lunch?", &["Sushi", "Soup"])),
        true,
    );
    ingest::message(
        &core,
        &inbound("E-LIVE", ANA, ANA, false, ts + 3, event_message("Sync", ts + 7200)),
        true,
    );
    let (poll_enc, poll_iv) = encrypt_poll_vote_with_secret(
        &[compute_option_hash("Sushi").to_vec()],
        &live_poll_secret,
        "P-LIVE",
        ANA,
        BOB,
    )
    .unwrap();
    let mut poll_update_msg = wa::Message::default();
    let mut poll_update = wa::message::PollUpdateMessage::default();
    poll_update.poll_creation_message_key = key("P-LIVE");
    let mut enc_val = wa::message::PollEncValue::default();
    enc_val.enc_payload = Some(poll_enc);
    enc_val.enc_iv = Some(poll_iv.to_vec());
    poll_update.vote = MessageField::some(enc_val);
    poll_update_msg.poll_update_message = MessageField::some(poll_update);
    ingest::message(&core, &inbound("PV-LIVE", ANA, BOB, false, ts + 20, poll_update_msg), true);

    let mut rsvp_proto = wa::message::EventResponseMessage::default();
    rsvp_proto.response = Some(wa::message::event_response_message::EventResponseType::Maybe);
    rsvp_proto.timestamp_ms = Some((ts + 25) * 1000);
    rsvp_proto.extra_guest_count = Some(1);
    let (ev_enc, ev_iv) = encrypt_event_response_with_secret(
        &rsvp_proto,
        &live_event_secret,
        "E-LIVE",
        ANA,
        BOB,
    )
    .unwrap();
    let mut ev_resp = wa::message::EncEventResponseMessage::default();
    ev_resp.event_creation_message_key = key("E-LIVE");
    ev_resp.enc_payload = Some(ev_enc);
    ev_resp.enc_iv = Some(ev_iv.to_vec());
    let mut ev_resp_msg = wa::Message::default();
    ev_resp_msg.enc_event_response_message = MessageField::some(ev_resp);
    ingest::message(
        &core,
        &inbound("ER-LIVE", ANA, BOB, false, ts + 25, ev_resp_msg),
        true,
    );

    assert_eq!(store.list_pending_mutations(&chat, &MessageId::new("P-LIVE")).unwrap().len(), 1);
    assert_eq!(store.list_pending_mutations(&chat, &MessageId::new("E-LIVE")).unwrap().len(), 1);

    let mut p_secret_entry =
        history_entry("P-LIVE", ts + 2, false, None, poll_message("Lunch?", &["Sushi", "Soup"]));
    p_secret_entry.message.as_option_mut().unwrap().message_secret = Some(live_poll_secret.to_vec());
    let mut e_secret_entry =
        history_entry("E-LIVE", ts + 3, false, None, event_message("Sync", ts + 7200));
    e_secret_entry.message.as_option_mut().unwrap().message_secret = Some(live_event_secret.to_vec());
    let mut secret_conv = wa::Conversation::default();
    secret_conv.id = ANA.into();
    secret_conv.messages = vec![p_secret_entry, e_secret_entry];
    ingest::history_conversation(&core, &secret_conv);

    assert!(store.list_pending_mutations(&chat, &MessageId::new("P-LIVE")).unwrap().is_empty());
    assert!(store.list_pending_mutations(&chat, &MessageId::new("E-LIVE")).unwrap().is_empty());
    match store.get_message(&chat, &MessageId::new("P-LIVE")).unwrap().unwrap().kind {
        MessageKind::Poll { votes, .. } => {
            assert_eq!(votes.len(), 1);
            assert_eq!(votes[0].selected, vec!["Sushi"]);
        }
        other => panic!("expected poll, got {other:?}"),
    }
    match store.get_message(&chat, &MessageId::new("E-LIVE")).unwrap().unwrap().kind {
        MessageKind::Event { responses, .. } => {
            assert_eq!(responses.len(), 1);
            assert_eq!(responses[0].status, EventRsvpStatus::Maybe);
            assert_eq!(responses[0].extra_guests, 1);
        }
        other => panic!("expected event, got {other:?}"),
    }
}

#[test]
fn m2_disconnect_rolls_back_pin_and_keep_and_unkeep_gates_wake_expiry_on_ack() {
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

    let mut msg = sample_msg(&chat, "M-KEEP", ANA, current - 120, false);
    msg.kept = false;
    store.upsert_message(&msg).unwrap();

    core.pin_chat_message(&chat, &MessageId::new("P-NEW"), 86_400, current);
    assert!(
        core.take_nack_or_register(
            "ST-PIN-DC".into(),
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
    assert!(
        core.take_nack_or_register(
            "ST-UNKEEP-DC".into(),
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
    assert_eq!(core.get_chat(&chat).unwrap().pinned_messages, vec![original_pin]);
    assert!(store.get_message(&chat, &msg.id).unwrap().unwrap().kept);
    let mut events = Vec::new();
    app.drain_events(&mut events);
    assert!(events.iter().any(|e| matches!(e, BackendEvent::Error { .. })));

    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .unwrap();
    rt.block_on(async {
        let _ = tokio::time::timeout(
            std::time::Duration::from_millis(5),
            core.expiry_wake_notified(),
        )
        .await;
        {
            let keep_notified = core.expiry_wake_notified();
            tokio::pin!(keep_notified);
            keep_notified.as_mut().enable();
            actions::commit_confirmed_action(
                &core,
                PendingAction::Keep {
                    chat: chat.clone(),
                    target: msg.id.clone(),
                    previous_kept: false,
                    target_kept: true,
                },
            );
            assert!(
                tokio::time::timeout(std::time::Duration::from_millis(20), keep_notified)
                    .await
                    .is_err()
            );
        }

        {
            let unkeep_notified = core.expiry_wake_notified();
            tokio::pin!(unkeep_notified);
            unkeep_notified.as_mut().enable();
            assert!(
                core.take_nack_or_register(
                    "ST-UNKEEP-ACK".into(),
                    PendingAction::Keep {
                        chat: chat.clone(),
                        target: msg.id.clone(),
                        previous_kept: true,
                        target_kept: false,
                    },
                )
                .is_none()
            );
            ingest::server_ack(
                &core,
                &ServerAck::builder()
                    .id("ST-UNKEEP-ACK".into())
                    .class("message".into())
                    .build(),
            );
            assert!(
                tokio::time::timeout(std::time::Duration::from_millis(200), unkeep_notified)
                    .await
                    .is_ok()
            );
        }

        {
            let race_notified = core.expiry_wake_notified();
            tokio::pin!(race_notified);
            race_notified.as_mut().enable();
            ingest::server_ack(
                &core,
                &ServerAck::builder()
                    .id("ST-UNKEEP-RACE".into())
                    .class("message".into())
                    .build(),
            );
            actions::track_keep_result(&core, &chat, &msg.id, "ST-UNKEEP-RACE".into(), true, false);
            assert!(
                tokio::time::timeout(std::time::Duration::from_millis(200), race_notified)
                    .await
                    .is_ok()
            );
        }
    });
}

#[test]
fn l6_historical_group_owner_without_admin_flag_is_not_admin() {
    let (_dir, store, core, _app) = sqlite_core();
    let chat = ChatId::new(GROUP);
    let ts = now();
    let info = group_with_non_admin_owner(chat.clone());
    store.upsert_group(&info).unwrap();
    store.upsert_chat(&core.blank_chat(&chat)).unwrap();

    let mut msg = sample_msg(&chat, "G-KEPT", ANA, ts, false);
    msg.kept = true;
    store.upsert_message(&msg).unwrap();

    let owner_author = ingest::Author {
        id: CAROL.into(),
        from_me: false,
    };
    let admin_author = ingest::Author {
        id: BOB.into(),
        from_me: false,
    };
    assert!(!ingest::is_group_admin(&core, &info, &owner_author));
    assert!(ingest::is_group_admin(&core, &info, &admin_author));

    ingest::keep_changed(&core, &chat, &msg.id, false, true, &owner_author);
    assert!(store.get_message(&chat, &msg.id).unwrap().unwrap().kept);

    ingest::keep_changed(&core, &chat, &msg.id, false, true, &admin_author);
    assert!(!store.get_message(&chat, &msg.id).unwrap().unwrap().kept);
}

#[test]
fn l7_early_keep_mutation_is_staged_and_applied_when_message_arrives() {
    let (_dir, store, core, _app) = sqlite_core();
    let dm_chat = ChatId::new(ANA);
    let group_chat = ChatId::new(GROUP);
    let ts = now();
    store.upsert_group(&group_with_non_admin_owner(group_chat.clone())).unwrap();

    ingest::message(
        &core,
        &inbound("K-EARLY-DM", ANA, ANA, false, ts, keep_in_chat_msg("EARLY-DM", wa::KeepType::KeepForAll)),
        true,
    );
    assert_eq!(store.list_pending_mutations(&dm_chat, &MessageId::new("EARLY-DM")).unwrap().len(), 1);
    let mut eph = wa::Message::text("disappear later");
    eph.set_ephemeral_expiration(86_400);
    ingest::message(&core, &inbound("EARLY-DM", ANA, ANA, false, ts + 1, eph.clone()), true);
    assert!(store.get_message(&dm_chat, &MessageId::new("EARLY-DM")).unwrap().unwrap().kept);
    assert!(store.list_pending_mutations(&dm_chat, &MessageId::new("EARLY-DM")).unwrap().is_empty());

    let mut placeholder = sample_msg(&dm_chat, "EARLY-PH", ANA, ts, false);
    placeholder.kind = MessageKind::Unavailable;
    store.upsert_chat(&core.blank_chat(&dm_chat)).unwrap();
    store.upsert_message(&placeholder).unwrap();
    ingest::message(
        &core,
        &inbound("K-EARLY-PH", ANA, ANA, false, ts + 2, keep_in_chat_msg("EARLY-PH", wa::KeepType::KeepForAll)),
        true,
    );
    assert_eq!(store.list_pending_mutations(&dm_chat, &MessageId::new("EARLY-PH")).unwrap().len(), 1);
    ingest::message(&core, &inbound("EARLY-PH", ANA, ANA, false, ts + 3, eph.clone()), true);
    assert!(store.get_message(&dm_chat, &MessageId::new("EARLY-PH")).unwrap().unwrap().kept);
    assert!(store.list_pending_mutations(&dm_chat, &MessageId::new("EARLY-PH")).unwrap().is_empty());

    ingest::message(
        &core,
        &inbound("K-EARLY-G1", GROUP, ANA, false, ts, keep_in_chat_msg("EARLY-G", wa::KeepType::KeepForAll)),
        true,
    );
    ingest::message(
        &core,
        &inbound("K-EARLY-G2", GROUP, CAROL, false, ts + 1, keep_in_chat_msg("EARLY-G", wa::KeepType::UndoKeepForAll)),
        true,
    );
    ingest::message(&core, &inbound("EARLY-G", GROUP, ANA, false, ts + 2, eph), true);
    assert!(store.get_message(&group_chat, &MessageId::new("EARLY-G")).unwrap().unwrap().kept);
    assert!(store.list_pending_mutations(&group_chat, &MessageId::new("EARLY-G")).unwrap().is_empty());
}
