use crate::bridge::BackendEvent;
use crate::domain::*;
use crate::whatsapp::core::now;
use crate::whatsapp::ingest;
use crate::whatsapp::jid;
use crate::whatsapp::test_support::*;
use whatsapp_rust::prelude::{MessageBuilderExt, wa};
use whatsapp_rust::types::events::Event;
use whatsapp_rust::waproto::protobuf::MessageField;

#[test]
fn unsupported_user_visible_messages_get_a_visible_placeholder_and_payments_are_readable() {
    let rig = Rig::new();
    let mut location_request = wa::Message::default();
    location_request.request_location_message =
        MessageField::some(wa::message::RequestLocationMessage::default());
    rig.receive(dm("UNSUP"), location_request);
    let stored = rig.stored(ANA, "UNSUP").unwrap();
    assert_eq!(
        stored.kind,
        MessageKind::System(crate::whatsapp::convert::UNSUPPORTED_MESSAGE_TEXT.to_owned())
    );

    let mut payment = wa::Message::default();
    payment.request_payment_message =
        MessageField::some(wa::message::RequestPaymentMessage::default());
    rig.receive(dm("PAY1"), payment);
    let stored = rig.stored(ANA, "PAY1").unwrap();
    assert_eq!(stored.kind, MessageKind::System("Payment request".into()));

    let mut sent_payment = wa::Message::default();
    sent_payment.send_payment_message =
        MessageField::some(wa::message::SendPaymentMessage::default());
    rig.receive(dm("PAY2"), sent_payment);
    let stored = rig.stored(ANA, "PAY2").unwrap();
    assert_eq!(stored.kind, MessageKind::System("Payment".into()));

    let mut protocol_plumbing = wa::Message::default();
    protocol_plumbing.sender_key_distribution_message =
        MessageField::some(wa::message::SenderKeyDistributionMessage::default());
    rig.receive(dm("PLUMB"), protocol_plumbing);
    assert!(rig.stored(ANA, "PLUMB").is_none());
}

#[test]
fn instant_image_and_video_are_rendered_as_media() {
    let rig = Rig::new();
    let mut image = wa::message::ImageMessage::default();
    image.mimetype = Some("image/jpeg".into());
    image.caption = Some("instant".into());
    let mut message = wa::Message::default();
    message.instant_image_message = MessageField::some(image);
    rig.receive(dm("INST1"), message);
    assert!(matches!(
        rig.stored(ANA, "INST1").unwrap().kind,
        MessageKind::Image { caption: Some(caption), .. } if caption == "instant"
    ));
}

#[test]
fn multiple_pins_store_duration_always_and_unpin_only_the_target() {
    let rig = Rig::new();
    rig.receive(dm("M1"), wa::Message::text("one"));
    rig.receive(dm("M2"), wa::Message::text("two"));
    rig.receive(dm("M3"), wa::Message::text("three"));
    let pins = |id: &str, duration: Option<u32>| {
        let mut pin = wa::message::PinInChatMessage::default();
        pin.key = key(id);
        pin.r#type = Some(wa::message::pin_in_chat_message::Type::PinForAll);
        let mut message = wa::Message::default();
        message.pin_in_chat_message = MessageField::some(pin);
        if let Some(secs) = duration {
            let mut info = wa::MessageContextInfo::default();
            info.message_add_on_duration_in_secs = Some(secs);
            message.message_context_info = MessageField::some(info);
        }
        message
    };
    rig.receive(dm("P1"), pins("M1", Some(86_400)));
    rig.receive(dm("P2"), pins("M2", None));
    rig.receive(dm("P3"), pins("M3", Some(0)));
    let summary = rig.chat(ANA);
    assert_eq!(summary.pinned_messages.len(), 3);
    let m1 = summary
        .pinned_messages
        .iter()
        .find(|pin| pin.message_id == MessageId::new("M1"))
        .unwrap();
    assert!(m1.pinned_until.is_some());
    let m2 = summary
        .pinned_messages
        .iter()
        .find(|pin| pin.message_id == MessageId::new("M2"))
        .unwrap();
    assert!(m2.pinned_until.is_some_and(|until| until > now() + 6 * 86_400));
    let m3 = summary
        .pinned_messages
        .iter()
        .find(|pin| pin.message_id == MessageId::new("M3"))
        .unwrap();
    assert_eq!(m3.pinned_until, None, "duration zero means always");

    let mut unpin = wa::message::PinInChatMessage::default();
    unpin.key = key("M2");
    unpin.r#type = Some(wa::message::pin_in_chat_message::Type::UnpinForAll);
    let mut message = wa::Message::default();
    message.pin_in_chat_message = MessageField::some(unpin);
    rig.receive(dm("P4"), message);
    let summary = rig.chat(ANA);
    assert_eq!(summary.pinned_messages.len(), 2);
    assert!(summary
        .pinned_messages
        .iter()
        .all(|pin| pin.message_id != MessageId::new("M2")));

    rig.receive(dm("M4"), wa::Message::text("four"));
    rig.receive(dm("M5"), wa::Message::text("five"));
    rig.receive(dm("P5"), pins("M1", Some(86_400)));
    rig.receive(dm("P6"), pins("M4", Some(86_400)));
    rig.receive(dm("P7"), pins("M5", Some(86_400)));
    assert_eq!(rig.chat(ANA).pinned_messages.len(), 4);
}

