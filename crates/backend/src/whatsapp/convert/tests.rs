use whatsapp_rust::prelude::MessageBuilderExt;
use whatsapp_rust::waproto::protobuf::MessageField;

use super::*;
use crate::domain::{ChatId, ChatKind};

fn key(id: &str) -> MessageField<wa::MessageKey> {
    let mut key = wa::MessageKey::default();
    key.id = Some(id.into());
    MessageField::some(key)
}

#[test]
fn converts_text_and_unwraps_ephemeral() {
    let inner = wa::Message::text("hello");
    assert_eq!(
        classify(&inner),
        Content::Message {
            kind: MessageKind::Text("hello".into()),
            view_once: false
        }
    );
    let mut wrapper = wa::message::FutureProofMessage::default();
    wrapper.message = MessageField::some(inner);
    let mut outer = wa::Message::default();
    outer.ephemeral_message = MessageField::some(wrapper);
    assert_eq!(
        classify(&outer),
        Content::Message {
            kind: MessageKind::Text("hello".into()),
            view_once: false
        }
    );
    assert_eq!(classify(&wa::Message::default()), Content::Ignore);
}

#[test]
fn converts_media_metadata_and_caption() {
    let mut image = wa::message::ImageMessage::default();
    image.mimetype = Some("image/jpeg".into());
    image.caption = Some("sunset".into());
    image.file_length = Some(42);
    image.width = Some(640);
    image.height = Some(480);
    image.direct_path = Some("/v/path".into());
    image.jpeg_thumbnail = Some(vec![1, 2, 3]);
    let mut message = wa::Message::default();
    message.image_message = MessageField::some(image);

    let Content::Message {
        kind: MessageKind::Image { media, caption },
        ..
    } = classify(&message)
    else {
        panic!("expected image");
    };
    assert_eq!(caption.as_deref(), Some("sunset"));
    assert_eq!(media.mime_type, "image/jpeg");
    assert_eq!(media.size_bytes, Some(42));
    assert_eq!((media.width, media.height), (Some(640), Some(480)));
    assert_eq!(media.remote_ref.as_deref(), Some("/v/path"));
    assert_eq!(thumbnail(&message), Some(&[1u8, 2, 3][..]));
}

#[test]
fn converts_sound_stickers_inside_the_audio_sticker_wrapper() {
    let mut audio = wa::message::AudioMessage::default();
    audio.mimetype = Some("audio/mp4".into());
    audio.seconds = Some(4);
    let mut sticker = wa::message::StickerMessage::default();
    sticker.mimetype = Some("image/webp".into());
    sticker.audio = Some(wa::message::sticker_message::Audio::AudioMessage(Box::new(
        audio,
    )));
    let mut inner = wa::Message::default();
    inner.sticker_message = MessageField::some(sticker);
    let mut wrapper = wa::message::FutureProofMessage::default();
    wrapper.message = MessageField::some(inner);
    let mut outer = wa::Message::default();
    outer.audio_sticker_message = MessageField::some(wrapper);

    let Content::Message {
        kind: MessageKind::Sticker { media, sound },
        ..
    } = classify(&outer)
    else {
        panic!("expected sticker");
    };
    assert_eq!(media.mime_type, "image/webp");
    assert_eq!(
        sound,
        Some(StickerSound {
            mime_type: "audio/mp4".into(),
            duration_secs: Some(4),
        })
    );

    let mut silent = wa::Message::default();
    silent.sticker_message = MessageField::some(wa::message::StickerMessage::default());
    assert!(matches!(
        classify(&silent),
        Content::Message {
            kind: MessageKind::Sticker { sound: None, .. },
            ..
        }
    ));
}

#[test]
fn converts_voice_notes_and_documents() {
    let mut audio = wa::message::AudioMessage::default();
    audio.ptt = Some(true);
    audio.seconds = Some(7);
    audio.waveform = Some(vec![0, 50, 200]);
    let mut message = wa::Message::default();
    message.audio_message = MessageField::some(audio);
    let Content::Message {
        kind:
            MessageKind::Audio {
                ptt,
                duration_secs,
                waveform,
                ..
            },
        ..
    } = classify(&message)
    else {
        panic!("expected audio");
    };
    assert!(ptt);
    assert_eq!(duration_secs, Some(7));
    assert_eq!(waveform, [0, 50, 100]);

    let mut document = wa::message::DocumentMessage::default();
    document.file_name = Some("a.pdf".into());
    document.caption = Some("the report".into());
    let mut message = wa::Message::default();
    message.document_message = MessageField::some(document);
    let Content::Message {
        kind: MessageKind::Document {
            file_name, caption, ..
        },
        ..
    } = classify(&message)
    else {
        panic!("expected document");
    };
    assert_eq!(file_name, "a.pdf");
    assert_eq!(caption.as_deref(), Some("the report"));
}

