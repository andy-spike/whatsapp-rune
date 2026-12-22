use super::*;
use crate::storage::ChatStore as _;
use crate::whatsapp::test_support::Rig;

#[test]
fn location_builds_optimistic_row_raw_payload_and_reply_context() {
    let rig = Rig::new();
    let chat = ChatId::new("15550001111@s.whatsapp.net");
    let original = MessageItem {
        id: MessageId::new("ORIG"),
        chat_id: chat.clone(),
        sender_id: UserId::new("15550001111@s.whatsapp.net"),
        sender_name: "Ana".into(),
        outgoing: false,
        timestamp: 1_700_000_000,
        seq: 0,
        kind: MessageKind::Text("where are you?".into()),
        reply_to: None,
        reactions: Vec::new(),
        receipt: ReceiptState::Read,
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
    };
    rig.store.upsert_message(&original).unwrap();
    let delivery = location(
        &rig.core,
        LocationRequest {
            chat: chat.clone(),
            latitude: 4.711,
            longitude: -74.0721,
            name: Some("  Office  ".into()),
            address: Some("Calle 1".into()),
            reply_to: Some(MessageId::new("ORIG")),
            reply_chat: None,
        },
    )
    .expect("delivery");
    let stored = rig.stored(chat.as_str(), delivery.id.as_str()).unwrap();
    assert_eq!(
        stored.kind,
        MessageKind::Location {
            latitude: 4.711,
            longitude: -74.0721,
            name: Some("Office".into()),
            address: Some("Calle 1".into()),
            live: false,
            live_ended: false,
            live_updated_at: None,
            live_expires_at: None,
        }
    );
    assert_eq!(stored.reply_to.unwrap().message_id, MessageId::new("ORIG"));
    let loc = delivery.message.location_message.as_option().unwrap();
    assert_eq!(loc.degrees_latitude, Some(4.711));
    assert_eq!(loc.degrees_longitude, Some(-74.0721));
    assert_eq!(loc.name.as_deref(), Some("Office"));
    assert_eq!(loc.address.as_deref(), Some("Calle 1"));
    assert_eq!(
        loc.context_info
            .as_option()
            .unwrap()
            .stanza_id
            .as_deref(),
        Some("ORIG")
    );
    let raw = raw_message(&rig.core, &chat, &delivery.id).unwrap();
    assert_eq!(&raw, &delivery.message);

    let forwarded = forward(
        &rig.core,
        &chat,
        std::slice::from_ref(&delivery.id),
        &[ChatId::new("15550002222@s.whatsapp.net")],
    );
    assert_eq!(forwarded.len(), 1);
    let forwarded_item = rig
        .stored("15550002222@s.whatsapp.net", forwarded[0].id.as_str())
        .unwrap();
    assert!(forwarded_item.forwarded);
    assert!(matches!(forwarded_item.kind, MessageKind::Location { .. }));
    assert!(forwarded[0].message.location_message.is_set());
}

#[tokio::test]
async fn location_rejects_invalid_coordinates_and_retries_raw_payload() {
    let rig = Rig::new();
    let chat = ChatId::new("15550001111@s.whatsapp.net");
    assert!(
        location(
            &rig.core,
            LocationRequest {
                chat: chat.clone(),
                latitude: 91.0,
                longitude: 0.0,
                name: None,
                address: None,
                reply_to: None,
                reply_chat: None,
            }
        )
        .is_none()
    );
    let events = rig.events();
    assert!(events.iter().any(|event| matches!(
        event,
        crate::bridge::BackendEvent::Error { message, .. }
            if message.contains("Latitude must be between -90 and 90")
    )));

    let delivery = location(
        &rig.core,
        LocationRequest {
            chat: chat.clone(),
            latitude: 1.0,
            longitude: 2.0,
            name: None,
            address: None,
            reply_to: None,
            reply_chat: None,
        },
    )
    .unwrap();
    super::fail(&rig.core, &chat, &delivery.id, "offline");
    let retried = retry(rig.core.clone(), None, chat.clone(), delivery.id.clone())
        .await
        .expect("retried raw");
    assert!(retried.message.location_message.is_set());
    assert_eq!(
        rig.store
            .get_message(&chat, &delivery.id)
            .unwrap()
            .unwrap()
            .receipt,
        ReceiptState::Pending
    );
}