#[test]
fn expired_message_is_not_notified_and_exemption_rules_match_kept_and_system() {
    let rig = Rig::new();
    let ts = now() - 500;
    rig.receive_at(
        dm("OLD1"),
        ts,
        wa::Message::text_with_context(
            "expired secret",
            {
                let mut context = wa::ContextInfo::default();
                context.expiration = Some(100);
                context
            },
        ),
    );
    let events = rig.events();
    assert!(!events.iter().any(|event| matches!(event, BackendEvent::Notify(_))));
    assert!(rig.stored(ANA, "OLD1").is_none());
    rig.store.set_test_now(ts + 50);
    let stored = rig.stored(ANA, "OLD1").unwrap();
    rig.store.set_test_now(0);
    assert_eq!(stored.ephemeral_expiration, 100);
    assert!(crate::whatsapp::expiry::is_expired_at(&stored, now()));
    let mut kept = stored.clone();
    kept.kept = true;
    assert!(!crate::whatsapp::expiry::is_expired_at(&kept, now() + 10_000));
    let mut system = stored;
    system.kept = false;
    system.kind = MessageKind::System("joined".into());
    assert!(!crate::whatsapp::expiry::is_expired_at(&system, now() + 10_000));
}

#[test]
fn old_chat_json_defaults_notify_for_and_pinned_messages() {
    let rig = Rig::new();
    rig.receive(dm("M1"), wa::Message::text("hi"));
    let chat = rig.chat(ANA);
    let mut value = serde_json::to_value(&chat).unwrap();
    let object = value.as_object_mut().unwrap();
    object.remove("notify_for");
    object.remove("pinned_messages");
    let old: ChatSummary = serde_json::from_value(value).unwrap();
    assert_eq!(old.notify_for, ChatNotify::All);
    assert!(old.pinned_messages.is_empty());
}

