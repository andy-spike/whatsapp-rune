use crate::bridge::{self, AppBridge, BackendEvent};
use crate::domain::*;
use crate::media::test_dir::TestDir;
use crate::storage::{ChatStore, SqliteChatStore};
use crate::whatsapp::core::{Core, now};
use crate::whatsapp::test_support::*;
use crate::whatsapp::{ingest, jid};
use std::path::Path;
use std::sync::Arc;
use whatsapp_rust::Timestamp;
use whatsapp_rust::types::call::{CallAction, IncomingCall};
use whatsapp_rust::types::events::InboundMessage;
use whatsapp_rust::types::message::{EditAttribute, MessageInfo, MessageSource};

const OWN_PN: &str = "15559999999@s.whatsapp.net";
const CAROL: &str = "15553333333@s.whatsapp.net";
const CHANNEL: &str = "120363000000001234@newsletter";

fn sqlite_core() -> (TestDir, Arc<SqliteChatStore>, Arc<Core>, AppBridge) {
    let dir = TestDir::new();
    let store = Arc::new(SqliteChatStore::open_in_memory().unwrap());
    let (app, worker) = bridge::channel(None);
    let core = Arc::new(Core::new(
        store.clone(),
        worker.sink(),
        dir.path().join("cache"),
    ));
    core.set_own(jid::parse(OWN_PN).as_ref(), None);
    (dir, store, core, app)
}

fn drain(app: &AppBridge) -> Vec<BackendEvent> {
    let mut out = Vec::new();
    app.drain_events(&mut out);
    out
}

fn sample_msg(
    chat: &ChatId,
    id: &str,
    sender: &str,
    ts: i64,
    outgoing: bool,
    kind: MessageKind,
) -> MessageItem {
    MessageItem {
        id: MessageId::new(id),
        chat_id: chat.clone(),
        sender_id: UserId::new(sender),
        sender_name: if outgoing { "You".into() } else { "Ana".into() },
        outgoing,
        timestamp: ts,
        seq: 0,
        kind,
        reply_to: None,
        reactions: Vec::new(),
        receipt: if outgoing {
            ReceiptState::Sent
        } else {
            ReceiptState::Delivered
        },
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
    }
}

#[allow(clippy::too_many_arguments)]
fn inbound_msg(
    id: &str,
    chat: &str,
    sender: &str,
    from_me: bool,
    ts: i64,
    is_offline: bool,
    unavailable_request_id: Option<&str>,
    message: wa::Message,
) -> InboundMessage {
    let source = MessageSource {
        chat: jid::parse(chat).unwrap(),
        sender: jid::parse(sender).unwrap(),
        is_from_me: from_me,
        is_group: chat.ends_with("@g.us"),
        ..Default::default()
    };
    let info = MessageInfo {
        id: id.into(),
        source,
        push_name: "Sender".into(),
        timestamp: Timestamp::from_secs(ts).unwrap(),
        is_offline,
        unavailable_request_id: unavailable_request_id.map(str::to_owned),
        server_timestamp_us: unavailable_request_id.map(|_| ts * 1_000_000),
        edit: EditAttribute::Empty,
        ..Default::default()
    };
    InboundMessage::builder()
        .info(Arc::new(info))
        .message(Arc::new(message))
        .build()
}

fn image_with_thumb(caption: &str, thumb: Vec<u8>) -> wa::Message {
    let mut img = wa::message::ImageMessage::default();
    img.mimetype = Some("image/jpeg".to_owned());
    img.caption = Some(caption.to_owned());
    img.jpeg_thumbnail = Some(thumb);
    img.direct_path = Some("/v/test.enc".to_owned());
    let mut msg = wa::Message::default();
    msg.image_message = MessageField::some(img);
    msg
}

fn dir_has_files(path: &Path) -> bool {
    let Ok(entries) = std::fs::read_dir(path) else {
        return false;
    };
    for entry in entries.flatten() {
        let p = entry.path();
        if p.is_dir() {
            if dir_has_files(&p) {
                return true;
            }
        } else {
            return true;
        }
    }
    false
}