#[test]
fn detects_view_once_before_unwrapping() {
    let mut image = wa::message::ImageMessage::default();
    image.mimetype = Some("image/jpeg".into());
    image.view_once = Some(true);
    let mut inner = wa::Message::default();
    inner.image_message = MessageField::some(image);
    let mut wrapper = wa::message::FutureProofMessage::default();
    wrapper.message = MessageField::some(inner);
    let mut outer = wa::Message::default();
    outer.view_once_message_v2 = MessageField::some(wrapper);
    assert!(matches!(
        classify(&outer),
        Content::Message {
            kind: MessageKind::Image { .. },
            view_once: true
        }
    ));
    let plain = wa::Message::text("hi");
    assert!(matches!(
        classify(&plain),
        Content::Message {
            view_once: false,
            ..
        }
    ));
}

#[test]
fn classifies_pin_keep_and_ephemeral_setting() {
    let mut pin = wa::message::PinInChatMessage::default();
    pin.key = key("T1");
    pin.r#type = Some(wa::message::pin_in_chat_message::Type::PinForAll);
    let mut message = wa::Message::default();
    message.pin_in_chat_message = MessageField::some(pin);
    let mut info = wa::MessageContextInfo::default();
    info.message_add_on_duration_in_secs = Some(86_400);
    message.message_context_info = MessageField::some(info);
    assert_eq!(
        classify(&message),
        Content::Pin {
            target: "T1".into(),
            pin: true,
            duration_secs: 86_400
        }
    );

    let mut unpin = wa::message::PinInChatMessage::default();
    unpin.key = key("T1");
    unpin.r#type = Some(wa::message::pin_in_chat_message::Type::UnpinForAll);
    let mut message = wa::Message::default();
    message.pin_in_chat_message = MessageField::some(unpin);
    assert_eq!(
        classify(&message),
        Content::Pin {
            target: "T1".into(),
            pin: false,
            duration_secs: DEFAULT_PIN_DURATION_SECS
        }
    );

    let mut keep = wa::message::KeepInChatMessage::default();
    keep.key = key("T1");
    keep.keep_type = Some(wa::KeepType::KeepForAll);
    let mut message = wa::Message::default();
    message.keep_in_chat_message = MessageField::some(keep);
    assert_eq!(
        classify(&message),
        Content::Keep {
            target: "T1".into(),
            keep: true
        }
    );

    let mut undo = wa::message::KeepInChatMessage::default();
    undo.key = key("T1");
    undo.keep_type = Some(wa::KeepType::UndoKeepForAll);
    let mut message = wa::Message::default();
    message.keep_in_chat_message = MessageField::some(undo);
    assert_eq!(
        classify(&message),
        Content::Keep {
            target: "T1".into(),
            keep: false
        }
    );

    let mut protocol = wa::message::ProtocolMessage::default();
    protocol.r#type = Some(wa::message::protocol_message::Type::EPHEMERAL_SETTING);
    protocol.ephemeral_expiration = Some(604_800);
    let mut message = wa::Message::default();
    message.protocol_message = MessageField::some(protocol);
    assert_eq!(
        classify(&message),
        Content::EphemeralSetting {
            duration_secs: 604_800
        }
    );
}

#[test]
fn parses_extended_text_link_previews() {
    let mut extended = wa::message::ExtendedTextMessage::default();
    extended.text = Some("see https://example.com".into());
    extended.matched_text = Some("https://example.com".into());
    extended.title = Some("Example".into());
    extended.description = Some("An example page".into());
    extended.jpeg_thumbnail = Some(vec![9, 8, 7]);
    let mut message = wa::Message::default();
    message.extended_text_message = MessageField::some(extended);
    let parsed = link_preview(&message).unwrap();
    assert_eq!(parsed.preview.url, "https://example.com");
    assert_eq!(parsed.preview.title.as_deref(), Some("Example"));
    assert_eq!(
        parsed.preview.description.as_deref(),
        Some("An example page")
    );
    assert_eq!(parsed.thumbnail, Some(vec![9, 8, 7]));
    assert_eq!(link_preview(&wa::Message::text("plain")), None);
}