#[test]
fn dropped_profile_and_sync_events_update_caches_or_are_intentionally_ignored() {
    let rig = Rig::new();
    rig.core.update_contact(ANA, Some("Ana"), None);
    rig.events();
    let about = Event::UserAboutUpdate(
        whatsapp_rust::types::events::UserAboutUpdate::builder()
            .jid(crate::whatsapp::jid::parse(ANA).unwrap())
            .status("Available".to_owned())
            .timestamp(whatsapp_rust::Timestamp::from_secs(now()).unwrap())
            .build(),
    );
    ingest::handle(&rig.core, &about);
    assert_eq!(
        rig.core.contact(ANA).unwrap().about.as_deref(),
        Some("Available")
    );
    let events = rig.events();
    assert!(events.iter().any(|event| matches!(
        event,
        BackendEvent::ContactInfoLoaded(contact) if contact.about.as_deref() == Some("Available")
    )));

    let updated = Event::ContactUpdated(
        whatsapp_rust::types::events::ContactUpdated::builder()
            .jid(crate::whatsapp::jid::parse(ANA).unwrap())
            .timestamp(whatsapp_rust::Timestamp::from_secs(now()).unwrap())
            .build(),
    );
    let signals = ingest::handle(&rig.core, &updated);
    assert!(signals.iter().any(|signal| matches!(
        signal,
        crate::whatsapp::ingest::Signal::RefreshAvatar { chat, removed: false }
            if chat.as_str() == ANA
    )));

    let push = Event::SelfPushNameUpdated(
        whatsapp_rust::types::events::SelfPushNameUpdated::builder()
            .from_server(true)
            .old_name("Old".to_owned())
            .new_name("New Me".to_owned())
            .build(),
    );
    ingest::handle(&rig.core, &push);
    let own = rig.core.own();
    let own_id = own.id();
    assert_eq!(
        rig.core.contact(&own_id).and_then(|c| c.push_name).as_deref(),
        Some("New Me")
    );

    let ana_chat = ChatId::new(ANA);
    let ana_user = UserId::new(ANA);
    rig.receive(dm("D1"), wa::Message::text("hi"));
    rig.core.set_chat_ephemeral(&ana_chat, 86_400);
    let ts = now();
    let disappearing = Event::DisappearingModeChanged(
        whatsapp_rust::types::events::DisappearingModeChanged::builder()
            .from(crate::whatsapp::jid::parse(ANA).unwrap())
            .duration(604_800)
            .setting_timestamp(whatsapp_rust::Timestamp::from_secs(ts).unwrap())
            .build(),
    );
    ingest::handle(&rig.core, &disappearing);
    assert_eq!(rig.chat(ANA).ephemeral_expiration, 86_400);
    assert_eq!(
        rig.store.get_contact_disappearing_default(&ana_user).unwrap(),
        Some((604_800, ts))
    );
    let stale = Event::DisappearingModeChanged(
        whatsapp_rust::types::events::DisappearingModeChanged::builder()
            .from(crate::whatsapp::jid::parse(ANA).unwrap())
            .duration(3_600)
            .setting_timestamp(whatsapp_rust::Timestamp::from_secs(ts - 10).unwrap())
            .build(),
    );
    ingest::handle(&rig.core, &stale);
    assert_eq!(rig.chat(ANA).ephemeral_expiration, 86_400);
    assert_eq!(
        rig.store.get_contact_disappearing_default(&ana_user).unwrap(),
        Some((604_800, ts))
    );
    let newer = Event::DisappearingModeChanged(
        whatsapp_rust::types::events::DisappearingModeChanged::builder()
            .from(crate::whatsapp::jid::parse(ANA).unwrap())
            .duration(0)
            .setting_timestamp(whatsapp_rust::Timestamp::from_secs(ts + 10).unwrap())
            .build(),
    );
    ingest::handle(&rig.core, &newer);
    assert_eq!(rig.chat(ANA).ephemeral_expiration, 86_400);
    assert_eq!(
        rig.store.get_contact_disappearing_default(&ana_user).unwrap(),
        Some((0, ts + 10))
    );

    for ignored in [
        Event::OfflineSyncPreview(
            whatsapp_rust::types::events::OfflineSyncPreview::builder()
                .total(1)
                .app_data_changes(0)
                .messages(1)
                .notifications(0)
                .receipts(0)
                .calls(0)
                .statuses(0)
                .build(),
        ),
        Event::StreamError(
            whatsapp_rust::types::events::StreamError::builder()
                .code("conflict".to_owned())
                .build(),
        ),
    ] {
        assert!(ingest::handle(&rig.core, &ignored).is_empty());
    }
}

#[test]
fn pairing_code_refresh_clears_the_stale_code_and_requests_a_new_one() {
    let rig = Rig::new();
    rig.core.linking_event(crate::whatsapp::core::LinkingEvent::RequestCode);
    rig.core
        .linking_event(crate::whatsapp::core::LinkingEvent::CodeStarted);
    rig.core.linking_event(crate::whatsapp::core::LinkingEvent::CodeIssued {
        code: "OLD1-CODE".into(),
    });
    rig.events();
    let refresh = Event::PairingCodeRefresh(
        whatsapp_rust::types::events::PairingCodeRefresh::builder()
            .force_manual(true)
            .build(),
    );
    let signals = ingest::handle(&rig.core, &refresh);
    assert!(signals.iter().any(|signal| matches!(
        signal,
        crate::whatsapp::ingest::Signal::PairingCodeRefresh { force_manual: true }
    )));
    let events = rig.events();
    assert!(events.iter().any(|event| matches!(event, BackendEvent::Auth(AuthPrompt::None))));
    assert!(!events.iter().any(|event| matches!(
        event,
        BackendEvent::Auth(AuthPrompt::PairingCode { code }) if code == "OLD1-CODE"
    )));
}