fn channel_summary(id: &str) -> ChannelSummary {
    ChannelSummary {
        id: ChatId::new(id),
        name: "News".to_owned(),
        description: None,
        invite_code: None,
        subscriber_count: 100,
        verified: false,
        muted: false,
        role: ChannelRole::Subscriber,
        avatar_path: None,
        preview_text: None,
        last_post_at: None,
    }
}

#[test]
fn opus_m1_call_offer_does_not_overwrite_known_lid_pn_or_merge_chats() {
    let (_dir, store, core, _app) = sqlite_core();
    let known_lid = jid::parse("111111111111111@lid").unwrap();
    let known_pn = jid::parse(ANA).unwrap();
    let spoof_pn = jid::parse(BOB).unwrap();
    let ts = now() - 60;

    core.learn(&known_lid, &known_pn);
    core.update_contact(ANA, Some("Alice Known"), None);
    let ana_chat = ChatId::new(ANA);
    let bob_chat = ChatId::new(BOB);
    store.upsert_chat(&core.blank_chat(&ana_chat)).unwrap();
    store
        .upsert_message(&sample_msg(
            &ana_chat,
            "ANA-1",
            ANA,
            ts,
            false,
            MessageKind::Text("from alice".into()),
        ))
        .unwrap();
    store.upsert_chat(&core.blank_chat(&bob_chat)).unwrap();
    store
        .upsert_message(&sample_msg(
            &bob_chat,
            "BOB-1",
            BOB,
            ts + 1,
            false,
            MessageKind::Text("from bob".into()),
        ))
        .unwrap();

    assert!(!core.learn_if_unknown(&known_lid, &spoof_pn));
    assert!(core.learn_if_unknown(&known_lid, &known_pn));

    let conflicting_offer = IncomingCall::builder()
        .from(known_lid.clone())
        .stanza_id("s-conflict".to_owned())
        .notify("Spoofed Name".to_owned())
        .timestamp(Timestamp::from_secs(ts + 10).unwrap())
        .offline(false)
        .action(CallAction::Offer {
            call_id: "c-conflict".to_owned(),
            call_creator: known_lid.clone(),
            caller_pn: Some(spoof_pn),
            caller_country_code: None,
            device_class: None,
            joinable: false,
            is_video: false,
            audio: Vec::new(),
            group_jid: None,
        })
        .build();
    let meta = ingest::incoming_meta(&core, &conflicting_offer);
    assert_eq!(meta.caller, UserId::new(ANA));
    assert_eq!(meta.caller_name, "Alice Known");
    ingest::incoming_call_event(&core, &conflicting_offer);

    assert_eq!(core.canonical(&known_lid, None), ANA);
    assert_eq!(
        core.canonical(&known_lid, jid::parse(BOB).as_ref()),
        ANA
    );
    let persisted = store.load_lid_pn_map().unwrap();
    assert_eq!(
        persisted
            .into_iter()
            .find(|(lid, _)| lid == "111111111111111@lid")
            .map(|(_, pn)| pn),
        Some(ANA.to_owned())
    );
    assert!(store.get_message(&ana_chat, &MessageId::new("ANA-1")).unwrap().is_some());
    assert!(store.get_message(&ana_chat, &MessageId::new("BOB-1")).unwrap().is_none());
    assert!(store.get_message(&bob_chat, &MessageId::new("BOB-1")).unwrap().is_some());
    assert_eq!(
        core.contact(ANA).and_then(|c| c.name),
        Some("Alice Known".to_owned())
    );

    let unknown_lid = jid::parse("222222222222222@lid").unwrap();
    let carol_pn = jid::parse(CAROL).unwrap();
    let fresh_offer = IncomingCall::builder()
        .from(unknown_lid.clone())
        .stanza_id("s-fresh".to_owned())
        .notify("Carol".to_owned())
        .timestamp(Timestamp::from_secs(ts + 20).unwrap())
        .offline(false)
        .action(CallAction::Offer {
            call_id: "c-fresh".to_owned(),
            call_creator: unknown_lid.clone(),
            caller_pn: Some(carol_pn),
            caller_country_code: None,
            device_class: None,
            joinable: false,
            is_video: false,
            audio: Vec::new(),
            group_jid: None,
        })
        .build();
    ingest::incoming_call_event(&core, &fresh_offer);
    assert_eq!(core.canonical(&unknown_lid, None), CAROL);
}

