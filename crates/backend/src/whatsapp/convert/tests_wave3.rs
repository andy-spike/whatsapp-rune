use whatsapp_rust::waproto::protobuf::{Message as _, MessageField};

use super::*;

#[test]
fn ignores_empty_and_control_only_messages() {
    assert_eq!(classify(&wa::Message::default()), Content::Ignore);

    let mut skd = wa::Message::default();
    skd.sender_key_distribution_message =
        MessageField::some(wa::message::SenderKeyDistributionMessage::default());
    assert_eq!(classify(&skd), Content::Ignore);

    let mut ctx_only = wa::Message::default();
    ctx_only.message_context_info = MessageField::some(wa::MessageContextInfo::default());
    assert_eq!(classify(&ctx_only), Content::Ignore);

    let mut fast_skd = wa::Message::default();
    fast_skd.fast_ratchet_key_sender_key_distribution_message =
        MessageField::some(wa::message::SenderKeyDistributionMessage::default());
    fast_skd.message_context_info = MessageField::some(wa::MessageContextInfo::default());
    assert_eq!(classify(&fast_skd), Content::Ignore);

    let mut chat_meta = wa::Message::default();
    let mut chat = wa::message::Chat::default();
    chat.display_name = Some("Thread".into());
    chat_meta.chat = MessageField::some(chat);
    assert_eq!(classify(&chat_meta), Content::Ignore);

    let mut call_meta = wa::Message::default();
    let mut call = wa::message::Call::default();
    call.call_key = Some(vec![1, 2, 3]);
    call_meta.call = MessageField::some(call);
    assert_eq!(classify(&call_meta), Content::Ignore);
}

#[test]
fn retains_unrecognized_user_payload_fields_as_unsupported() {
    let mut album = wa::message::AlbumMessage::default();
    album.expected_image_count = Some(3);
    let mut message = wa::Message::default();
    message.album_message = MessageField::some(album);
    message.message_context_info = MessageField::some(wa::MessageContextInfo::default());
    assert_eq!(
        classify(&message),
        Content::Message {
            kind: MessageKind::Unsupported,
            view_once: false,
        }
    );

    let mut wrapper = wa::message::FutureProofMessage::default();
    wrapper.message = MessageField::some(message);
    let mut view_once = wa::Message::default();
    view_once.view_once_message_v2 = MessageField::some(wrapper);
    assert_eq!(
        classify(&view_once),
        Content::Message {
            kind: MessageKind::Unsupported,
            view_once: true,
        }
    );

    let mut vpc = wa::Message::default();
    vpc.vpc_request_message = MessageField::some(wa::message::VpcRequestMessage::default());
    let encoded = vpc.encode_to_vec();
    assert!(!encoded.is_empty());
    let decoded = whatsapp_rust::waproto::codec::message_decode(&encoded).unwrap();
    assert_eq!(
        classify(&decoded),
        Content::Message {
            kind: MessageKind::Unsupported,
            view_once: false,
        }
    );
}

#[test]
fn unknown_wire_field_tag_is_skipped_by_waproto_090_decoder() {
    let mut raw = Vec::new();
    let tag: u64 = (999 << 3) | 2;
    let mut value = tag;
    while value >= 0x80 {
        raw.push((value as u8) | 0x80);
        value >>= 7;
    }
    raw.push(value as u8);
    let payload = b"future";
    raw.push(payload.len() as u8);
    raw.extend_from_slice(payload);

    let decoded = whatsapp_rust::waproto::codec::message_decode(&raw).unwrap();
    assert_eq!(decoded.encoded_len(), 0);
    assert_eq!(classify(&decoded), Content::Ignore);
}