#[test]
fn view_once_placeholder_points_to_the_phone_and_is_replaced_when_content_arrives() {
    use whatsapp_rust::types::events::{DecryptFailMode, UnavailableType, UndecryptableMessage};

    let rig = Rig::new();
    let undecryptable = |id: &str, from_me: bool, kind: UnavailableType| {
        Event::UndecryptableMessage(
            UndecryptableMessage::builder()
                .info(Arc::new(MessageInfo {
                    source: MessageSource {
                        chat: jid::parse(ANA).unwrap(),
                        sender: jid::parse(ANA).unwrap(),
                        is_from_me: from_me,
                        ..MessageSource::default()
                    },
                    id: id.into(),
                    push_name: "Ana".into(),
                    ..MessageInfo::default()
                }))
                .is_unavailable(true)
                .unavailable_type(kind)
                .decrypt_fail_mode(DecryptFailMode::Show)
                .build(),
        )
    };

    ingest::handle(&rig.core, &undecryptable("w1", false, UnavailableType::Unknown));
    let waiting = rig.stored(ANA, "w1").unwrap();
    assert!(!waiting.is_view_once_placeholder());
    assert_eq!(waiting.preview(), crate::domain::UNAVAILABLE_TEXT);

    ingest::handle(&rig.core, &undecryptable("v2", true, UnavailableType::ViewOnce));
    assert_eq!(
        rig.stored(ANA, "v2").unwrap().preview(),
        crate::domain::VIEW_ONCE_SENT_TEXT
    );

    ingest::handle(&rig.core, &undecryptable("v1", false, UnavailableType::ViewOnce));
    let received = rig.stored(ANA, "v1").unwrap();
    assert!(received.is_view_once_placeholder());
    assert_eq!(received.preview(), crate::domain::VIEW_ONCE_RECEIVED_TEXT);

    rig.receive(dm("v1"), wa::Message::text("arrived later"));
    let replaced = rig.stored(ANA, "v1").unwrap();
    assert_eq!(replaced.kind, MessageKind::Text("arrived later".into()));
    assert!(!replaced.is_view_once_placeholder());
}

fn history_entry(id: &str, ts: i64, text: &str) -> wa::HistorySyncMsg {
    let mut msg_key = wa::MessageKey::default();
    msg_key.id = Some(id.into());
    msg_key.from_me = Some(false);
    let mut info = wa::WebMessageInfo::default();
    info.key = MessageField::some(msg_key);
    info.message = MessageField::some(wa::Message::text(text));
    info.message_timestamp = Some(ts.max(0) as u64);
    let mut entry = wa::HistorySyncMsg::default();
    entry.message = MessageField::some(info);
    entry
}

fn history_sync_for(chat: &str, conv_ts: i64, msgs: Vec<wa::HistorySyncMsg>) -> wa::HistorySync {
    let mut conv = wa::Conversation::default();
    conv.id = chat.into();
    conv.conversation_timestamp = Some(conv_ts.max(0) as u64);
    conv.messages = msgs;
    let mut sync = wa::HistorySync::default();
    sync.sync_type = wa::history_sync::HistorySyncType::ON_DEMAND;
    sync.conversations = vec![conv];
    sync
}