#[test]
fn neon_h5_ingest_enforces_expired_tombstones_expiry_and_history_cutoffs() {
    let (_dir, store, core, _app) = sqlite_core();
    let server_now = now();
    core.observe_authoritative_server_timestamp(server_now);
    let chat = ChatId::new(ANA);

    store.upsert_chat(&core.blank_chat(&chat)).unwrap();
    let mut tomb_msg = sample_msg(
        &chat,
        "EXP-TOMB",
        ANA,
        server_now - 120,
        false,
        MessageKind::Text("gone".into()),
    );
    tomb_msg.ephemeral_expiration = 60;
    tomb_msg.ephemeral_start = server_now - 120;
    store.upsert_message(&tomb_msg).unwrap();
    let (deleted, _) = store
        .delete_expired_message_collecting_quotes(&chat, &MessageId::new("EXP-TOMB"), &[], server_now)
        .unwrap();
    assert!(deleted);

    let redeliver_tomb = inbound_msg(
        "EXP-TOMB",
        ANA,
        ANA,
        false,
        server_now - 120,
        false,
        None,
        image_with_thumb("reborn", vec![0xFF, 0xD8, 0xFF, 0xD9]),
    );
    assert!(ingest::message(&core, &redeliver_tomb, true).is_none());
    assert!(store.get_message(&chat, &MessageId::new("EXP-TOMB")).unwrap().is_none());
    assert!(!dir_has_files(&core.media_dir));

    let bob_chat = ChatId::new(BOB);
    let mut expired_img = image_with_thumb("expired live", vec![0xFF, 0xD8, 0xFF, 0xD9]);
    expired_img.set_ephemeral_expiration(60);
    let expired_inbound = inbound_msg(
        "EXP-LIVE",
        BOB,
        BOB,
        false,
        server_now - 120,
        false,
        None,
        expired_img,
    );
    assert!(ingest::message(&core, &expired_inbound, true).is_none());
    assert!(store.get_chat(&bob_chat).unwrap().is_none());
    assert!(store.get_message(&bob_chat, &MessageId::new("EXP-LIVE")).unwrap().is_none());
    assert!(!dir_has_files(&core.media_dir));

    let cutoff_ts = server_now - 10;
    let clr_chat = ChatId::new(CAROL);
    store.set_chat_cleared_before(&clr_chat, cutoff_ts).unwrap();
    assert!(ingest::message(
        &core,
        &inbound_msg("CLR-OLD", CAROL, CAROL, false, cutoff_ts - 1, false, None, wa::Message::text("old")),
        true,
    ).is_none());
    assert!(ingest::message(
        &core,
        &inbound_msg("CLR-OFFLINE-EQ", CAROL, CAROL, false, cutoff_ts, true, None, wa::Message::text("offline eq")),
        true,
    ).is_none());
    assert!(ingest::message(
        &core,
        &inbound_msg("CLR-REC-EQ", CAROL, CAROL, false, cutoff_ts, false, Some("req-1"), wa::Message::text("rec eq")),
        true,
    ).is_none());
    assert!(store.get_chat(&clr_chat).unwrap().is_none());

    ingest::message(
        &core,
        &inbound_msg("CLR-LIVE-EQ", CAROL, CAROL, false, cutoff_ts, false, None, wa::Message::text("live eq")),
        true,
    );
    assert!(store.get_message(&clr_chat, &MessageId::new("CLR-LIVE-EQ")).unwrap().is_some());

    let del_jid = "15554444444@s.whatsapp.net";
    let del_chat = ChatId::new(del_jid);
    store.set_chat_deleted_at(&del_chat, cutoff_ts).unwrap();
    ingest::message(
        &core,
        &inbound_msg("DEL-OLD", del_jid, del_jid, false, cutoff_ts - 1, false, None, wa::Message::text("old")),
        true,
    );
    ingest::message(
        &core,
        &inbound_msg("DEL-OFFLINE-EQ", del_jid, del_jid, false, cutoff_ts, true, None, wa::Message::text("off eq")),
        true,
    );
    ingest::message(
        &core,
        &inbound_msg("DEL-REC-EQ", del_jid, del_jid, false, cutoff_ts, false, Some("req-2"), wa::Message::text("rec eq")),
        true,
    );
    assert!(store.get_chat(&del_chat).unwrap().is_none());
    ingest::message(
        &core,
        &inbound_msg("DEL-LIVE-EQ", del_jid, del_jid, false, cutoff_ts, false, None, wa::Message::text("live eq")),
        true,
    );
    assert!(store.get_message(&del_chat, &MessageId::new("DEL-LIVE-EQ")).unwrap().is_some());
}

