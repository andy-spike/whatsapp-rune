use crate::domain::*;
use crate::storage::PendingMutationKind;
use crate::whatsapp::ingest;
use crate::whatsapp::jid;
use crate::whatsapp::test_support::*;
use whatsapp_rust::prelude::{MessageBuilderExt, wa};
use whatsapp_rust::types::events::Event;
use whatsapp_rust::waproto::protobuf::MessageField;

#[test]
fn view_once_quoted_reply_redacts_caption_and_drops_thumbnail() {
    let rig = Rig::new();
    let image_with_caption = |caption: &str, vo_flag: bool| {
        let mut image = wa::message::ImageMessage::default();
        image.mimetype = Some("image/jpeg".into());
        image.caption = Some(caption.into());
        if vo_flag {
            image.view_once = Some(true);
        }
        let mut inner = wa::Message::default();
        inner.image_message = MessageField::some(image);
        inner
    };
    let reply_quoting = |stanza_id: &str, quoted: wa::Message| {
        let mut context = wa::ContextInfo::default();
        context.stanza_id = Some(stanza_id.into());
        context.participant = Some(ANA.into());
        context.quoted_message = MessageField::some(quoted);
        wa::Message::text_with_context("reply", context)
    };
    let wrap_v2 = |inner: wa::Message| {
        let mut fp = wa::message::FutureProofMessage::default();
        fp.message = MessageField::some(inner);
        let mut outer = wa::Message::default();
        outer.view_once_message_v2 = MessageField::some(fp);
        outer
    };
    let wrap_v1 = |inner: wa::Message| {
        let mut fp = wa::message::FutureProofMessage::default();
        fp.message = MessageField::some(inner);
        let mut outer = wa::Message::default();
        outer.view_once_message = MessageField::some(fp);
        outer
    };
    let wrap_ext = |inner: wa::Message| {
        let mut fp = wa::message::FutureProofMessage::default();
        fp.message = MessageField::some(inner);
        let mut outer = wa::Message::default();
        outer.view_once_message_v2_extension = MessageField::some(fp);
        outer
    };
    let wrap_ephemeral = |inner: wa::Message| {
        let mut fp = wa::message::FutureProofMessage::default();
        fp.message = MessageField::some(inner);
        let mut outer = wa::Message::default();
        outer.ephemeral_message = MessageField::some(fp);
        outer
    };

    rig.receive(
        dm("R-V2"),
        reply_quoting("MISSING-V2", wrap_v2(image_with_caption("secret v2", false))),
    );
    let r_v2 = rig.stored(ANA, "R-V2").unwrap().reply_to.unwrap();
    assert_eq!(r_v2.preview, "Photo");
    assert_eq!(r_v2.thumbnail_path, None);

    rig.receive(
        dm("R-V1"),
        reply_quoting("MISSING-V1", wrap_v1(image_with_caption("secret v1", false))),
    );
    assert_eq!(rig.stored(ANA, "R-V1").unwrap().reply_to.unwrap().preview, "Photo");

    rig.receive(
        dm("R-EXT"),
        reply_quoting("MISSING-EXT", wrap_ext(image_with_caption("secret ext", false))),
    );
    assert_eq!(rig.stored(ANA, "R-EXT").unwrap().reply_to.unwrap().preview, "Photo");

    rig.receive(
        dm("R-EPH"),
        reply_quoting(
            "MISSING-EPH",
            wrap_ephemeral(wrap_v2(image_with_caption("secret eph", false))),
        ),
    );
    assert_eq!(rig.stored(ANA, "R-EPH").unwrap().reply_to.unwrap().preview, "Photo");

    rig.receive(
        dm("R-FLAG"),
        reply_quoting("MISSING-FLAG", image_with_caption("secret flag", true)),
    );
    assert_eq!(rig.stored(ANA, "R-FLAG").unwrap().reply_to.unwrap().preview, "Photo");

    let mut video = wa::message::VideoMessage::default();
    video.mimetype = Some("video/mp4".into());
    video.caption = Some("secret video".into());
    let mut video_inner = wa::Message::default();
    video_inner.video_message = MessageField::some(video);
    rig.receive(dm("R-VID"), reply_quoting("MISSING-VID", wrap_v2(video_inner)));
    assert_eq!(rig.stored(ANA, "R-VID").unwrap().reply_to.unwrap().preview, "Video");

    let mut audio = wa::message::AudioMessage::default();
    audio.mimetype = Some("audio/ogg".into());
    let mut audio_inner = wa::Message::default();
    audio_inner.audio_message = MessageField::some(audio);
    rig.receive(dm("R-AUD"), reply_quoting("MISSING-AUD", wrap_v2(audio_inner)));
    assert_eq!(
        rig.stored(ANA, "R-AUD").unwrap().reply_to.unwrap().preview,
        "Voice message"
    );

    let local_vo = MessageItem {
        id: MessageId::new("LOCAL-VO"),
        chat_id: ChatId::new(ANA),
        sender_id: UserId::new(ANA),
        sender_name: "Ana".into(),
        outgoing: false,
        timestamp: 100,
        seq: 0,
        kind: MessageKind::Image {
            media: MediaMeta {
                mime_type: "image/jpeg".into(),
                local_path: Some("/tmp/secret.jpg".into()),
                thumbnail_path: Some("/tmp/secret-thumb.jpg".into()),
                ..MediaMeta::default()
            },
            caption: Some("top secret local".into()),
        },
        reply_to: None,
        reactions: Vec::new(),
        receipt: ReceiptState::Read,
        edited: false,
        deleted: false,
        starred: false,
        forwarded: false,
        mentions: Vec::new(),
        view_once: true,
        view_once_opened: false,
        kept: false,
        ephemeral_expiration: 0,
        ephemeral_start: 0,
        link_preview: None,
        label_ids: Vec::new(),
    };
    rig.store.upsert_message(&local_vo).unwrap();
    rig.receive(
        dm("R-LOCAL-VO"),
        reply_quoting("LOCAL-VO", image_with_caption("leaked caption", false)),
    );
    let r_local = rig.stored(ANA, "R-LOCAL-VO").unwrap().reply_to.unwrap();
    assert_eq!(r_local.preview, "Photo");
    assert_eq!(r_local.thumbnail_path, None);

    let mut local_normal = local_vo;
    local_normal.id = MessageId::new("LOCAL-NORM");
    local_normal.view_once = false;
    rig.store.upsert_message(&local_normal).unwrap();
    rig.receive(dm("R-LOCAL-NORM"), reply_quoting("LOCAL-NORM", wa::Message::default()));
    let r_norm = rig.stored(ANA, "R-LOCAL-NORM").unwrap().reply_to.unwrap();
    assert_eq!(r_norm.preview, "top secret local");
    assert_eq!(
        r_norm.thumbnail_path,
        Some(std::path::PathBuf::from("/tmp/secret-thumb.jpg"))
    );
}