#[test]
fn reads_quotes() {
    let mut context = wa::ContextInfo::default();
    context.stanza_id = Some("ORIG".into());
    context.participant = Some("15551234567@s.whatsapp.net".into());
    context.quoted_message = MessageField::some(wa::Message::text("the  original\ntext"));
    let reply = wa::Message::text_with_context("reply", context);
    assert_eq!(
        quote(&reply),
        Some((
            "ORIG".into(),
            Some("15551234567@s.whatsapp.net".into()),
            "the original text".into()
        ))
    );
    assert_eq!(quote(&wa::Message::text("plain")), None);
}

#[test]
fn classifies_reactions_edits_and_revokes() {
    let mut reaction = wa::message::ReactionMessage::default();
    reaction.key = key("T1");
    reaction.text = Some("👍".into());
    let mut message = wa::Message::default();
    message.reaction_message = MessageField::some(reaction);
    assert_eq!(
        classify(&message),
        Content::Reaction {
            target: "T1".into(),
            emoji: "👍".into()
        }
    );

    let mut edit = wa::message::ProtocolMessage::default();
    edit.key = key("T2");
    edit.r#type = Some(wa::message::protocol_message::Type::MESSAGE_EDIT);
    edit.edited_message = MessageField::some(wa::Message::text("fixed"));
    let mut message = wa::Message::default();
    message.protocol_message = MessageField::some(edit);
    assert_eq!(
        classify(&message),
        Content::Edit {
            target: "T2".into(),
            body: "fixed".into()
        }
    );

    let mut revoke = wa::message::ProtocolMessage::default();
    revoke.key = key("T3");
    revoke.r#type = Some(wa::message::protocol_message::Type::REVOKE);
    let mut message = wa::Message::default();
    message.protocol_message = MessageField::some(revoke);
    assert_eq!(
        classify(&message),
        Content::Revoke {
            target: "T3".into()
        }
    );
}

#[test]
fn converts_mute_timestamps() {
    assert_eq!(muted_until(Some(false), Some(5_000)), None);
    assert_eq!(muted_until(None, None), None);
    assert_eq!(
        muted_until(Some(true), Some(1_700_000_000_999)),
        Some(1_700_000_000)
    );
    assert_eq!(muted_until(Some(true), Some(-1)), Some(MUTED_FOREVER));
    assert_eq!(muted_until(Some(true), None), Some(MUTED_FOREVER));
    assert_eq!(history_muted_until(Some(0)), None);
    assert_eq!(history_muted_until(Some(u64::MAX)), Some(MUTED_FOREVER));
    assert_eq!(
        history_muted_until(Some(1_700_000_000)),
        Some(1_700_000_000)
    );
    assert_eq!(
        history_muted_until(Some(1_700_000_000_000)),
        Some(1_700_000_000)
    );
}

#[test]
fn redacts_and_suppresses_notifications() {
    let mut chat = ChatSummary {
        id: ChatId::new("1@s.whatsapp.net"),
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
        ephemeral_expiration: 0,
        pinned_message_id: None,
        pinned_until: None,
        favorite: false,
        locked: false,
        label_ids: Vec::new(),
    };
    let kind = MessageKind::Text("secret".into());
    let mut settings = AppSettings::default();
    let body = |s: &AppSettings, c: &ChatSummary, who| notification_body(s, c, who, &kind, 100);

    assert_eq!(body(&settings, &chat, None).as_deref(), Some("secret"));
    assert_eq!(
        body(&settings, &chat, Some("Bo")).as_deref(),
        Some("Bo: secret")
    );
    settings.notification_preview = false;
    assert_eq!(
        body(&settings, &chat, Some("Bo")).as_deref(),
        Some("New message")
    );
    chat.muted_until = Some(MUTED_FOREVER);
    assert_eq!(body(&settings, &chat, None), None);
    chat.muted_until = Some(50);
    assert!(body(&settings, &chat, None).is_some(), "mute expired");
    settings.notifications_enabled = false;
    assert_eq!(body(&settings, &chat, None), None);
}