#[test]
fn neon_h5_prepare_history_entries_skips_tombstoned_and_expired_without_writing_thumbnails() {
    let (_dir, store, core, _app) = sqlite_core();
    let server_now = now();
    core.observe_authoritative_server_timestamp(server_now);
    let chat = ChatId::new(ANA);
    store.upsert_chat(&core.blank_chat(&chat)).unwrap();

    let mut tomb_msg = sample_msg(
        &chat,
        "HIST-TOMB",
        ANA,
        server_now - 300,
        false,
        MessageKind::Text("gone".into()),
    );
    tomb_msg.ephemeral_expiration = 60;
    tomb_msg.ephemeral_start = server_now - 300;
    store.upsert_message(&tomb_msg).unwrap();
    let (deleted, _) = store
        .delete_expired_message_collecting_quotes(&chat, &MessageId::new("HIST-TOMB"), &[], server_now)
        .unwrap();
    assert!(deleted);

    let make_entry = |id: &str, ts: i64, duration: u32, start: u64, kept: bool, secret: Option<[u8; 32]>| {
        let mut msg = image_with_thumb(id, vec![0xFF, 0xD8, 0xFF, 0xD9]);
        if let Some(secret) = secret {
            let mut mci = wa::MessageContextInfo::default();
            mci.message_secret = Some(secret.to_vec());
            msg.message_context_info = MessageField::some(mci);
        }
        let mut info = wa::WebMessageInfo::default();
        info.key = key(id);
        info.message_timestamp = Some(ts as u64);
        info.message = MessageField::some(msg);
        if duration > 0 {
            info.ephemeral_duration = Some(duration);
            info.ephemeral_start_timestamp = Some(start);
        }
        if kept {
            let mut keep = wa::KeepInChat::default();
            keep.keep_type = Some(wa::KeepType::KeepForAll);
            info.keep_in_chat = MessageField::some(keep);
        }
        let mut outer = wa::HistorySyncMsg::default();
        outer.message = MessageField::some(info);
        outer
    };

    let e_tomb = make_entry("HIST-TOMB", server_now - 300, 0, 0, false, Some([1u8; 32]));
    let e_expired = make_entry(
        "HIST-EXP",
        server_now - 300,
        60,
        (server_now - 200) as u64,
        false,
        Some([2u8; 32]),
    );
    let e_kept = make_entry(
        "HIST-KEPT",
        server_now - 300,
        60,
        (server_now - 200) as u64,
        true,
        None,
    );
    let e_fresh = make_entry(
        "HIST-FRESH",
        server_now - 10,
        3600,
        (server_now - 10) as u64,
        false,
        Some([3u8; 32]),
    );
    let pairs = [
        (&e_tomb, e_tomb.message.as_option().unwrap()),
        (&e_expired, e_expired.message.as_option().unwrap()),
        (&e_kept, e_kept.message.as_option().unwrap()),
        (&e_fresh, e_fresh.message.as_option().unwrap()),
    ];

    let prepared = ingest::prepare_history_entries(&core, &chat, false, &pairs, 0, false, None, server_now).unwrap();
    let new_ids: Vec<&str> = prepared.new.iter().map(|m| m.id.as_str()).collect();
    assert_eq!(new_ids, vec!["HIST-KEPT", "HIST-FRESH"]);
    let raw_ids: Vec<&str> = prepared.raw.iter().map(|(id, _)| id.as_str()).collect();
    assert_eq!(raw_ids, vec!["HIST-KEPT", "HIST-FRESH"]);
    let secret_ids: Vec<&str> = prepared.secrets.iter().map(|(id, _)| id.as_str()).collect();
    assert_eq!(secret_ids, vec!["HIST-FRESH"]);
    for item in &prepared.new {
        assert!(!matches!(item.id.as_str(), "HIST-TOMB" | "HIST-EXP"));
        assert!(item.kind.media().unwrap().thumbnail_path.is_some());
    }
    let thumb_files: Vec<String> = std::fs::read_dir(&core.media_dir)
        .unwrap()
        .flatten()
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect();
    assert!(thumb_files.iter().all(|name| !name.contains("HIST-TOMB") && !name.contains("HIST-EXP")));
    assert_eq!(thumb_files.len(), 2);
}