#[test]
fn persistent_deleted_at_and_cleared_before_cutoffs_survive_restart() {
    use crate::bridge;
    use crate::storage::{ChatStore, SqliteChatStore};
    use crate::whatsapp::core::Core;

    let root = std::env::temp_dir().join(format!(
        "wr-cutoff-restart-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&root).unwrap();
    let db_path = root.join("store.db");
    let media_dir = root.join("media");
    let del_chat = ChatId::new(ANA);
    let clr_chat = ChatId::new(BOB);

    {
        let store = Arc::new(SqliteChatStore::open(&db_path).unwrap());
        let (_app, worker) = bridge::channel(None);
        let core = Core::new(store.clone(), worker.sink(), media_dir.clone());
        let mut s_del = core.blank_chat(&del_chat);
        s_del.last_message_ts = 200;
        store.upsert_chat(&s_del).unwrap();
        let mut s_clr = core.blank_chat(&clr_chat);
        s_clr.last_message_ts = 200;
        store.upsert_chat(&s_clr).unwrap();
        ingest::history(
            &core,
            &history_sync_for(ANA, 200, vec![history_entry("D1", 100, "old"), history_entry("D2", 200, "at-cutoff")]),
        );
        ingest::history(
            &core,
            &history_sync_for(BOB, 200, vec![history_entry("C1", 100, "old"), history_entry("C2", 200, "at-cutoff")]),
        );
        ingest::remove_chat(&core, &del_chat, 500, false, true);
        ingest::remove_chat(&core, &clr_chat, 500, true, true);
        assert!(store.get_chat(&del_chat).unwrap().is_none());
        assert_eq!(store.get_chat_history_cutoff(&del_chat).unwrap(), Some((0, 500)));
        assert_eq!(store.get_chat_history_cutoff(&clr_chat).unwrap(), Some((500, 0)));
    }

    let store = Arc::new(SqliteChatStore::open(&db_path).unwrap());
    let (_app, worker) = bridge::channel(None);
    let restarted = Core::new(store.clone(), worker.sink(), media_dir);

    ingest::history(
        &restarted,
        &history_sync_for(
            ANA,
            400,
            vec![history_entry("D-OLD", 300, "stale"), history_entry("D-EQ", 500, "eq")],
        ),
    );
    assert!(store.get_chat(&del_chat).unwrap().is_none());

    ingest::history(
        &restarted,
        &history_sync_for(
            BOB,
            400,
            vec![history_entry("C-OLD", 300, "stale"), history_entry("C-EQ", 500, "eq")],
        ),
    );
    assert!(store.get_message(&clr_chat, &MessageId::new("C-OLD")).unwrap().is_none());
    assert!(store.get_message(&clr_chat, &MessageId::new("C-EQ")).unwrap().is_none());

    ingest::history(
        &restarted,
        &history_sync_for(
            ANA,
            600,
            vec![history_entry("D-OLD2", 450, "stale"), history_entry("D-NEW", 600, "fresh")],
        ),
    );
    assert!(store.get_chat(&del_chat).unwrap().is_some());
    assert!(store.get_message(&del_chat, &MessageId::new("D-OLD2")).unwrap().is_none());
    assert!(store.get_message(&del_chat, &MessageId::new("D-NEW")).unwrap().is_some());

    ingest::history(
        &restarted,
        &history_sync_for(
            BOB,
            600,
            vec![history_entry("C-OLD2", 450, "stale"), history_entry("C-NEW", 600, "fresh")],
        ),
    );
    assert!(store.get_message(&clr_chat, &MessageId::new("C-OLD2")).unwrap().is_none());
    assert!(store.get_message(&clr_chat, &MessageId::new("C-NEW")).unwrap().is_some());

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn apply_pin_event_uses_effective_now_under_clock_skew() {
    let rig = Rig::new();
    let server_now = now() - 2 * 86_400;
    rig.core.observe_authoritative_server_timestamp(server_now);
    let chat = ChatId::new(ANA);
    rig.receive_at(dm("PIN-M1"), server_now - 60, wa::Message::text("pin me"));
    ingest::apply_pin_event(&rig.core, &chat, &MessageId::new("PIN-M1"), true, 86_400, server_now);
    let summary = rig.chat(ANA);
    assert_eq!(summary.pinned_messages.len(), 1);
    assert_eq!(summary.pinned_messages[0].message_id, MessageId::new("PIN-M1"));
    assert_eq!(summary.pinned_messages[0].pinned_at, server_now);
    assert_eq!(summary.pinned_messages[0].pinned_until, Some(server_now + 86_400));

    ingest::apply_pin_event(
        &rig.core,
        &chat,
        &MessageId::new("PIN-M2"),
        true,
        3_600,
        server_now - 7_200,
    );
    assert_eq!(rig.chat(ANA).pinned_messages.len(), 1);
}