#[test]
fn converts_poll_creation_variants_and_quizzes() {
    let mut option_yes = wa::message::poll_creation_message::Option::default();
    option_yes.option_name = Some("Yes".into());
    let mut option_no = wa::message::poll_creation_message::Option::default();
    option_no.option_name = Some("No".into());
    let mut poll = wa::message::PollCreationMessage::default();
    poll.name = Some("Lunch?".into());
    poll.options = vec![option_yes.clone(), option_no.clone()];
    poll.selectable_options_count = Some(2);
    let mut message = wa::Message::default();
    message.poll_creation_message = MessageField::some(poll.clone());
    let Content::Message {
        kind:
            MessageKind::Poll {
                question,
                options,
                selectable_count,
                is_quiz,
                correct_option,
                votes,
            },
        ..
    } = classify(&message)
    else {
        panic!("expected poll");
    };
    assert_eq!(question, "Lunch?");
    assert_eq!(
        options,
        vec![
            crate::domain::PollOption { name: "Yes".into() },
            crate::domain::PollOption { name: "No".into() },
        ]
    );
    assert_eq!(selectable_count, 2);
    assert!(!is_quiz);
    assert_eq!(correct_option, None);
    assert!(votes.is_empty());

    poll.poll_type = Some(wa::message::PollType::QUIZ);
    poll.correct_answer = MessageField::some(option_yes.clone());
    poll.selectable_options_count = Some(1);
    let mut v3 = wa::Message::default();
    v3.poll_creation_message_v3 = MessageField::some(poll.clone());
    let Content::Message {
        kind:
            MessageKind::Poll {
                is_quiz,
                correct_option,
                selectable_count,
                ..
            },
        ..
    } = classify(&v3)
    else {
        panic!("expected quiz");
    };
    assert!(is_quiz);
    assert_eq!(correct_option.as_deref(), Some("Yes"));
    assert_eq!(selectable_count, 1);

    let mut inner = wa::Message::default();
    inner.poll_creation_message_v3 = MessageField::some(poll.clone());
    let mut wrapper = wa::message::FutureProofMessage::default();
    wrapper.message = MessageField::some(inner);
    let mut v4 = wa::Message::default();
    v4.poll_creation_message_v4 = MessageField::some(wrapper);
    assert!(matches!(
        classify(&v4),
        Content::Message {
            kind: MessageKind::Poll { is_quiz: true, .. },
            ..
        }
    ));
    let mut v6 = wa::Message::default();
    v6.poll_creation_message_v6 = MessageField::some(poll);
    assert!(matches!(
        classify(&v6),
        Content::Message {
            kind: MessageKind::Poll { is_quiz: true, .. },
            ..
        }
    ));
}

#[test]
fn classifies_poll_updates_and_event_responses() {
    let mut poll_update = wa::message::PollUpdateMessage::default();
    poll_update.poll_creation_message_key = key("POLL1");
    let mut vote = wa::message::PollEncValue::default();
    vote.enc_payload = Some(vec![1, 2, 3]);
    vote.enc_iv = Some(vec![4; 12]);
    poll_update.vote = MessageField::some(vote);
    let mut message = wa::Message::default();
    message.poll_update_message = MessageField::some(poll_update);
    assert_eq!(
        classify(&message),
        Content::PollVote {
            target: "POLL1".into(),
            enc_payload: vec![1, 2, 3],
            enc_iv: vec![4; 12],
        }
    );

    let mut response = wa::message::EncEventResponseMessage::default();
    response.event_creation_message_key = key("EVT1");
    response.enc_payload = Some(vec![5, 6]);
    response.enc_iv = Some(vec![7; 12]);
    let mut message = wa::Message::default();
    message.enc_event_response_message = MessageField::some(response);
    assert_eq!(
        classify(&message),
        Content::EventResponse {
            target: "EVT1".into(),
            enc_payload: vec![5, 6],
            enc_iv: vec![7; 12],
        }
    );
}