#[test]
fn neon_m1_prune_media_cache_preserves_statuses_under_forward_clock_skew() {
    let (_dir, store, core, _app) = sqlite_core();
    std::fs::create_dir_all(&core.media_dir).unwrap();
    let status_file = core.media_dir.join("status-live.jpg");
    std::fs::write(&status_file, vec![42u8; 4096]).unwrap();
    let old = std::time::SystemTime::now() - std::time::Duration::from_secs(3600);
    std::fs::File::options()
        .write(true)
        .open(&status_file)
        .unwrap()
        .set_modified(old)
        .unwrap();

    let local_now = now();
    let status = StatusItem {
        id: MessageId::new("ST-M1"),
        author: UserId::new(ANA),
        author_name: "Ana".to_owned(),
        wire_author: Some(ANA.to_owned()),
        outgoing: false,
        timestamp: local_now,
        content: StatusContent::Image {
            media: MediaMeta {
                status: MediaStatus::Ready,
                local_path: Some(status_file.clone()),
                thumbnail_path: None,
                mime_type: "image/jpeg".to_owned(),
                size_bytes: Some(4096),
                width: None,
                height: None,
                remote_ref: None,
            },
            caption: Some("keep me".to_owned()),
        },
        viewed: false,
        raw_proto: None,
        audience: None,
    };
    store.upsert_status(&status, None).unwrap();

    let skewed = local_now + 48 * 3600;
    core.seed_server_clock_for_test(48 * 3600, skewed, local_now);
    let _ = core.prune_media_cache(0);

    assert_eq!(store.list_statuses_unpruned(0).unwrap().len(), 1);
    assert!(status_file.exists());
}

