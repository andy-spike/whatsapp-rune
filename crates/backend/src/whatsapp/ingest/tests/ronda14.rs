use crate::bridge::{self, AppBridge, BackendEvent};
use crate::domain::*;
use crate::media::test_dir::TestDir;
use crate::storage::{ChatStore, PendingMutationKind, SqliteChatStore};
use crate::whatsapp::core::{Core, now};
use crate::whatsapp::test_support::*;
use crate::whatsapp::{ingest, jid, notifications};
use std::path::PathBuf;
use std::sync::Arc;
use whatsapp_rust::Timestamp;
use whatsapp_rust::types::call::{CallAction, IncomingCall};
use whatsapp_rust::types::events::{Event, InboundMessage, Receipt};
use whatsapp_rust::types::message::{EditAttribute, MessageInfo, MessageSource};
use whatsapp_rust::types::presence::ReceiptType;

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

#[allow(clippy::too_many_arguments)]
fn inbound(
    id: &str,
    chat: &str,
    sender: &str,
    from_me: bool,
    ts: i64,
    edit_attr: EditAttribute,
    comment_target: Option<&str>,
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
        edit: edit_attr,
        ..Default::default()
    };
    let builder = InboundMessage::builder()
        .info(Arc::new(info))
        .message(Arc::new(message));
    if let Some(parent_id) = comment_target {
        let mut parent_key = wa::MessageKey::default();
        parent_key.id = Some(parent_id.into());
        builder.comment_target(Box::new(parent_key)).build()
    } else {
        builder.build()
    }
}

fn view_once_image(caption: &str, sha256: [u8; 32]) -> wa::Message {
    let mut image = wa::message::ImageMessage::default();
    image.mimetype = Some("image/jpeg".to_owned());
    image.caption = Some(caption.to_owned());
    image.direct_path = Some("/v/vo.enc".to_owned());
    image.file_sha256 = Some(sha256.to_vec());
    let mut inner = wa::Message::default();
    inner.image_message = MessageField::some(image);
    let mut future = wa::message::FutureProofMessage::default();
    future.message = MessageField::some(inner);
    let mut outer = wa::Message::default();
    outer.view_once_message = MessageField::some(future);
    outer
}

fn quote_msg(
    body: &str,
    stanza_id: &str,
    participant: Option<&str>,
    remote_jid: Option<&str>,
    quoted_text: &str,
) -> wa::Message {
    let mut ctx = wa::ContextInfo::default();
    ctx.stanza_id = Some(stanza_id.to_owned());
    ctx.participant = participant.map(str::to_owned);
    ctx.remote_jid = remote_jid.map(str::to_owned);
    ctx.quoted_message = MessageField::some(wa::Message::text(quoted_text));
    let mut ext = wa::message::ExtendedTextMessage::default();
    ext.text = Some(body.to_owned());
    ext.context_info = MessageField::some(ctx);
    let mut msg = wa::Message::default();
    msg.extended_text_message = MessageField::some(ext);
    msg
}

fn history_entry(
    id: &str,
    ts: i64,
    from_me: bool,
    status: Option<wa::web_message_info::Status>,
    clear_media: Option<bool>,
    message: Option<wa::Message>,
) -> wa::HistorySyncMsg {
    let mut k = wa::MessageKey::default();
    k.id = Some(id.into());
    k.from_me = Some(from_me);
    let mut info = wa::WebMessageInfo::default();
    info.key = MessageField::some(k);
    info.message_timestamp = Some(ts as u64);
    info.status = status;
    info.clear_media = clear_media;
    if let Some(message) = message {
        info.message = MessageField::some(message);
    }
    let mut outer = wa::HistorySyncMsg::default();
    outer.message = MessageField::some(info);
    outer
}

