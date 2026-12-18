use crate::whatsapp::test_support::*;
use crate::whatsapp::{ingest, jid};

#[test]
fn status_broadcast_ingests_statuses_without_creating_chats_and_handles_revoke_mute() {
    use whatsapp_rust::Timestamp;
    use whatsapp_rust::types::events::UserStatusMuteUpdate;

    let rig = Rig::new();
    let mut ext = wa::message::ExtendedTextMessage::default();
    ext.text = Some("Hello status".into());
    ext.background_argb = Some(0xFF1E6E4F);
    ext.font = Some(wa::message::extended_text_message::FontType::SYSTEM_BOLD);
    let mut text_status = wa::Message::default();
    text_status.extended_text_message = MessageField::some(ext);
    rig.receive(
        Incoming {
            id: "S1",
            chat: "status@broadcast",
            sender: "999@lid",
            sender_alt: Some(ANA),
            from_me: false,
        },
        text_status,
    );
    let events = rig.events();
    let groups = events
        .iter()
        .find_map(|event| match event {
            BackendEvent::StatusesLoaded(groups) => Some(groups.clone()),
            _ => None,
        })
        .expect("statuses loaded");
    assert_eq!(groups.len(), 1);
    assert_eq!(groups[0].author.as_str(), ANA);
    assert_eq!(groups[0].author_name, "Ana");
    assert_eq!(groups[0].unviewed_count, 1);
    assert!(rig.store.list_chats(ChatFilter::All).unwrap().is_empty());
    assert!(
        rig.store
            .get_chat(&ChatId::new("status@broadcast"))
            .unwrap()
            .is_none()
    );
    assert!(!events.iter().any(|event| matches!(
        event,
        BackendEvent::ChatUpserted(_) | BackendEvent::MessageUpserted(_)
    )));
    let active = rig.store.list_active_statuses(0).unwrap();
    assert_eq!(active.len(), 1);
    let stored = &active[0];
    assert_eq!(stored.id, MessageId::new("S1"));
    assert_eq!(stored.wire_author.as_deref(), Some("999@lid"));
    assert!(!stored.outgoing && !stored.viewed);
    assert_eq!(
        stored.content,
        StatusContent::Text {
            text: "Hello status".into(),
            background_argb: 0xFF1E6E4F,
            font: 6,
        }
    );
    assert!(
        rig.store
            .get_status_raw_proto(&stored.id)
            .unwrap()
            .is_some()
    );

    let mut image = wa::message::ImageMessage::default();
    image.mimetype = Some("image/jpeg".into());
    image.file_length = Some(1234);
    image.width = Some(800);
    image.height = Some(600);
    image.direct_path = Some("/direct/image".into());
    image.caption = Some("Sunset".into());
    image.jpeg_thumbnail = Some(vec![0xFF, 0xD8, 0xFF, 0xD9]);
    let mut image_status = wa::Message::default();
    image_status.image_message = MessageField::some(image);
    rig.receive(
        Incoming {
            id: "S2",
            chat: "status@broadcast",
            sender: ANA,
            sender_alt: None,
            from_me: false,
        },
        image_status,
    );
    let mut video = wa::message::VideoMessage::default();
    video.mimetype = Some("video/mp4".into());
    video.file_length = Some(5555);
    video.width = Some(640);
    video.height = Some(360);
    video.direct_path = Some("/direct/video".into());
    video.seconds = Some(12);
    video.caption = Some("Clip".into());
    let mut video_status = wa::Message::default();
    video_status.video_message = MessageField::some(video);
    rig.receive(
        Incoming {
            id: "S3",
            chat: "status@broadcast",
            sender: ANA,
            sender_alt: None,
            from_me: false,
        },
        video_status,
    );
    let active = rig.store.list_active_statuses(0).unwrap();
    let image = active
        .iter()
        .find(|item| item.id.as_str() == "S2")
        .unwrap();
    let StatusContent::Image { media, caption } = &image.content else {
        panic!("image status");
    };
    assert_eq!(media.mime_type, "image/jpeg");
    assert_eq!(media.size_bytes, Some(1234));
    assert_eq!(media.width, Some(800));
    assert_eq!(media.height, Some(600));
    assert_eq!(media.remote_ref.as_deref(), Some("/direct/image"));
    assert_eq!(media.status, MediaStatus::NotDownloaded);
    assert!(media.thumbnail_path.as_ref().is_some_and(|path| path.is_file()));
    assert_eq!(caption.as_deref(), Some("Sunset"));
    let video = active
        .iter()
        .find(|item| item.id.as_str() == "S3")
        .unwrap();
    let StatusContent::Video {
        media,
        caption,
        duration_secs,
    } = &video.content
    else {
        panic!("video status");
    };
    assert_eq!(media.mime_type, "video/mp4");
    assert_eq!(*duration_secs, Some(12));
    assert_eq!(caption.as_deref(), Some("Clip"));
    rig.events();

    let mut mute_action = wa::sync_action_value::UserStatusMuteAction::default();
    mute_action.muted = Some(true);
    let muted_event = UserStatusMuteUpdate::builder()
        .jid(jid::parse(ANA).unwrap())
        .muted(true)
        .timestamp(Timestamp::from_secs(1_700_000_000).unwrap())
        .action(Box::new(mute_action))
        .from_full_sync(false)
        .build();
    ingest::handle(&rig.core, &Event::UserStatusMuteUpdate(muted_event));
    assert_eq!(
        rig.store.list_muted_status_users().unwrap(),
        vec![UserId::new(ANA)]
    );
    let groups = rig
        .events()
        .into_iter()
        .rev()
        .find_map(|event| match event {
            BackendEvent::StatusesLoaded(groups) => Some(groups),
            _ => None,
        })
        .expect("statuses reloaded after mute");
    assert!(groups.iter().all(|group| group.muted));
    let mut unmute_action = wa::sync_action_value::UserStatusMuteAction::default();
    unmute_action.muted = Some(false);
    let unmuted_event = UserStatusMuteUpdate::builder()
        .jid(jid::parse(ANA).unwrap())
        .muted(false)
        .timestamp(Timestamp::from_secs(1_700_000_010).unwrap())
        .action(Box::new(unmute_action))
        .from_full_sync(false)
        .build();
    ingest::handle(&rig.core, &Event::UserStatusMuteUpdate(unmuted_event));
    assert!(rig.store.list_muted_status_users().unwrap().is_empty());

    rig.receive(
        Incoming {
            id: "R1",
            chat: "status@broadcast",
            sender: ANA,
            sender_alt: None,
            from_me: false,
        },
        revoke("S1"),
    );
    let active = rig.store.list_active_statuses(0).unwrap();
    assert!(active.iter().all(|item| item.id.as_str() != "S1"));
    assert_eq!(active.len(), 2);
}