#[test]
fn ephemeral_setting_ignores_groups_and_invalid_direct_durations() {
    let rig = Rig::new();
    let eph_msg = |secs: u32| {
        let mut protocol = wa::message::ProtocolMessage::default();
        protocol.r#type = Some(wa::message::protocol_message::Type::EPHEMERAL_SETTING);
        protocol.ephemeral_expiration = Some(secs);
        let mut msg = wa::Message::default();
        msg.protocol_message = MessageField::some(protocol);
        msg
    };

    rig.receive(from("G-INIT", GROUP, ANA), wa::Message::text("hi"));
    rig.receive(from("G-EPH-1", GROUP, ANA), eph_msg(86_400));
    assert_eq!(rig.chat(GROUP).ephemeral_expiration, 0);

    rig.core.set_chat_ephemeral(&ChatId::new(GROUP), 604_800);
    rig.receive(from("G-EPH-2", GROUP, BOB), eph_msg(0));
    assert_eq!(rig.chat(GROUP).ephemeral_expiration, 604_800);

    let mut msg_key = wa::MessageKey::default();
    msg_key.id = Some("G-HIST-EPH".into());
    msg_key.from_me = Some(false);
    let mut info = wa::WebMessageInfo::default();
    info.key = MessageField::some(msg_key);
    info.message = MessageField::some(eph_msg(86_400));
    info.message_timestamp = Some(200);
    let mut group_entry = wa::HistorySyncMsg::default();
    group_entry.message = MessageField::some(info);
    let mut conv = wa::Conversation::default();
    conv.id = GROUP.into();
    conv.conversation_timestamp = Some(200);
    conv.messages = vec![group_entry];
    let mut group_sync = wa::HistorySync::default();
    group_sync.sync_type = wa::history_sync::HistorySyncType::INITIAL_BOOTSTRAP;
    group_sync.conversations = vec![conv];
    ingest::history(&rig.core, &group_sync);
    assert_eq!(rig.chat(GROUP).ephemeral_expiration, 604_800);

    rig.receive(dm("D-INIT"), wa::Message::text("hi"));
    for invalid in [1, 42, 3_600, 999_999] {
        rig.receive(dm(&format!("D-BAD-{invalid}")), eph_msg(invalid));
        assert_eq!(rig.chat(ANA).ephemeral_expiration, 0);
    }
    for valid in [86_400, 604_800, 7_776_000, 0] {
        rig.receive(dm(&format!("D-OK-{valid}")), eph_msg(valid));
        assert_eq!(rig.chat(ANA).ephemeral_expiration, valid);
    }
}

