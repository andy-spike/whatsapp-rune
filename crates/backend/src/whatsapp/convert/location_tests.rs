use super::*;
use crate::domain::{Coordinates, LocationParseError, parse_location_input};
use whatsapp_rust::waproto::protobuf::MessageField;

fn coords(latitude: f64, longitude: f64) -> Coordinates {
    Coordinates::new(latitude, longitude).unwrap()
}

#[test]
fn parses_coordinates_geo_uris_and_full_map_links() {
    for input in [
        "4.711, -74.0721",
        "4.711 -74.0721",
        "geo:4.711,-74.0721",
        "geo:4.711,-74.0721?z=16",
        "geo:0,0?q=4.711,-74.0721(Bogota)",
        "https://www.google.com/maps/@4.711,-74.0721,17z",
        "https://www.google.com/maps/place/Bogota/@4.711,-74.0721,15z/data=!3m1",
        "https://maps.google.com/?q=4.711,-74.0721",
        "https://www.google.com/maps/search/?api=1&query=4.711%2C-74.0721",
        "https://maps.google.com/?ll=4.711,-74.0721",
        "https://www.openstreetmap.org/#map=16/4.711/-74.0721",
        "https://www.openstreetmap.org/?mlat=4.711&mlon=-74.0721#map=16/4.711/-74.0721",
        "https://www.openstreetmap.org/4.711/-74.0721",
        "https://maps.apple.com/?ll=4.711,-74.0721",
        "https://maps.apple.com/?q=4.711,-74.0721",
        "https://maps.apple.com/place?coordinate=4.711,-74.0721",
    ] {
        assert_eq!(
            parse_location_input(input),
            Ok(coords(4.711, -74.0721)),
            "failed for {input}"
        );
    }
    assert_eq!(
        parse_location_input("  -33.8688, 151.2093 "),
        Ok(coords(-33.8688, 151.2093))
    );
}

#[test]
fn rejects_short_links_unsupported_links_and_invalid_values() {
    for input in [
        "https://maps.app.goo.gl/abc123",
        "https://goo.gl/maps/abc123",
        "https://g.co/kgs/abc123",
        "https://osm.org/go/abc123",
        "maps.app.goo.gl/abc123",
    ] {
        assert_eq!(
            parse_location_input(input),
            Err(LocationParseError::ShortLink),
            "failed for {input}"
        );
    }
    assert_eq!(
        parse_location_input("https://example.com/4.711,-74.0721"),
        Err(LocationParseError::UnsupportedLink)
    );
    assert_eq!(
        parse_location_input("https://www.google.com/maps/search/cafes"),
        Err(LocationParseError::InvalidCoordinates)
    );
    assert_eq!(
        parse_location_input("95, 10"),
        Err(LocationParseError::OutOfRange)
    );
    assert_eq!(
        parse_location_input("10, 185"),
        Err(LocationParseError::OutOfRange)
    );
    assert_eq!(
        parse_location_input("   "),
        Err(LocationParseError::Empty)
    );
    assert_eq!(
        parse_location_input("not a place"),
        Err(LocationParseError::InvalidCoordinates)
    );
    assert!(LocationParseError::ShortLink.message().contains("Short map links"));
    assert_eq!(
        coords(4.711, -74.0721).formatted(),
        "4.71100, -74.07210"
    );
    assert!(coords(4.711, -74.0721).maps_url().contains("mlat=4.711000"));
}

#[test]
fn location_kind_deserializes_old_rows_with_live_defaults() {
    let old = r#"{"Location":{"latitude":1.5,"longitude":2.5,"name":"Park","live":true}}"#;
    let kind: MessageKind = serde_json::from_str(old).unwrap();
    assert_eq!(
        kind,
        MessageKind::Location {
            latitude: 1.5,
            longitude: 2.5,
            name: Some("Park".into()),
            address: None,
            live: true,
            live_ended: false,
            live_updated_at: None,
            live_expires_at: None,
        }
    );
}

#[test]
fn classifies_live_location_updates_and_cancel() {
    let mut live = wa::message::LiveLocationMessage::default();
    live.degrees_latitude = Some(1.0);
    live.degrees_longitude = Some(2.0);
    let mut updated = wa::Message::default();
    updated.live_location_message = MessageField::some(live);
    let mut protocol = wa::message::ProtocolMessage::default();
    protocol.r#type = Some(wa::message::protocol_message::Type::MessageEdit);
    let mut key = wa::MessageKey::default();
    key.id = Some("LIVE1".into());
    protocol.key = MessageField::some(key);
    protocol.edited_message = MessageField::some(updated);
    let mut message = wa::Message::default();
    message.protocol_message = MessageField::some(protocol);
    assert_eq!(
        classify(&message),
        Content::LiveLocationUpdate {
            target: "LIVE1".into(),
            latitude: 1.0,
            longitude: 2.0,
        }
    );

    let mut cancel = wa::message::RequestLocationUpdateMessage::default();
    let mut key = wa::MessageKey::default();
    key.id = Some("LIVE1".into());
    cancel.key = MessageField::some(key);
    cancel.update_type = Some(wa::message::request_location_update_message::UpdateType::Cancel);
    let mut message = wa::Message::default();
    message.request_location_update_message = MessageField::some(cancel);
    assert_eq!(
        classify(&message),
        Content::LiveLocationEnded {
            target: "LIVE1".into(),
        }
    );
}

