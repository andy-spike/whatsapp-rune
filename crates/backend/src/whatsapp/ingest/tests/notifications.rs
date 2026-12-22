use crate::bridge::BackendEvent;
use crate::domain::*;
use crate::whatsapp::test_support::*;
use crate::whatsapp::core::{ChatFlags, now};
use crate::whatsapp::{ingest, jid};
use whatsapp_rust::prelude::wa;
use whatsapp_rust::types::events::{BatchOrigin, Event, InboundMessage, MessageBatch};

fn notifications(events: Vec<BackendEvent>) -> Vec<NotificationPayload> {
    events
        .into_iter()
        .filter_map(|event| match event {
            BackendEvent::Notify(payload) => Some(payload),
            _ => None,
        })
        .collect()
}

fn chat_setup(rig: &Rig) {
    rig.core.update_contact(ANA, Some("Ana Lovelace"), Some("Ana"));
    rig.core.update_contact(BOB, Some("Bo"), Some("Bo"));
    rig.core.update_contact(
        "15559999999@s.whatsapp.net",
        Some("Me"),
        None,
    );
    rig.receive(dm("SEED"), wa::Message::text("seed"));
    rig.events();
}

#[test]
fn locked_chat_notifications_are_generic_for_messages_reactions_and_calls() {
    let rig = Rig::new();
    chat_setup(&rig);
    let chat = ChatId::new(ANA);
    rig.core.set_chat_locked(&chat, true);
    rig.events();

    rig.receive(dm("LOCK1"), wa::Message::text("private text"));
    let payloads = notifications(rig.events());
    assert_eq!(payloads.len(), 1);
    assert_eq!(payloads[0].title, "WhatsApp");
    assert_eq!(payloads[0].body, "1 new message");
    assert!(payloads[0].avatar_path.is_none());
    assert!(payloads[0].private);
    assert!(!payloads[0].body.contains("private"));

    let mut own = dm("MINE");
    own.from_me = true;
    rig.receive(own, wa::Message::text("my message"));
    rig.events();
    rig.receive(dm("REACT"), reaction("MINE", "👍"));
    let payloads = notifications(rig.events());
    assert_eq!(payloads.len(), 1);
    assert_eq!(payloads[0].title, "WhatsApp");
    assert_eq!(payloads[0].body, "1 new message");
    assert!(payloads[0].private);

    ingest::handle(
        &rig.core,
        &incoming_call_event("lock-call", ANA, Some("Ana"), false, None, now()),
    );
    let payloads = notifications(rig.events());
    assert_eq!(payloads.len(), 1);
    assert_eq!(payloads[0].title, "WhatsApp");
    assert_eq!(payloads[0].body, "1 new message");
    assert!(payloads[0].avatar_path.is_none());
    assert!(payloads[0].private);
}

#[test]
fn archived_chats_only_notify_for_mentions_and_replies() {
    let rig = Rig::new();
    chat_setup(&rig);
    let chat = ChatId::new(ANA);
    rig.core.set_flags(&chat, ChatFlags::archived(true));
    rig.events();

    rig.receive(dm("ARCH1"), wa::Message::text("quiet"));
    assert!(notifications(rig.events()).is_empty());

    let mut context = wa::ContextInfo::default();
    context.mentioned_jid = vec!["15559999999@s.whatsapp.net".into()];
    rig.receive(
        dm("ARCH2"),
        wa::Message::text_with_context("@15559999999 ping", context),
    );
    let payloads = notifications(rig.events());
    assert_eq!(payloads.len(), 1);
    assert!(payloads[0].body.contains("@Me"));
    assert!(!payloads[0].body.contains("15559999999"));
}

#[test]
fn muted_chats_suppress_messages_reactions_and_calls_but_keep_call_history() {
    let rig = Rig::new();
    chat_setup(&rig);
    let chat = ChatId::new(ANA);
    rig.core.set_flags(&chat, ChatFlags::muted(Some(MUTED_FOREVER)));
    rig.events();

    rig.receive(dm("MUTED1"), wa::Message::text("quiet"));
    assert!(notifications(rig.events()).is_empty());

    let mut own = dm("MINE2");
    own.from_me = true;
    rig.receive(own, wa::Message::text("mine"));
    rig.events();
    rig.receive(dm("REACT2"), reaction("MINE2", "❤️"));
    assert!(notifications(rig.events()).is_empty());

    ingest::handle(
        &rig.core,
        &incoming_call_event("muted-call", ANA, Some("Ana"), false, None, now()),
    );
    let events = rig.events();
    assert!(notifications(events.clone()).is_empty());
    assert!(events.iter().any(|event| matches!(
        event,
        BackendEvent::CallLogsLoaded(list)
            if list.iter().any(|record| record.call_id == "muted-call")
    )));
}