fn receipt_event(chat: &str, sender: &str, from_me: bool, rtype: ReceiptType, id: &str, ts: i64) -> Receipt {
    Receipt::builder()
        .source(MessageSource {
            chat: jid::parse(chat).unwrap(),
            sender: jid::parse(sender).unwrap(),
            is_from_me: from_me,
            is_group: chat.ends_with("@g.us"),
            ..Default::default()
        })
        .message_ids(vec![id.into()])
        .timestamp(Timestamp::from_secs(ts).unwrap())
        .r#type(rtype)
        .offline(false)
        .build()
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

fn sample_msg(chat: &ChatId, id: &str, sender: &str, ts: i64, outgoing: bool, kind: MessageKind) -> MessageItem {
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
        receipt: if outgoing { ReceiptState::Sent } else { ReceiptState::Delivered },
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

#[test]
fn opus_h1_call_offer_does_not_poison_lid_pn_map_or_group_contact() {
    let (_dir, _store, core, _app) = sqlite_core();
    let from_lid = jid::parse("111111111111111@lid").unwrap();
    let victim_creator_lid = jid::parse("222222222222222@lid").unwrap();
    let caller_pn = jid::parse("15550001234@s.whatsapp.net").unwrap();
    let spoofed = IncomingCall::builder()
        .from(from_lid.clone())
        .stanza_id("s1".to_owned())
        .notify("Outer Caller".to_owned())
        .timestamp(Timestamp::from_secs(1_700_000_000).unwrap())
        .offline(false)
        .action(CallAction::Offer {
            call_id: "c1".to_owned(),
            call_creator: victim_creator_lid.clone(),
            caller_pn: Some(caller_pn.clone()),
            caller_country_code: None,
            device_class: None,
            joinable: false,
            is_video: false,
            audio: Vec::new(),
            group_jid: None,
        })
        .build();
    ingest::incoming_call_event(&core, &spoofed);
    assert_eq!(core.canonical(&from_lid, None), "15550001234@s.whatsapp.net");
    assert_eq!(core.canonical(&victim_creator_lid, None), "222222222222222@lid");

    let matching_lid = jid::parse("333333333333333@lid").unwrap();
    let matching_pn = jid::parse("15550005678@s.whatsapp.net").unwrap();
    let valid = IncomingCall::builder()
        .from(matching_lid.clone())
        .stanza_id("s2".to_owned())
        .notify("Real Caller".to_owned())
        .timestamp(Timestamp::from_secs(1_700_000_010).unwrap())
        .offline(false)
        .action(CallAction::Offer {
            call_id: "c2".to_owned(),
            call_creator: matching_lid.clone(),
            caller_pn: Some(matching_pn.clone()),
            caller_country_code: None,
            device_class: None,
            joinable: false,
            is_video: false,
            audio: Vec::new(),
            group_jid: None,
        })
        .build();
    ingest::incoming_call_event(&core, &valid);
    assert_eq!(core.canonical(&matching_lid, None), "15550005678@s.whatsapp.net");

    let group_jid = jid::parse(GROUP).unwrap();
    let group_creator_lid = jid::parse("444444444444444@lid").unwrap();
    let spoofed_pn = jid::parse("15550009999@s.whatsapp.net").unwrap();
    let group_offer = IncomingCall::builder()
        .from(group_jid.clone())
        .stanza_id("s3".to_owned())
        .notify("Spoofed Group Notify".to_owned())
        .timestamp(Timestamp::from_secs(1_700_000_020).unwrap())
        .offline(false)
        .action(CallAction::Offer {
            call_id: "c3".to_owned(),
            call_creator: group_creator_lid.clone(),
            caller_pn: Some(spoofed_pn),
            caller_country_code: None,
            device_class: None,
            joinable: true,
            is_video: false,
            audio: Vec::new(),
            group_jid: Some(group_jid),
        })
        .build();
    let meta = ingest::incoming_meta(&core, &group_offer);
    assert_eq!(meta.caller, UserId::new("444444444444444@lid"));
    ingest::incoming_call_event(&core, &group_offer);
    assert_eq!(core.canonical(&group_creator_lid, None), "444444444444444@lid");
    assert_eq!(
        core.contact("444444444444444@lid").and_then(|c| c.push_name),
        None
    );
}

#[test]
fn neon_h1_played_self_and_own_played_scrub_view_once_and_replay_out_of_order() {
    let (_dir, store, core, app) = sqlite_core();
    let chat = ChatId::new(ANA);
    let ts = now() - 60;
    std::fs::create_dir_all(&core.media_dir).unwrap();
    let local_file = core.media_dir.join("vo1.jpg");
    std::fs::write(&local_file, b"secret-photo").unwrap();

    ingest::message(&core, &inbound("VO-1", ANA, ANA, false, ts, EditAttribute::Empty, None, view_once_image("secret cap 1", [1u8; 32])), true);
    let mut vo1 = store.get_message(&chat, &MessageId::new("VO-1")).unwrap().unwrap();
    vo1.kind.media_mut().unwrap().local_path = Some(local_file.clone());
    store.upsert_message(&vo1).unwrap();
    ingest::message(&core, &inbound("Q-1", ANA, ANA, false, ts + 1, EditAttribute::Empty, None, quote_msg("reply", "VO-1", Some(ANA), None, "secret cap 1")), true);
    let mut q1_seed = store.get_message(&chat, &MessageId::new("Q-1")).unwrap().unwrap();
    let q1_reply = q1_seed.reply_to.as_mut().unwrap();
    q1_reply.preview = "secret cap 1".to_owned();
    q1_reply.thumbnail_path = Some(core.media_dir.join("q1-thumb.jpg"));
    store.upsert_message(&q1_seed).unwrap();
    drain(&app);

    ingest::receipt(&core, &receipt_event(ANA, OWN_PN, true, ReceiptType::PlayedSelf, "VO-1", ts + 5));
    let events = drain(&app);
    let scrubbed = store.get_message(&chat, &MessageId::new("VO-1")).unwrap().unwrap();
    assert!(scrubbed.view_once_opened);
    assert_eq!(scrubbed.receipt, ReceiptState::Read);
    assert_eq!(store.get_raw_message(&chat, &MessageId::new("VO-1")).unwrap(), None);
    assert_eq!(scrubbed.kind.media().unwrap().status, MediaStatus::DeletedPermanently);
    assert_eq!(scrubbed.kind.media().unwrap().local_path, None);
    assert!(!local_file.exists());
    match scrubbed.kind {
        MessageKind::Image { caption, .. } => assert_eq!(caption, None),
        other => panic!("expected image, got {other:?}"),
    }
    let q1 = store.get_message(&chat, &MessageId::new("Q-1")).unwrap().unwrap();
    assert!(!q1.reply_to.as_ref().unwrap().preview.contains("secret cap 1"));
    assert_eq!(q1.reply_to.as_ref().unwrap().thumbnail_path, None);
    assert!(events.iter().any(|e| matches!(e, BackendEvent::MessageUpserted(m) if m.id == MessageId::new("VO-1"))));
    assert!(events.iter().any(|e| matches!(e, BackendEvent::MessageUpserted(m) if m.id == MessageId::new("Q-1"))));

    ingest::message(&core, &inbound("VO-2", ANA, ANA, false, ts + 10, EditAttribute::Empty, None, view_once_image("secret cap 2", [2u8; 32])), true);
    ingest::receipt(&core, &receipt_event(ANA, OWN_PN, true, ReceiptType::Played, "VO-2", ts + 15));
    let vo2 = store.get_message(&chat, &MessageId::new("VO-2")).unwrap().unwrap();
    assert!(vo2.view_once_opened);
    assert_eq!(store.get_raw_message(&chat, &MessageId::new("VO-2")).unwrap(), None);
    match vo2.kind {
        MessageKind::Image { caption, .. } => assert_eq!(caption, None),
        other => panic!("expected image, got {other:?}"),
    }

    ingest::receipt(&core, &receipt_event(ANA, OWN_PN, true, ReceiptType::PlayedSelf, "VO-OOO", ts + 25));
    let pending = store.list_pending_mutations(&chat, &MessageId::new("VO-OOO")).unwrap();
    assert_eq!(pending.len(), 1);
    assert!(matches!(pending[0].1.kind, PendingMutationKind::PlayedSelf));

    ingest::message(&core, &inbound("VO-OOO", ANA, ANA, false, ts + 20, EditAttribute::Empty, None, view_once_image("secret cap 3", [3u8; 32])), true);
    let vo_ooo = store.get_message(&chat, &MessageId::new("VO-OOO")).unwrap().unwrap();
    assert!(vo_ooo.view_once_opened);
    assert_eq!(vo_ooo.receipt, ReceiptState::Read);
    assert_eq!(store.get_raw_message(&chat, &MessageId::new("VO-OOO")).unwrap(), None);
    match vo_ooo.kind {
        MessageKind::Image { caption, .. } => assert_eq!(caption, None),
        other => panic!("expected image, got {other:?}"),
    }
    assert!(store.list_pending_mutations(&chat, &MessageId::new("VO-OOO")).unwrap().is_empty());
}

#[test]
fn neon_h2_history_sync_scrubs_incoming_played_and_clear_media_view_once() {
    let (_dir, store, core, app) = sqlite_core();
    let chat = ChatId::new(ANA);
    let ts = now() - 120;

    ingest::message(&core, &inbound("VO-EXIST-PLAYED", ANA, ANA, false, ts, EditAttribute::Empty, None, view_once_image("exist cap 1", [10u8; 32])), false);
    ingest::message(&core, &inbound("VO-EXIST-CLEAR", ANA, ANA, false, ts + 1, EditAttribute::Empty, None, view_once_image("exist cap 2", [11u8; 32])), false);
    ingest::message(&core, &inbound("VO-EXIST-NOMSG", ANA, ANA, false, ts + 2, EditAttribute::Empty, None, view_once_image("exist cap 3", [12u8; 32])), false);
    ingest::message(&core, &inbound("Q-HIST", ANA, ANA, false, ts + 3, EditAttribute::Empty, None, quote_msg("reply", "VO-EXIST-PLAYED", Some(ANA), None, "exist cap 1")), false);
    let mut q_hist_seed = store.get_message(&chat, &MessageId::new("Q-HIST")).unwrap().unwrap();
    let q_hist_reply = q_hist_seed.reply_to.as_mut().unwrap();
    q_hist_reply.preview = "exist cap 1".to_owned();
    q_hist_reply.thumbnail_path = Some(core.media_dir.join("q-hist-thumb.jpg"));
    store.upsert_message(&q_hist_seed).unwrap();
    drain(&app);

    let mut edit_vo_proto = wa::message::ProtocolMessage::default();
    edit_vo_proto.r#type = Some(wa::message::protocol_message::Type::MESSAGE_EDIT);
    edit_vo_proto.key = key("VO-NEW-EDIT");
    edit_vo_proto.edited_message = MessageField::some(view_once_image("edit vo cap", [15u8; 32]));
    let mut edit_vo_msg = wa::Message::default();
    edit_vo_msg.protocol_message = MessageField::some(edit_vo_proto);

    let mut conv = wa::Conversation::default();
    conv.id = ANA.to_owned();
    conv.messages = vec![
        history_entry("VO-NEW-PLAYED", ts + 10, false, Some(wa::web_message_info::Status::PLAYED), None, Some(view_once_image("new cap 1", [13u8; 32]))),
        history_entry("VO-NEW-CLEAR", ts + 11, false, Some(wa::web_message_info::Status::READ), Some(true), Some(view_once_image("new cap 2", [14u8; 32]))),
        history_entry("VO-NEW-EDIT", ts + 12, false, Some(wa::web_message_info::Status::PLAYED), None, Some(edit_vo_msg)),
        history_entry("VO-EXIST-PLAYED", ts, false, Some(wa::web_message_info::Status::PLAYED), None, Some(view_once_image("exist cap 1", [10u8; 32]))),
        history_entry("VO-EXIST-CLEAR", ts + 1, false, None, Some(true), Some(view_once_image("exist cap 2", [11u8; 32]))),
        history_entry("VO-EXIST-NOMSG", ts + 2, false, None, Some(true), None),
    ];

    ingest::history_conversation_for_sync(&core, &conv, Some(wa::history_sync::HistorySyncType::RECENT));
    let events = drain(&app);

    for (id, sha) in [
        ("VO-NEW-PLAYED", [13u8; 32]),
        ("VO-NEW-CLEAR", [14u8; 32]),
        ("VO-NEW-EDIT", [15u8; 32]),
        ("VO-EXIST-PLAYED", [10u8; 32]),
        ("VO-EXIST-CLEAR", [11u8; 32]),
        ("VO-EXIST-NOMSG", [12u8; 32]),
    ] {
        let msg = store.get_message(&chat, &MessageId::new(id)).unwrap().unwrap();
        assert!(msg.view_once_opened, "{id} should be opened");
        assert_eq!(msg.kind.media().unwrap().status, MediaStatus::DeletedPermanently, "{id} status");
        assert_eq!(store.get_raw_message(&chat, &MessageId::new(id)).unwrap(), None, "{id} raw_proto");
        assert!(
            store
                .find_media_by_sha256(&sha, &ChatId::new(CAROL), &MessageId::new("X"), 10)
                .unwrap()
                .is_empty(),
            "{id} media_sha256"
        );
        match msg.kind {
            MessageKind::Image { caption, .. } => assert_eq!(caption, None, "{id} caption"),
            other => panic!("expected image for {id}, got {other:?}"),
        }
    }
    let q_hist = store.get_message(&chat, &MessageId::new("Q-HIST")).unwrap().unwrap();
    assert!(!q_hist.reply_to.as_ref().unwrap().preview.contains("exist cap 1"));
    assert_eq!(q_hist.reply_to.as_ref().unwrap().thumbnail_path, None);
    assert!(events.iter().any(|e| matches!(e, BackendEvent::MessageUpserted(m) if m.id == MessageId::new("VO-EXIST-PLAYED"))));
    assert!(events.iter().any(|e| matches!(e, BackendEvent::MessageUpserted(m) if m.id == MessageId::new("Q-HIST"))));
}

#[test]
fn neon_h5_cross_chat_quotes_do_not_hydrate_locked_or_direct_chats() {
    let (_dir, store, core, _app) = sqlite_core();
    let locked_chat = ChatId::new(ANA);
    let dm_chat = ChatId::new(BOB);
    let group_chat = ChatId::new(GROUP);
    let viewer_chat = ChatId::new(CAROL);
    let ts = now() - 100;

    let mut locked_summary = core.blank_chat(&locked_chat);
    locked_summary.locked = true;
    store.upsert_chat(&locked_summary).unwrap();
    store.upsert_chat(&core.blank_chat(&dm_chat)).unwrap();
    store.upsert_chat(&core.blank_chat(&group_chat)).unwrap();
    store.upsert_chat(&core.blank_chat(&viewer_chat)).unwrap();

    let thumb = Some(PathBuf::from("/tmp/secret-thumb.jpg"));
    let img_kind = |cap: &str| MessageKind::Image {
        media: MediaMeta {
            mime_type: "image/jpeg".to_owned(),
            thumbnail_path: thumb.clone(),
            ..MediaMeta::default()
        },
        caption: Some(cap.to_owned()),
    };

    let mut locked_msg = sample_msg(&locked_chat, "L-SECRET", ANA, ts, false, img_kind("locked secret"));
    locked_msg.sender_name = "Secret Alice".to_owned();
    store.upsert_message(&locked_msg).unwrap();

    let mut locked_del = sample_msg(&locked_chat, "L-DEL", ANA, ts + 1, false, MessageKind::Text("gone".into()));
    locked_del.deleted = true;
    store.upsert_message(&locked_del).unwrap();

    let mut locked_vo = sample_msg(&locked_chat, "L-VO", ANA, ts + 2, false, img_kind("vo secret"));
    locked_vo.view_once = true;
    store.upsert_message(&locked_vo).unwrap();

    store.upsert_message(&sample_msg(&dm_chat, "DM-SECRET", BOB, ts, false, img_kind("dm secret"))).unwrap();
    store.upsert_message(&sample_msg(&group_chat, "GRP-OK", ANA, ts, false, img_kind("group ok"))).unwrap();

    let q_locked = ingest::quoted(&core, &viewer_chat, &quote_msg("hi", "L-SECRET", Some(OWN_PN), Some(ANA), "wire fallback")).unwrap();
    assert_eq!(q_locked.preview, "Message from a locked chat");
    assert_eq!(q_locked.thumbnail_path, None);
    assert_eq!(q_locked.sender_name, "");
    assert!(!q_locked.from_me);

    let q_locked_del = ingest::quoted(&core, &viewer_chat, &quote_msg("hi", "L-DEL", Some(ANA), Some(ANA), "wire fallback")).unwrap();
    assert_eq!(q_locked_del.preview, "Message from a locked chat");
    assert_eq!(q_locked_del.thumbnail_path, None);
    assert_eq!(q_locked_del.sender_name, "");
    assert!(!q_locked_del.from_me);

    let q_locked_vo = ingest::quoted(&core, &viewer_chat, &quote_msg("hi", "L-VO", Some(ANA), Some(ANA), "vo secret")).unwrap();
    assert_eq!(q_locked_vo.preview, "Message from a locked chat");
    assert_eq!(q_locked_vo.thumbnail_path, None);
    assert_eq!(q_locked_vo.sender_name, "");
    assert!(!q_locked_vo.from_me);

    let q_dm = ingest::quoted(&core, &viewer_chat, &quote_msg("hi", "DM-SECRET", None, Some(BOB), "wire dm")).unwrap();
    assert_eq!(q_dm.preview, "wire dm");
    assert_eq!(q_dm.thumbnail_path, None);
    assert_eq!(q_dm.sender_name, "");
    assert!(!q_dm.from_me);

    let q_group = ingest::quoted(&core, &viewer_chat, &quote_msg("hi", "GRP-OK", None, Some(GROUP), "wire group")).unwrap();
    assert_eq!(q_group.preview, "group ok");
    assert_eq!(q_group.thumbnail_path, thumb);
}

#[test]
fn neon_h6_expired_and_deleted_tombstones_govern_delayed_quotes() {
    let (_dir, store, core, _app) = sqlite_core();
    let chat = ChatId::new(ANA);
    let ts = now() - 120;
    store.upsert_chat(&core.blank_chat(&chat)).unwrap();

    let mut exp = sample_msg(&chat, "EXP-1", ANA, ts, false, MessageKind::Text("vanished".into()));
    exp.ephemeral_expiration = 10;
    exp.ephemeral_start = ts;
    store.upsert_message(&exp).unwrap();
    let (deleted, _) = store.delete_expired_message_collecting_quotes(&chat, &MessageId::new("EXP-1"), &[], now()).unwrap();
    assert!(deleted);
    assert!(ingest::quoted(&core, &chat, &quote_msg("late reply", "EXP-1", Some(ANA), None, "vanished")).is_none());

    store.upsert_message(&sample_msg(&chat, "DEL-1", ANA, ts + 1, false, MessageKind::Text("leaked text".into()))).unwrap();
    assert!(store.delete_message(&chat, &MessageId::new("DEL-1")).unwrap());
    let q_del = ingest::quoted(&core, &chat, &quote_msg("late reply", "DEL-1", Some(ANA), None, "leaked text")).unwrap();
    assert_eq!(q_del.preview, "This message was deleted");
    assert_eq!(q_del.thumbnail_path, None);
}

#[test]
fn opus_l2_peer_named_you_does_not_trigger_reply_to_me() {
    let (_dir, store, core, _app) = sqlite_core();
    let group = ChatId::new(GROUP);
    let ts = now();
    let mut summary = core.blank_chat(&group);
    summary.kind = ChatKind::Group;
    summary.muted_until = Some(MUTED_FOREVER);
    store.upsert_chat(&summary).unwrap();
    core.update_contact(ANA, Some("You"), None);

    let spoof = ingest::message_with_mode(
        &core,
        &inbound("SPOOF-REPLY", GROUP, ANA, false, ts, EditAttribute::Empty, None, quote_msg("reply", "M-1", Some(ANA), None, "their text")),
        ingest::IngestMode::Silent,
    );
    let _ = spoof;
    let spoof_msg = store.get_message(&group, &MessageId::new("SPOOF-REPLY")).unwrap().unwrap();
    assert_eq!(spoof_msg.reply_to.as_ref().unwrap().sender_name, "You");
    assert!(!spoof_msg.reply_to.as_ref().unwrap().from_me);
    assert_eq!(notifications::message_event(&core, &spoof_msg), crate::whatsapp::notification_policy::NotificationEvent::Message);
    assert!(notifications::message_payload(&core, &summary, &spoof_msg, "You", ts).is_none());

    ingest::message_with_mode(
        &core,
        &inbound("REAL-REPLY", GROUP, ANA, false, ts + 1, EditAttribute::Empty, None, quote_msg("reply", "M-2", Some(OWN_PN), None, "my text")),
        ingest::IngestMode::Silent,
    );
    let real_msg = store.get_message(&group, &MessageId::new("REAL-REPLY")).unwrap().unwrap();
    assert!(real_msg.reply_to.as_ref().unwrap().from_me);
    assert_eq!(notifications::message_event(&core, &real_msg), crate::whatsapp::notification_policy::NotificationEvent::ReplyToMe);
}

#[test]
fn neon_m1_disappearing_community_comment_persists_ephemeral_fields() {
    let (_dir, store, core, _app) = sqlite_core();
    let chat = ChatId::new(GROUP);
    let ts = now() - 30;
    store.upsert_chat(&core.blank_chat(&chat)).unwrap();

    let mut msg = wa::Message::text("disappearing comment");
    msg.set_ephemeral_expiration(86_400);
    ingest::message(
        &core,
        &inbound("CMT-1", GROUP, ANA, false, ts, EditAttribute::Empty, Some("PARENT-1"), msg),
        true,
    );
    let comment = store.get_community_comment(&chat, &MessageId::new("CMT-1")).unwrap().unwrap();
    assert_eq!(comment.ephemeral_expiration, 86_400);
    assert_eq!(comment.ephemeral_start, ts);
}

#[test]
fn neon_m2_channel_admin_revoke_and_edits_update_without_notifying() {
    let (_dir, _store, core, app) = sqlite_core();
    let channel = ChatId::new(CHANNEL);
    let ts = now();
    core.set_channels(vec![channel_summary(CHANNEL)]);
    let mut settings = core.settings();
    settings.notification_channels = true;
    settings.channel_notifications = vec![CHANNEL.to_owned()];
    core.set_settings(settings);

    let mut post_in = inbound("POST-1", CHANNEL, CHANNEL, false, ts, EditAttribute::Empty, None, wa::Message::text("original"));
    let mut info = (*post_in.info).clone();
    info.newsletter_server_id = Some(42);
    post_in.info = Arc::new(info);
    ingest::handle(
        &core,
        &Event::Messages(
            whatsapp_rust::types::events::MessageBatch::builder()
                .messages(Arc::from(vec![post_in]))
                .origin(whatsapp_rust::types::events::BatchOrigin::Live)
                .build(),
        ),
    );
    let initial_events = drain(&app);
    assert!(initial_events.iter().any(|e| matches!(e, BackendEvent::Notify(_))));

    let mut admin_edit_in = inbound("POST-1", CHANNEL, CHANNEL, false, ts + 5, EditAttribute::AdminEdit, None, wa::Message::text("admin edited"));
    let mut info = (*admin_edit_in.info).clone();
    info.newsletter_server_id = Some(42);
    admin_edit_in.info = Arc::new(info);
    ingest::ingest_channel_post(&core, &admin_edit_in, true);
    let events = drain(&app);
    assert!(!events.iter().any(|e| matches!(e, BackendEvent::Notify(_))));
    let posts = core.channel_posts(&channel);
    assert_eq!(posts.len(), 1);
    assert!(posts[0].edited);
    assert_eq!(posts[0].kind, ChannelPostKind::Text("admin edited".into()));

    let mut proto_edit = wa::message::ProtocolMessage::default();
    proto_edit.r#type = Some(wa::message::protocol_message::Type::MESSAGE_EDIT);
    proto_edit.key = key("POST-1");
    proto_edit.edited_message = MessageField::some(wa::Message::text("proto edited"));
    let mut edit_msg = wa::Message::default();
    edit_msg.protocol_message = MessageField::some(proto_edit);
    ingest::ingest_channel_post(&core, &inbound("EDIT-ENV-1", CHANNEL, CHANNEL, false, ts + 10, EditAttribute::MessageEdit, None, edit_msg), true);
    let events = drain(&app);
    assert!(!events.iter().any(|e| matches!(e, BackendEvent::Notify(_))));
    let posts = core.channel_posts(&channel);
    assert_eq!(posts.len(), 1);
    assert!(posts[0].edited);
    assert_eq!(posts[0].kind, ChannelPostKind::Text("proto edited".into()));

    let mut revoke_in = inbound("POST-1", CHANNEL, CHANNEL, false, ts + 15, EditAttribute::AdminRevoke, None, wa::Message::default());
    let mut info = (*revoke_in.info).clone();
    info.newsletter_server_id = Some(42);
    revoke_in.info = Arc::new(info);
    ingest::ingest_channel_post(&core, &revoke_in, true);
    let events = drain(&app);
    assert!(!events.iter().any(|e| matches!(e, BackendEvent::Notify(_))));
    let posts = core.channel_posts(&channel);
    assert_eq!(posts.len(), 1);
    assert_eq!(posts[0].kind, ChannelPostKind::Revoked);
}