#[test]
fn converts_ptv_and_album_child_and_keeps_old_video_rows_compatible() {
    let mut video = wa::message::VideoMessage::default();
    video.mimetype = Some("video/mp4".into());
    video.seconds = Some(4);
    let mut message = wa::Message::default();
    message.ptv_message = MessageField::some(video.clone());
    assert!(matches!(
        classify(&message),
        Content::Message {
            kind: MessageKind::Video { ptv: true, .. },
            ..
        }
    ));
    let mut normal = wa::Message::default();
    normal.video_message = MessageField::some(video);
    assert!(matches!(
        classify(&normal),
        Content::Message {
            kind: MessageKind::Video { ptv: false, .. },
            ..
        }
    ));
    let old = r#"{"Video":{"media":{"mime_type":"video/mp4","size_bytes":null,"width":null,"height":null,"local_path":null,"thumbnail_path":null,"status":"NotDownloaded","remote_ref":null},"caption":null,"duration_secs":null,"gif_playback":false}}"#;
    let kind: MessageKind = serde_json::from_str(old).unwrap();
    assert!(matches!(kind, MessageKind::Video { ptv: false, .. }));

    let mut inner = wa::Message::default();
    let mut image = wa::message::ImageMessage::default();
    image.mimetype = Some("image/jpeg".into());
    image.caption = Some("album".into());
    inner.image_message = MessageField::some(image);
    let mut parent = wa::MessageKey::default();
    parent.id = Some("PARENT".into());
    parent.from_me = Some(true);
    let wrapped = whatsapp_rust::wacore::proto_helpers::wrap_as_album_child(inner, parent);
    assert_eq!(
        wrapped
            .message_context_info
            .as_option()
            .and_then(|ctx| ctx.message_association.as_option())
            .and_then(|assoc| assoc.parent_message_key.as_option())
            .and_then(|key| key.id.as_deref()),
        Some("PARENT")
    );
    assert!(matches!(
        classify(&wrapped),
        Content::Message {
            kind: MessageKind::Image { caption: Some(caption), .. },
            ..
        } if caption == "album"
    ));
}

#[test]
fn rejects_non_finite_and_out_of_range_coordinates() {
    let bad_pairs = [
        (f64::NAN, 0.0),
        (0.0, f64::NAN),
        (f64::INFINITY, 10.0),
        (10.0, f64::NEG_INFINITY),
        (90.1, 0.0),
        (-90.1, 0.0),
        (0.0, 180.1),
        (0.0, -180.1),
    ];

    for (lat, lon) in bad_pairs {
        let mut loc = wa::message::LocationMessage::default();
        loc.degrees_latitude = Some(lat);
        loc.degrees_longitude = Some(lon);
        let mut msg = wa::Message::default();
        msg.location_message = MessageField::some(loc);
        assert_eq!(
            classify(&msg),
            Content::Message {
                kind: MessageKind::Unsupported,
                view_once: false,
            },
            "expected Unsupported for LocationMessage ({lat}, {lon})"
        );

        let mut live = wa::message::LiveLocationMessage::default();
        live.degrees_latitude = Some(lat);
        live.degrees_longitude = Some(lon);
        let mut live_msg = wa::Message::default();
        live_msg.live_location_message = MessageField::some(live.clone());
        assert_eq!(
            classify(&live_msg),
            Content::Message {
                kind: MessageKind::Unsupported,
                view_once: false,
            },
            "expected Unsupported for LiveLocationMessage ({lat}, {lon})"
        );

        let mut edited = wa::Message::default();
        edited.live_location_message = MessageField::some(live);
        let mut protocol = wa::message::ProtocolMessage::default();
        protocol.r#type = Some(wa::message::protocol_message::Type::MessageEdit);
        let mut key = wa::MessageKey::default();
        key.id = Some("LIVE-BAD".into());
        protocol.key = MessageField::some(key);
        protocol.edited_message = MessageField::some(edited);
        let mut upd = wa::Message::default();
        upd.protocol_message = MessageField::some(protocol);
        assert_eq!(
            classify(&upd),
            Content::Ignore,
            "expected Ignore for LiveLocationUpdate ({lat}, {lon})"
        );
    }
}