#[test]
fn orphan_event_edit_stages_replays_and_respects_edited_at_monotonicity() {
    use whatsapp_rust::types::events::{DecryptFailMode, UnavailableType, UndecryptableMessage};

    let rig = Rig::new();
    let chat = ChatId::new(ANA);
    let event_edit_msg = |target: &str, name: &str, canceled: bool| {
        let mut ev = wa::message::EventMessage::default();
        ev.name = Some(name.into());
        ev.start_time = Some(1_700_020_000);
        ev.is_canceled = Some(canceled);
        let mut inner = wa::Message::default();
        inner.event_message = MessageField::some(ev);
        let mut proto = wa::message::ProtocolMessage::default();
        proto.key = key(target);
        proto.r#type = Some(wa::message::protocol_message::Type::MESSAGE_EDIT);
        proto.edited_message = MessageField::some(inner);
        let mut msg = wa::Message::default();
        msg.protocol_message = MessageField::some(proto);
        msg
    };

    rig.receive_at(dm("EV-O-EDIT"), 200, event_edit_msg("EV-ORPHAN", "Renamed Orphan", true));
    let staged = rig
        .store
        .list_pending_mutations(&chat, &MessageId::new("EV-ORPHAN"))
        .unwrap();
    assert_eq!(staged.len(), 1);
    assert!(matches!(
        &staged[0].1.kind,
        PendingMutationKind::EventEdit { name, canceled: true, .. } if name == "Renamed Orphan"
    ));

    let secret = [0x33u8; 32];
    rig.receive_at(dm("EV-ORPHAN"), 100, event_message(&secret));
    let replayed = rig.stored(ANA, "EV-ORPHAN").unwrap();
    assert!(matches!(
        &replayed.kind,
        MessageKind::Event { name, canceled: true, .. } if name == "Renamed Orphan"
    ));
    assert!(
        rig.store
            .list_pending_mutations(&chat, &MessageId::new("EV-ORPHAN"))
            .unwrap()
            .is_empty()
    );

    let unavailable = Event::UndecryptableMessage(
        UndecryptableMessage::builder()
            .info(Arc::new(MessageInfo {
                source: MessageSource {
                    chat: jid::parse(ANA).unwrap(),
                    sender: jid::parse(ANA).unwrap(),
                    ..MessageSource::default()
                },
                id: "EV-UNAV".into(),
                push_name: "Ana".into(),
                ..MessageInfo::default()
            }))
            .is_unavailable(true)
            .unavailable_type(UnavailableType::Unknown)
            .decrypt_fail_mode(DecryptFailMode::Show)
            .build(),
    );
    ingest::handle(&rig.core, &unavailable);
    rig.receive_at(dm("EV-UNAV-EDIT"), 210, event_edit_msg("EV-UNAV", "After Decrypt", false));
    assert_eq!(rig.stored(ANA, "EV-UNAV").unwrap().kind, MessageKind::Unavailable);
    assert_eq!(
        rig.store
            .list_pending_mutations(&chat, &MessageId::new("EV-UNAV"))
            .unwrap()
            .len(),
        1
    );
    rig.receive_at(dm("EV-UNAV"), 110, event_message(&secret));
    assert!(matches!(
        &rig.stored(ANA, "EV-UNAV").unwrap().kind,
        MessageKind::Event { name, canceled: false, .. } if name == "After Decrypt"
    ));

    rig.receive_at(dm("EV-MONO"), 100, event_message(&secret));
    rig.receive_at(dm("EV-MONO-NEW"), 250, event_edit_msg("EV-MONO", "Fresh", true));
    assert!(matches!(
        &rig.stored(ANA, "EV-MONO").unwrap().kind,
        MessageKind::Event { name, canceled: true, .. } if name == "Fresh"
    ));
    rig.receive_at(dm("EV-MONO-OLD"), 150, event_edit_msg("EV-MONO", "Stale", false));
    assert!(matches!(
        &rig.stored(ANA, "EV-MONO").unwrap().kind,
        MessageKind::Event { name, canceled: true, .. } if name == "Fresh"
    ));
}