#[test]
fn converts_events_locations_contacts_and_group_invites() {
    let mut location = wa::message::LocationMessage::default();
    location.degrees_latitude = Some(4.711);
    location.degrees_longitude = Some(-74.0721);
    location.name = Some("Bogotá".into());
    let mut event = wa::message::EventMessage::default();
    event.name = Some("Launch".into());
    event.description = Some("Demo day".into());
    event.start_time = Some(1_700_000_000);
    event.end_time = Some(1_700_003_600);
    event.extra_guests_allowed = Some(true);
    event.location = MessageField::some(location.clone());
    let mut message = wa::Message::default();
    message.event_message = MessageField::some(event);
    let Content::Message {
        kind:
            MessageKind::Event {
                name,
                description,
                start_time,
                end_time,
                location_name,
                extra_guests_allowed,
                ..
            },
        ..
    } = classify(&message)
    else {
        panic!("expected event");
    };
    assert_eq!(name, "Launch");
    assert_eq!(description.as_deref(), Some("Demo day"));
    assert_eq!(start_time, 1_700_000_000);
    assert_eq!(end_time, Some(1_700_003_600));
    assert_eq!(location_name.as_deref(), Some("Bogotá"));
    assert!(extra_guests_allowed);

    let mut invite = wa::message::EventInviteMessage::default();
    invite.event_title = Some("Picnic".into());
    invite.start_time = Some(1_700_000_000);
    invite.caption = Some("Bring snacks".into());
    invite.location_name = Some("Park".into());
    invite.call_link = Some("https://meet.example/picnic".into());
    let mut message = wa::Message::default();
    message.event_invite_message = MessageField::some(invite);
    let Content::Message {
        kind:
            MessageKind::Event {
                name,
                description,
                location_name,
                join_link,
                ..
            },
        ..
    } = classify(&message)
    else {
        panic!("expected event invite");
    };
    assert_eq!(name, "Picnic");
    assert_eq!(description.as_deref(), Some("Bring snacks"));
    assert_eq!(location_name.as_deref(), Some("Park"));
    assert_eq!(join_link.as_deref(), Some("https://meet.example/picnic"));

    let mut message = wa::Message::default();
    message.location_message = MessageField::some(location);
    assert!(matches!(
        classify(&message),
        Content::Message {
            kind: MessageKind::Location {
                latitude,
                longitude,
                name: Some(name),
                live: false,
                ..
            },
            ..
        } if (latitude - 4.711).abs() < 1e-9
            && (longitude + 74.0721).abs() < 1e-9
            && name == "Bogotá"
    ));
    let mut live = wa::message::LiveLocationMessage::default();
    live.degrees_latitude = Some(1.0);
    live.degrees_longitude = Some(2.0);
    let mut message = wa::Message::default();
    message.live_location_message = MessageField::some(live);
    assert!(matches!(
        classify(&message),
        Content::Message {
            kind: MessageKind::Location { live: true, .. },
            ..
        }
    ));

    let mut contact = wa::message::ContactMessage::default();
    contact.display_name = Some("Ada".into());
    contact.vcard = Some(
        "BEGIN:VCARD\r\nVERSION:3.0\r\nFN:Ada\r\nTEL;TYPE=CELL:+1 555 123 4567\r\nEND:VCARD\r\n"
            .into(),
    );
    let mut message = wa::Message::default();
    message.contact_message = MessageField::some(contact.clone());
    let Content::Message {
        kind: MessageKind::ContactCard { contacts },
        ..
    } = classify(&message)
    else {
        panic!("expected contact");
    };
    assert_eq!(contacts.len(), 1);
    assert_eq!(contacts[0].display_name, "Ada");
    assert_eq!(contacts[0].phones, vec!["15551234567"]);

    let mut array = wa::message::ContactsArrayMessage::default();
    array.display_name = Some("Team".into());
    array.contacts = vec![contact];
    let mut message = wa::Message::default();
    message.contacts_array_message = MessageField::some(array);
    assert!(matches!(
        classify(&message),
        Content::Message {
            kind: MessageKind::ContactCard { contacts },
            ..
        } if contacts.len() == 1
    ));

    let mut group = wa::message::GroupInviteMessage::default();
    group.group_jid = Some("123@g.us".into());
    group.group_name = Some("Team".into());
    group.invite_code = Some("CODE".into());
    group.invite_expiration = Some(1_700_000_000);
    group.caption = Some("Join us".into());
    let mut message = wa::Message::default();
    message.group_invite_message = MessageField::some(group);
    assert_eq!(
        classify(&message),
        Content::Message {
            kind: MessageKind::GroupInvite {
                group_jid: "123@g.us".into(),
                group_name: "Team".into(),
                invite_code: "CODE".into(),
                expiration: Some(1_700_000_000),
                caption: Some("Join us".into()),
            },
            view_once: false,
        }
    );
}

