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

    let mut k1 = wa::Message::text("disappearing");
    k1.set_ephemeral_expiration(86_400);
    rig.receive(from("K1", GROUP, ANA), k1);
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

    let mut dk1 = wa::Message::text("direct");
    dk1.set_ephemeral_expiration(86_400);
    rig.receive(dm("DK1"), dk1);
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

#[test]
fn synced_outgoing_view_once_is_scrubbed_and_view_once_edits_rejected() {
    use crate::bridge;
    use crate::storage::{ChatStore, SqliteChatStore};
    use crate::whatsapp::core::Core;
    use whatsapp_rust::types::events::{BatchOrigin, MessageBatch};

    let dir = std::env::temp_dir().join(format!(
        "wr-vo-r8-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let db_path = dir.join("app.db");
    let store = Arc::new(SqliteChatStore::open(&db_path).unwrap());
    let (_app, worker) = bridge::channel(None);
    let core = Core::new(store.clone(), worker.sink(), dir.join("cache"));
    let me = "15559990000@s.whatsapp.net";
    let me_jid = jid::parse(me).unwrap();
    core.set_own(Some(&me_jid), None);

    let view_once_image = |caption: &str| {
        let mut image = wa::message::ImageMessage::default();
        image.mimetype = Some("image/jpeg".into());
        image.caption = Some(caption.into());
        image.jpeg_thumbnail = Some(vec![0xff, 0xd8, 0xff]);
        image.file_sha256 = Some(vec![0x42; 32]);
        image.view_once = Some(true);
        let mut inner = wa::Message::default();
        inner.image_message = MessageField::some(image);
        let mut fp = wa::message::FutureProofMessage::default();
        fp.message = MessageField::some(inner);
        let mut outer = wa::Message::default();
        outer.view_once_message_v2 = MessageField::some(fp);
        outer
    };
    let send_live = |id: &str, from_me: bool, msg: wa::Message| {
        let source = MessageSource {
            chat: jid::parse(ANA).unwrap(),
            sender: jid::parse(if from_me { me } else { ANA }).unwrap(),
            is_from_me: from_me,
            ..MessageSource::default()
        };
        let inbound = whatsapp_rust::types::events::InboundMessage::builder()
            .message(Arc::new(msg))
            .info(Arc::new(MessageInfo {
                source,
                id: id.into(),
                push_name: "Ana".into(),
                timestamp: whatsapp_rust::time::from_secs_or_now(200),
                ..MessageInfo::default()
            }))
            .build();
        let batch = MessageBatch::builder()
            .messages(vec![inbound].into())
            .origin(BatchOrigin::Live)
            .build();
        ingest::handle(&core, &Event::Messages(batch));
    };

    let chat = ChatId::new(ANA);
    send_live("VO-LIVE", true, view_once_image("secret live"));

    let mut h_key = wa::MessageKey::default();
    h_key.id = Some("VO-HIST".into());
    h_key.from_me = Some(true);
    let mut h_info = wa::WebMessageInfo::default();
    h_info.key = MessageField::some(h_key);
    h_info.message = MessageField::some(view_once_image("secret hist"));
    h_info.message_timestamp = Some(210);
    let mut h_entry = wa::HistorySyncMsg::default();
    h_entry.message = MessageField::some(h_info);

    let mut e_proto = wa::message::ProtocolMessage::default();
    e_proto.key = key("VO-HIST-EDIT");
    e_proto.r#type = Some(wa::message::protocol_message::Type::MESSAGE_EDIT);
    e_proto.edited_message = MessageField::some(view_once_image("secret hist edit"));
    let mut e_outer = wa::Message::default();
    e_outer.protocol_message = MessageField::some(e_proto);
    let mut e_key = wa::MessageKey::default();
    e_key.id = Some("VO-HIST-EDIT".into());
    e_key.from_me = Some(true);
    let mut e_info = wa::WebMessageInfo::default();
    e_info.key = MessageField::some(e_key);
    e_info.message = MessageField::some(e_outer);
    e_info.message_timestamp = Some(220);
    let mut e_entry = wa::HistorySyncMsg::default();
    e_entry.message = MessageField::some(e_info);

    let mut conv = wa::Conversation::default();
    conv.id = ANA.into();
    conv.conversation_timestamp = Some(220);
    conv.messages = vec![h_entry, e_entry];
    let mut sync = wa::HistorySync::default();
    sync.sync_type = wa::history_sync::HistorySyncType::INITIAL_BOOTSTRAP;
    sync.conversations = vec![conv];
    ingest::history(&core, &sync);

    let conn = rusqlite::Connection::open(&db_path).unwrap();
    for id in ["VO-LIVE", "VO-HIST", "VO-HIST-EDIT"] {
        let mid = MessageId::new(id);
        let saved = store.get_message(&chat, &mid).unwrap().unwrap();
        assert!(saved.outgoing);
        assert!(saved.view_once);
        assert!(saved.view_once_opened);
        let MessageKind::Image { media, caption } = saved.kind else {
            panic!("expected image for {id}");
        };
        assert_eq!(caption, None);
        assert_eq!(media.status, MediaStatus::DeletedPermanently);
        assert_eq!(media.local_path, None);
        assert_eq!(media.thumbnail_path, None);
        assert!(store.get_raw_message(&chat, &mid).unwrap().is_none());
        let (raw, sha): (Option<Vec<u8>>, Option<Vec<u8>>) = conn
            .query_row(
                "SELECT raw_proto, media_sha256 FROM messages WHERE chat_id = ?1 AND id = ?2",
                [&chat.0, &mid.0],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert!(raw.is_none());
        assert!(sha.is_none());
    }

    send_live("VO-IN", false, view_once_image("original"));
    let mut edit_proto = wa::message::ProtocolMessage::default();
    edit_proto.key = key("VO-IN");
    edit_proto.r#type = Some(wa::message::protocol_message::Type::MESSAGE_EDIT);
    edit_proto.edited_message = MessageField::some(wa::Message::text("tampered"));
    let mut edit_msg = wa::Message::default();
    edit_msg.protocol_message = MessageField::some(edit_proto);
    send_live("VO-IN-EDIT", false, edit_msg);
    let vo_in = store.get_message(&chat, &MessageId::new("VO-IN")).unwrap().unwrap();
    assert!(!vo_in.edited);
    assert!(matches!(
        vo_in.kind,
        MessageKind::Image { caption: Some(ref c), .. } if c == "original"
    ));
    assert!(!store.update_body_at(&chat, &MessageId::new("VO-IN"), "direct", 500).unwrap());
    assert!(!store.update_body(&chat, &MessageId::new("VO-IN"), "direct2").unwrap());
    let vo_in_after = store.get_message(&chat, &MessageId::new("VO-IN")).unwrap().unwrap();
    assert!(!vo_in_after.edited);
    assert!(matches!(
        vo_in_after.kind,
        MessageKind::Image { caption: Some(ref c), .. } if c == "original"
    ));

    drop(conn);
    drop(core);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn locked_group_pin_requires_admin_and_bounds_duration() {
    let rig = Rig::new();
    let server_now = crate::whatsapp::core::now();
    rig.core.observe_authoritative_server_timestamp(server_now);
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
            id: group.clone(),
            subject: "Locked".into(),
            description: None,
            owner: None,
            created_at: None,
            participants: vec![
                participant("me", false),
                participant(ANA, false),
                participant(BOB, true),
            ],
            admins_only: false,
            ephemeral_expiration: 0,
            locked: true,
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
    let pin_msg = |target: &str, pin: bool, duration_secs: u32| {
        let mut p = wa::message::PinInChatMessage::default();
        p.key = key(target);
        p.r#type = Some(if pin {
            wa::message::pin_in_chat_message::Type::PIN_FOR_ALL
        } else {
            wa::message::pin_in_chat_message::Type::UNPIN_FOR_ALL
        });
        let mut ctx = wa::MessageContextInfo::default();
        ctx.message_add_on_duration_in_secs = Some(duration_secs);
        let mut msg = wa::Message::default();
        msg.pin_in_chat_message = MessageField::some(p);
        msg.message_context_info = MessageField::some(ctx);
        msg
    };

    rig.receive_at(from("GP1", GROUP, ANA), server_now - 10, wa::Message::text("pin me"));
    rig.receive_at(from("GP-BAD", GROUP, ANA), server_now, pin_msg("GP1", true, 86_400));
    assert!(rig.chat(GROUP).pinned_messages.is_empty());

    rig.receive_at(
        from("GP-TOO-LONG", GROUP, BOB),
        server_now,
        pin_msg("GP1", true, 30 * 86_400 + 1),
    );
    assert!(rig.chat(GROUP).pinned_messages.is_empty());

    rig.receive_at(from("GP-OK", GROUP, BOB), server_now, pin_msg("GP1", true, 86_400));
    assert_eq!(rig.chat(GROUP).pinned_messages.len(), 1);
    assert_eq!(rig.chat(GROUP).pinned_messages[0].message_id, MessageId::new("GP1"));

    rig.receive_at(from("GP-UNPIN-BAD", GROUP, ANA), server_now + 1, pin_msg("GP1", false, 0));
    assert_eq!(rig.chat(GROUP).pinned_messages.len(), 1);

    rig.receive_at(from("GP-UNPIN-OK", GROUP, BOB), server_now + 2, pin_msg("GP1", false, 0));
    assert!(rig.chat(GROUP).pinned_messages.is_empty());

    ingest::apply_pin_event(
        &rig.core,
        &group,
        &MessageId::new("GP1"),
        true,
        30 * 86_400 + 1,
        server_now,
    );
    assert!(rig.chat(GROUP).pinned_messages.is_empty());
}

#[test]
fn live_location_updates_are_monotonic_and_do_not_revive_ended() {
    let rig = Rig::new();
    let live_msg = |lat: f64, lng: f64| {
        let mut live = wa::message::LiveLocationMessage::default();
        live.degrees_latitude = Some(lat);
        live.degrees_longitude = Some(lng);
        let mut msg = wa::Message::default();
        msg.live_location_message = MessageField::some(live);
        msg
    };
    let cancel_msg = |target: &str| {
        let mut cancel = wa::message::RequestLocationUpdateMessage::default();
        cancel.key = key(target);
        cancel.update_type =
            Some(wa::message::request_location_update_message::UpdateType::Cancel);
        let mut msg = wa::Message::default();
        msg.request_location_update_message = MessageField::some(cancel);
        msg
    };
    let chat = ChatId::new(ANA);
    let author = ingest::Author {
        id: ANA.into(),
        from_me: false,
    };

    rig.receive_at(dm("LL1"), 100, live_msg(1.0, 2.0));
    ingest::live_location_update(&rig.core, &chat, &MessageId::new("LL1"), &author, 3.0, 4.0, 150);
    ingest::live_location_update(&rig.core, &chat, &MessageId::new("LL1"), &author, 9.0, 9.0, 120);
    rig.receive_at(dm("LL1"), 140, live_msg(8.0, 8.0));
    assert!(matches!(
        rig.stored(ANA, "LL1").unwrap().kind,
        MessageKind::Location {
            latitude,
            longitude,
            live: true,
            live_ended: false,
            live_updated_at: Some(150),
            ..
        } if latitude == 3.0 && longitude == 4.0
    ));

    rig.receive_at(dm("LL1-END"), 200, cancel_msg("LL1"));
    ingest::live_location_update(&rig.core, &chat, &MessageId::new("LL1"), &author, 7.0, 7.0, 180);
    ingest::live_location_update(&rig.core, &chat, &MessageId::new("LL1"), &author, 7.0, 7.0, 200);
    ingest::live_location_update(&rig.core, &chat, &MessageId::new("LL1"), &author, 7.0, 7.0, 0);
    rig.receive_at(dm("LL1"), 190, live_msg(6.0, 6.0));
    assert!(matches!(
        rig.stored(ANA, "LL1").unwrap().kind,
        MessageKind::Location {
            latitude,
            longitude,
            live: true,
            live_ended: true,
            live_updated_at: Some(200),
            ..
        } if latitude == 3.0 && longitude == 4.0
    ));
}