#[test]
fn neon_l2_non_content_newsletter_payloads_are_ignored() {
    let (_dir, _store, core, app) = sqlite_core();
    let channel = ChatId::new(CHANNEL);
    let ts = now();
    core.set_channels(vec![channel_summary(CHANNEL)]);
    let mut settings = core.settings();
    settings.notification_channels = true;
    settings.channel_notifications = vec![CHANNEL.to_owned()];
    core.set_settings(settings);

    let mut reaction = wa::message::ReactionMessage::default();
    reaction.key = key("POST-1");
    reaction.text = Some("❤️".to_owned());
    let mut reaction_msg = wa::Message::default();
    reaction_msg.reaction_message = MessageField::some(reaction);

    let mut poll_update = wa::message::PollUpdateMessage::default();
    poll_update.poll_creation_message_key = key("POLL-1");
    let mut poll_update_msg = wa::Message::default();
    poll_update_msg.poll_update_message = MessageField::some(poll_update);

    let mut proto = wa::message::ProtocolMessage::default();
    proto.r#type = Some(wa::message::protocol_message::Type::EPHEMERAL_SETTING);
    let mut proto_msg = wa::Message::default();
    proto_msg.protocol_message = MessageField::some(proto);

    let mut empty_edit = wa::message::ProtocolMessage::default();
    empty_edit.r#type = Some(wa::message::protocol_message::Type::MESSAGE_EDIT);
    empty_edit.key = key("POST-PHANTOM");
    empty_edit.edited_message = MessageField::some(wa::Message::default());
    let mut empty_edit_msg = wa::Message::default();
    empty_edit_msg.protocol_message = MessageField::some(empty_edit);

    for (id, msg) in [
        ("R-1", reaction_msg),
        ("E-1", wa::Message::default()),
        ("P-1", poll_update_msg),
        ("PR-1", proto_msg),
        ("EE-1", empty_edit_msg),
    ] {
        ingest::ingest_channel_post(
            &core,
            &inbound_msg(id, CHANNEL, CHANNEL, false, ts, false, None, msg),
            true,
        );
    }

    assert!(core.channel_posts(&channel).is_empty());
    assert!(!drain(&app).iter().any(|e| matches!(e, BackendEvent::Notify(_))));
    assert!(ingest::channel_kind_from_message(&wa::Message::default()).is_none());

    ingest::ingest_channel_post(
        &core,
        &inbound_msg("REAL-1", CHANNEL, CHANNEL, false, ts + 1, false, None, wa::Message::text("real post")),
        true,
    );
    assert_eq!(core.channel_posts(&channel).len(), 1);
    assert!(drain(&app).iter().any(|e| matches!(e, BackendEvent::Notify(_))));
}

#[test]
fn opus_l2_inbound_edit_persists_and_clears_mentions() {
    let (_dir, store, core, _app) = sqlite_core();
    let group = ChatId::new(GROUP);
    let ts = now() - 60;
    ingest::message(
        &core,
        &inbound_msg("M-EDIT-1", GROUP, ANA, false, ts, false, None, wa::Message::text("hi")),
        true,
    );

    let make_edit = |target: &str, text: &str, mentioned: Vec<&str>| {
        let mut ctx = wa::ContextInfo::default();
        ctx.mentioned_jid = mentioned.into_iter().map(str::to_owned).collect();
        let mut ext = wa::message::ExtendedTextMessage::default();
        ext.text = Some(text.to_owned());
        ext.context_info = MessageField::some(ctx);
        let mut edited = wa::Message::default();
        edited.extended_text_message = MessageField::some(ext);
        let mut proto = wa::message::ProtocolMessage::default();
        proto.r#type = Some(wa::message::protocol_message::Type::MESSAGE_EDIT);
        proto.key = key(target);
        proto.edited_message = MessageField::some(edited);
        let mut msg = wa::Message::default();
        msg.protocol_message = MessageField::some(proto);
        msg
    };

    ingest::message(
        &core,
        &inbound_msg(
            "EDIT-1",
            GROUP,
            ANA,
            false,
            ts + 10,
            false,
            None,
            make_edit("M-EDIT-1", "hi @15553334444", vec![CAROL]),
        ),
        true,
    );
    let updated = store.get_message(&group, &MessageId::new("M-EDIT-1")).unwrap().unwrap();
    assert!(updated.edited);
    assert_eq!(updated.kind, MessageKind::Text("hi @15553334444".into()));
    assert_eq!(updated.mentions.len(), 1);
    assert_eq!(updated.mentions[0].user, Some(UserId::new(CAROL)));

    ingest::message(
        &core,
        &inbound_msg(
            "EDIT-2",
            GROUP,
            ANA,
            false,
            ts + 20,
            false,
            None,
            make_edit("M-EDIT-1", "hi plain", vec![]),
        ),
        true,
    );
    let cleared = store.get_message(&group, &MessageId::new("M-EDIT-1")).unwrap().unwrap();
    assert_eq!(cleared.kind, MessageKind::Text("hi plain".into()));
    assert!(cleared.mentions.is_empty());
}