#[test]
fn reads_message_secret_only_when_thirty_two_bytes() {
    let mut context = wa::MessageContextInfo::default();
    context.message_secret = Some(vec![3u8; 32]);
    let mut message = wa::Message::text("hi");
    message.message_context_info = MessageField::some(context.clone());
    assert_eq!(message_secret(&message), Some(vec![3u8; 32]));
    context.message_secret = Some(vec![3u8; 16]);
    let mut bad = wa::Message::text("hi");
    bad.message_context_info = MessageField::some(context);
    assert_eq!(message_secret(&bad), None);
}

#[test]
fn parses_call_log_messages_and_formats_durations() {
    use wa::message::call_log_message::CallOutcome as ProtoOutcome;
    let build = |outcome: Option<ProtoOutcome>,
                 is_video: bool,
                 duration_secs: Option<i64>,
                 participants: usize| {
        let mut log = wa::message::CallLogMessage::default();
        log.is_video = Some(is_video);
        log.call_outcome = outcome;
        log.duration_secs = duration_secs;
        log.participants = (0..participants)
            .map(|index| {
                let mut participant = wa::message::call_log_message::CallParticipant::default();
                participant.jid = Some(format!("1555000{index}@s.whatsapp.net"));
                participant
            })
            .collect();
        let mut message = wa::Message::default();
        message.call_log_messsage = MessageField::some(log);
        message
    };
    let kind_of_call = |message: &wa::Message| match classify(message) {
        Content::Message {
            kind: kind @ MessageKind::Call { .. },
            view_once: false,
        } => kind,
        other => panic!("expected call message, got {other:?}"),
    };
    let connected = kind_of_call(&build(Some(ProtoOutcome::CONNECTED), false, Some(75), 1));
    assert_eq!(connected, MessageKind::Call {
        call_id: None,
        is_video: false,
        is_group: false,
        outcome: CallOutcome::Connected,
        duration_secs: Some(75),
    });
    assert_eq!(connected.preview(), "Voice call · 1m 15s");
    let accepted = kind_of_call(&build(Some(ProtoOutcome::ACCEPTED_ELSEWHERE), true, Some(0), 3));
    assert_eq!(accepted, MessageKind::Call {
        call_id: None,
        is_video: true,
        is_group: true,
        outcome: CallOutcome::AcceptedElsewhere,
        duration_secs: None,
    });
    assert_eq!(accepted.preview(), "Group video call · Answered on another device");
    let missed = kind_of_call(&build(Some(ProtoOutcome::MISSED), false, None, 0));
    assert_eq!(missed.preview(), "Missed voice call");
    for (proto, expected) in [
        (ProtoOutcome::MISSED, CallOutcome::Missed),
        (ProtoOutcome::SILENCED_BY_DND, CallOutcome::Silenced),
        (ProtoOutcome::SILENCED_UNKNOWN_CALLER, CallOutcome::Silenced),
        (ProtoOutcome::FAILED, CallOutcome::Unavailable),
        (ProtoOutcome::REJECTED, CallOutcome::Declined),
        (ProtoOutcome::ONGOING, CallOutcome::Ongoing),
    ] {
        assert!(matches!(
            kind_of_call(&build(Some(proto), false, None, 1)),
            MessageKind::Call { outcome, .. } if outcome == expected
        ));
    }
    assert!(matches!(
        kind_of_call(&build(None, false, None, 1)),
        MessageKind::Call { outcome: CallOutcome::Missed, .. }
    ));
    let video = kind_of_call(&build(Some(ProtoOutcome::CONNECTED), true, Some(3600), 1));
    assert_eq!(video.preview(), "Video call · 1h 0m");
    assert_eq!(
        kind_of_call(&build(Some(ProtoOutcome::CONNECTED), true, None, 1)).preview(),
        "Video call"
    );
    assert_eq!(
        kind_of_call(&build(
            Some(ProtoOutcome::ACCEPTED_ELSEWHERE),
            false,
            Some(160),
            1
        ))
        .preview(),
        "Voice call · 2m 40s"
    );
    assert_eq!(crate::domain::format_call_duration(0), "0s");
    assert_eq!(crate::domain::format_call_duration(45), "45s");
    assert_eq!(crate::domain::format_call_duration(60), "1m");
    assert_eq!(crate::domain::format_call_duration(75), "1m 15s");
    assert_eq!(crate::domain::format_call_duration(3720), "1h 2m");
}