#[test]
fn group_keep_undo_requires_sender_author_or_admin() {
    let rig = Rig::new();
    let carol = "15550003333@s.whatsapp.net";
    let group = ChatId::new(GROUP);
    let participant = |id: &str, is_admin: bool| GroupParticipant {
        id: UserId::new(id),
        name: None,
        is_admin,
        is_super_admin: false,
        wire: None,
        label: None,
    };
    rig.store
        .upsert_group(&GroupInfo {
            id: group,
            subject: "G".into(),
            description: None,
            owner: None,
            created_at: None,
            participants: vec![
                participant("me", false),
                participant(ANA, false),
                participant(BOB, true),
                participant(carol, false),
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
        })
        .unwrap();
    let keep_msg = |target: &str, keep_type: wa::KeepType| {
        let mut keep = wa::message::KeepInChatMessage::default();
        keep.key = key(target);
        keep.keep_type = Some(keep_type);
        let mut msg = wa::Message::default();
        msg.keep_in_chat_message = MessageField::some(keep);
        msg
    };

    rig.receive(from("K1", GROUP, ANA), wa::Message::text("disappearing"));
    rig.receive(from("K1-KEEP", GROUP, carol), keep_msg("K1", wa::KeepType::KeepForAll));
    assert!(rig.stored(GROUP, "K1").unwrap().kept);

    rig.receive(from("K1-BAD-UNDO", GROUP, carol), keep_msg("K1", wa::KeepType::UndoKeepForAll));
    assert!(rig.stored(GROUP, "K1").unwrap().kept);

    rig.receive(from("K1-AUTHOR-UNDO", GROUP, ANA), keep_msg("K1", wa::KeepType::UndoKeepForAll));
    assert!(!rig.stored(GROUP, "K1").unwrap().kept);

    rig.receive(from("K1-KEEP-2", GROUP, carol), keep_msg("K1", wa::KeepType::KeepForAll));
    assert!(rig.stored(GROUP, "K1").unwrap().kept);
    rig.receive(from("K1-ADMIN-UNDO", GROUP, BOB), keep_msg("K1", wa::KeepType::UndoKeepForAll));
    assert!(!rig.stored(GROUP, "K1").unwrap().kept);

    rig.receive(from("K1-KEEP-3", GROUP, carol), keep_msg("K1", wa::KeepType::KeepForAll));
    rig.receive(
        Incoming {
            id: "K1-ME-UNDO",
            chat: GROUP,
            sender: ANA,
            sender_alt: None,
            from_me: true,
        },
        keep_msg("K1", wa::KeepType::UndoKeepForAll),
    );
    assert!(!rig.stored(GROUP, "K1").unwrap().kept);

    rig.receive(dm("DK1"), wa::Message::text("direct"));
    rig.receive(dm("DK1-KEEP"), keep_msg("DK1", wa::KeepType::KeepForAll));
    assert!(rig.stored(ANA, "DK1").unwrap().kept);
    rig.receive(
        Incoming {
            id: "DK1-ME-UNDO",
            chat: ANA,
            sender: ANA,
            sender_alt: None,
            from_me: true,
        },
        keep_msg("DK1", wa::KeepType::UndoKeepForAll),
    );
    assert!(!rig.stored(ANA, "DK1").unwrap().kept);
}