#[test]
fn group_highlights_suppress_regular_messages_and_muted_mentions_still_notify() {
    let rig = Rig::new();
    chat_setup(&rig);
    let group = ChatId::new(GROUP);
    rig.core
        .add_joined_groups(vec![(group.clone(), Some("Design Team".into()))]);
    rig.core.set_chat_notify_for(&group, ChatNotify::Highlights);
    rig.events();

    rig.receive(from("G1", GROUP, BOB), wa::Message::text("regular chatter"));
    assert!(notifications(rig.events()).is_empty());

    let mut context = wa::ContextInfo::default();
    context.mentioned_jid = vec!["15559999999@s.whatsapp.net".into()];
    rig.receive(
        from("G2", GROUP, BOB),
        wa::Message::text_with_context("@15559999999 check this", context.clone()),
    );
    let payloads = notifications(rig.events());
    assert_eq!(payloads.len(), 1);
    assert!(payloads[0].body.contains("Bo:"));
    assert!(payloads[0].body.contains("@Me check this"));

    rig.core.set_flags(&group, ChatFlags::muted(Some(MUTED_FOREVER)));
    rig.events();
    rig.receive(from("G3", GROUP, BOB), wa::Message::text("muted regular"));
    assert!(notifications(rig.events()).is_empty());
    rig.receive(
        from("G4", GROUP, BOB),
        wa::Message::text_with_context("@15559999999 still here", context),
    );
    let payloads = notifications(rig.events());
    assert_eq!(payloads.len(), 1);
    assert!(payloads[0].body.contains("@Me still here"));
}

#[test]
fn reactions_notify_only_live_for_my_messages() {
    let rig = Rig::new();
    chat_setup(&rig);
    let mut own = dm("OUT1");
    own.from_me = true;
    rig.receive(own, wa::Message::text("my message"));
    rig.events();

    rig.receive(dm("RX1"), reaction("OUT1", "👍"));
    let payloads = notifications(rig.events());
    assert_eq!(payloads.len(), 1);
    assert_eq!(payloads[0].title, "Ana Lovelace");
    assert!(payloads[0].body.contains("Ana Lovelace reacted 👍"));
    assert!(payloads[0].body.contains("my message"));

    rig.receive(dm("IN1"), wa::Message::text("their message"));
    rig.events();
    rig.receive(dm("RX2"), reaction("IN1", "❤️"));
    assert!(notifications(rig.events()).is_empty());

    let replay = MessageBatch::builder()
        .messages(Arc::from(vec![reaction_inbound("OUT1", "🔥")]))
        .origin(BatchOrigin::OfflineDrain)
        .build();
    ingest::handle(&rig.core, &Event::Messages(replay));
    assert!(notifications(rig.events()).is_empty());
}

fn reaction_inbound(target: &str, emoji: &str) -> InboundMessage {
    let source = MessageSource {
        chat: jid::parse(ANA).unwrap(),
        sender: jid::parse(ANA).unwrap(),
        is_from_me: false,
        ..MessageSource::default()
    };
    let info = MessageInfo {
        source,
        id: format!("RPL-{emoji}").into(),
        push_name: "Ana".into(),
        ..MessageInfo::default()
    };
    let msg = reaction(target, emoji);
    InboundMessage::builder()
        .message(Arc::new(msg))
        .info(Arc::new(info))
        .build()
}

