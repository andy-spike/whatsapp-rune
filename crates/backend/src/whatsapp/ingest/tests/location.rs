use crate::whatsapp::test_support::*;

fn live_message(latitude: f64, longitude: f64) -> wa::Message {
    let mut live = wa::message::LiveLocationMessage::default();
    live.degrees_latitude = Some(latitude);
    live.degrees_longitude = Some(longitude);
    let mut message = wa::Message::default();
    message.live_location_message = MessageField::some(live);
    message
}

fn cancel_message(target: &str) -> wa::Message {
    let mut cancel = wa::message::RequestLocationUpdateMessage::default();
    let mut key = wa::MessageKey::default();
    key.id = Some(target.into());
    cancel.key = MessageField::some(key);
    cancel.update_type = Some(wa::message::request_location_update_message::UpdateType::Cancel);
    let mut message = wa::Message::default();
    message.request_location_update_message = MessageField::some(cancel);
    message
}

#[test]
fn live_location_updates_same_message_and_cancel_marks_ended() {
    let rig = Rig::new();
    let chat = ANA;
    rig.receive_at(dm("LIVE1"), 100, live_message(1.0, 2.0));
    let stored = rig.stored(chat, "LIVE1").unwrap();
    assert!(matches!(
        stored.kind,
        MessageKind::Location {
            live: true,
            live_ended: false,
            live_updated_at: Some(100),
            ..
        }
    ));

    rig.receive_at(dm("LIVE1"), 120, live_message(3.0, 4.0));
    let stored = rig.stored(chat, "LIVE1").unwrap();
    let MessageKind::Location {
        latitude,
        longitude,
        live: true,
        live_ended: false,
        live_updated_at: Some(120),
        ..
    } = stored.kind
    else {
        panic!("expected updated live location");
    };
    assert_eq!((latitude, longitude), (3.0, 4.0));
    assert_eq!(
        rig.store
            .list_messages(&ChatId::new(chat), None, 10)
            .unwrap()
            .len(),
        1
    );

    rig.receive_at(dm("END1"), 130, cancel_message("LIVE1"));
    let stored = rig.stored(chat, "LIVE1").unwrap();
    assert!(matches!(
        stored.kind,
        MessageKind::Location {
            latitude,
            longitude,
            live: true,
            live_ended: true,
            ..
        } if latitude == 3.0 && longitude == 4.0
    ));
}

#[test]
fn edit_protocol_with_live_location_updates_target_message() {
    let rig = Rig::new();
    let chat = ANA;
    rig.receive_at(dm("LIVE2"), 100, live_message(1.0, 2.0));
    let mut live = wa::message::LiveLocationMessage::default();
    live.degrees_latitude = Some(5.0);
    live.degrees_longitude = Some(6.0);
    let mut inner = wa::Message::default();
    inner.live_location_message = MessageField::some(live);
    let mut protocol = wa::message::ProtocolMessage::default();
    protocol.r#type = Some(wa::message::protocol_message::Type::MessageEdit);
    let mut key = wa::MessageKey::default();
    key.id = Some("LIVE2".into());
    protocol.key = MessageField::some(key);
    protocol.edited_message = MessageField::some(inner);
    let mut message = wa::Message::default();
    message.protocol_message = MessageField::some(protocol);
    rig.receive_at(dm("UPD2"), 150, message);
    let stored = rig.stored(chat, "LIVE2").unwrap();
    assert!(matches!(
        stored.kind,
        MessageKind::Location {
            latitude,
            longitude,
            live: true,
            live_updated_at: Some(150),
            ..
        } if latitude == 5.0 && longitude == 6.0
    ));
}
