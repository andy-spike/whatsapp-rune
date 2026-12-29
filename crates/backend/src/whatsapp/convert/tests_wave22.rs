use whatsapp_rust::waproto::protobuf::MessageField;

use super::*;

fn key(id: &str) -> MessageField<wa::MessageKey> {
    let mut key = wa::MessageKey::default();
    key.id = Some(id.into());
    MessageField::some(key)
}

#[test]
fn converts_multiselect_polls_media_edits_event_edits_and_scheduled_envelopes() {
    let mut poll = wa::message::PollCreationMessage::default();
    poll.name = Some("Pick?".into());
    poll.selectable_options_count = Some(0);
    let mut msg = wa::Message::default();
    msg.poll_creation_message = MessageField::some(poll.clone());
    assert!(matches!(
        classify(&msg),
        Content::Message {
            kind: MessageKind::Poll { selectable_count: 0, .. },
            ..
        }
    ));
    poll.selectable_options_count = None;
    msg.poll_creation_message = MessageField::some(poll);
    assert!(matches!(
        classify(&msg),
        Content::Message {
            kind: MessageKind::Poll { selectable_count: 0, .. },
            ..
        }
    ));

    let wrap_edit = |target: &str, edited: wa::Message| {
        let mut proto = wa::message::ProtocolMessage::default();
        proto.key = key(target);
        proto.r#type = Some(wa::message::protocol_message::Type::MESSAGE_EDIT);
        proto.edited_message = MessageField::some(edited);
        let mut outer = wa::Message::default();
        outer.protocol_message = MessageField::some(proto);
        outer
    };
    let mut img = wa::message::ImageMessage::default();
    img.mimetype = Some("image/jpeg".into());
    let mut inner = wa::Message::default();
    inner.image_message = MessageField::some(img);
    assert!(matches!(
        classify(&wrap_edit("IMG1", inner)),
        Content::Edit {
            target,
            body,
            edited_kind: Some(MessageKind::Image { caption: None, .. }),
        } if target == "IMG1" && body.is_empty()
    ));

    let mut vid = wa::message::VideoMessage::default();
    vid.mimetype = Some("video/mp4".into());
    vid.caption = Some("clip".into());
    let mut inner = wa::Message::default();
    inner.video_message = MessageField::some(vid);
    assert!(matches!(
        classify(&wrap_edit("VID1", inner)),
        Content::Edit {
            target,
            body,
            edited_kind: Some(MessageKind::Video { caption: Some(c), .. }),
        } if target == "VID1" && body == "clip" && c == "clip"
    ));

    let mut doc = wa::message::DocumentMessage::default();
    doc.file_name = Some("notes.pdf".into());
    doc.caption = Some("updated".into());
    let mut inner = wa::Message::default();
    inner.document_message = MessageField::some(doc);
    assert!(matches!(
        classify(&wrap_edit("DOC1", inner)),
        Content::Edit {
            target,
            body,
            edited_kind: Some(MessageKind::Document { caption: Some(c), .. }),
        } if target == "DOC1" && body == "updated" && c == "updated"
    ));

    let mut event = wa::message::EventMessage::default();
    event.name = Some("Canceled Sync".into());
    event.is_canceled = Some(true);
    let mut inner = wa::Message::default();
    inner.event_message = MessageField::some(event);
    assert!(matches!(
        classify(&wrap_edit("EV1", inner)),
        Content::EventEdit {
            target,
            kind: MessageKind::Event { name, canceled: true, .. },
        } if target == "EV1" && name == "Canceled Sync"
    ));

    let mut reveal = wa::message::ConditionalRevealMessage::default();
    reveal.conditional_reveal_message_type = Some(
        wa::message::conditional_reveal_message::ConditionalRevealMessageType::SCHEDULED_MESSAGE,
    );
    reveal.reveal_key_id = Some("rk-test".into());
    reveal.enc_iv = Some(vec![0x5a; 12]);
    reveal.enc_payload = Some(vec![
        0x8d, 0x33, 0x8c, 0x3b, 0xcb, 0x28, 0x6b, 0x3e, 0x8b, 0xa2, 0xda, 0x1a, 0x3e, 0x1a,
        0x8e, 0xa7, 0xf4, 0x69, 0x99, 0x6d, 0xd3,
    ]);
    let mut sealed = wa::Message::default();
    sealed.conditional_reveal_message = MessageField::some(reveal);
    assert_eq!(
        classify(&sealed),
        Content::ScheduledEnvelope {
            reveal_key_id: "rk-test".into(),
        }
    );
}