#[test]
fn settings_toggles_preview_pause_and_channel_opt_in() {
    let rig = Rig::new();
    chat_setup(&rig);
    let mut settings = rig.core.settings();
    settings.notification_preview = false;
    rig.core.set_settings(settings.clone());
    rig.events();
    rig.receive(dm("NP1"), wa::Message::text("hidden preview"));
    let payloads = notifications(rig.events());
    assert_eq!(payloads.len(), 1);
    assert_eq!(payloads[0].body, "New message");

    settings.notifications_paused_until = Some(now() + 3_600);
    rig.core.set_settings(settings.clone());
    rig.events();
    rig.receive(dm("PAUSE1"), wa::Message::text("paused"));
    assert!(notifications(rig.events()).is_empty());
    settings.notifications_paused_until = Some(now() - 1);
    rig.core.set_settings(settings.clone());
    rig.events();
    rig.receive(dm("PAUSE2"), wa::Message::text("resumed"));
    assert_eq!(notifications(rig.events()).len(), 1);

    settings.notification_calls = false;
    settings.notification_preview = true;
    rig.core.set_settings(settings.clone());
    rig.events();
    ingest::handle(
        &rig.core,
        &incoming_call_event("toggle-call", ANA, Some("Ana"), false, None, now()),
    );
    assert!(notifications(rig.events()).is_empty());

    let mut wrong_restored = settings.clone();
    wrong_restored.notification_channels = true;
    wrong_restored.channel_notifications = vec!["other@newsletter".into()];
    rig.core.set_settings(wrong_restored);
    rig.events();
    let channel = "120363000000000009@newsletter";
    let channel_id = ChatId::new(channel);
    rig.core.set_channels(vec![ChannelSummary {
        id: channel_id.clone(),
        name: "News".into(),
        description: None,
        invite_code: None,
        subscriber_count: 10,
        verified: false,
        muted: false,
        role: ChannelRole::Subscriber,
        avatar_path: None,
        preview_text: None,
        last_post_at: None,
    }]);
    rig.events();
    rig.receive(
        Incoming {
            id: "CH1",
            chat: channel,
            sender: channel,
            sender_alt: None,
            from_me: false,
        },
        wa::Message::text("Channel update"),
    );
    let events = rig.events();
    assert!(events.iter().any(|event| matches!(event, BackendEvent::ChannelLiveUpdated { .. })));
    assert!(notifications(events).is_empty());

    let mut enabled = rig.core.settings();
    enabled.channel_notifications = vec![channel.to_owned()];
    rig.core.set_settings(enabled);
    rig.events();
    rig.receive(
        Incoming {
            id: "CH2",
            chat: channel,
            sender: channel,
            sender_alt: None,
            from_me: false,
        },
        wa::Message::text("Channel update two"),
    );
    let payloads = notifications(rig.events());
    assert_eq!(payloads.len(), 1);
    assert_eq!(payloads[0].title, "News");
    assert_eq!(payloads[0].body, "Channel update two");
    assert!(!payloads[0].private);
}

#[test]
fn old_settings_json_keeps_defaults_and_missing_new_fields() {
    let mut value = serde_json::to_value(AppSettings::default()).unwrap();
    let object = value.as_object_mut().unwrap();
    for key in [
        "notification_messages",
        "notification_reactions",
        "notification_calls",
        "notification_channels",
        "notification_sound",
        "notifications_paused_until",
        "channel_notifications",
    ] {
        object.remove(key);
    }
    let old: AppSettings = serde_json::from_value(value).unwrap();
    assert!(old.notifications_enabled);
    assert!(old.notification_messages);
    assert!(old.notification_preview);
    assert!(old.notification_reactions);
    assert!(old.notification_calls);
    assert!(!old.notification_channels);
    assert!(old.notification_sound);
    assert_eq!(old.notifications_paused_until, None);
    assert!(old.channel_notifications.is_empty());
}

#[test]
fn ui_commands_set_chat_notify_and_channel_notify_persist_locally() {
    let rig = Rig::new();
    chat_setup(&rig);
    let chat = ChatId::new(ANA);
    rig.core.set_chat_notify_for(&chat, ChatNotify::Highlights);
    assert_eq!(rig.chat(ANA).notify_for, ChatNotify::Highlights);
    let mut settings = rig.core.settings();
    settings.notification_channels = true;
    settings.set_channel_notification("120363000000000009@newsletter", true);
    rig.core.set_settings(settings.clone());
    assert!(settings.channel_notifications_enabled("120363000000000009@newsletter"));
    assert!(!settings.channel_notifications_enabled("other@newsletter"));
    rig.core.set_chat_notify_for(&chat, ChatNotify::All);
    assert_eq!(rig.chat(ANA).notify_for, ChatNotify::All);
}
