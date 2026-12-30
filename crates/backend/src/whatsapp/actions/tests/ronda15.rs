use super::*;
use crate::bridge::{self, BackendEvent};
use crate::domain::{
    ChatSummary, MediaMeta, MediaStatus, Mention, MessageId, MessageItem, MessageKind,
    ReceiptState, STATUS_TTL_SECS, StatusContent, StatusItem, UserId,
};
use crate::media::test_dir::TestDir;
use crate::storage::{ChatStore, SqliteChatStore};
use crate::whatsapp::actions;
use crate::whatsapp::actions::message_ops::{
    apply_edit_result_with_mentions, edited_message_content_with_mentions,
};
use crate::whatsapp::actions::profile::validate_avatar_url;
use crate::whatsapp::core::PendingAction;
use crate::whatsapp::ingest;
use crate::whatsapp::test_support::*;
use std::sync::Arc;
use whatsapp_rust::types::events::ServerAck;

fn sqlite_rig() -> (TestDir, Arc<Core>, Arc<SqliteChatStore>, bridge::AppBridge) {
    let dir = TestDir::new();
    let store = Arc::new(SqliteChatStore::open_in_memory().unwrap());
    let (app, worker) = bridge::channel(None);
    let core = Arc::new(Core::new(
        store.clone(),
        worker.sink(),
        dir.path().join("cache"),
    ));
    core.set_own(jid::parse("15559999999@s.whatsapp.net").as_ref(), None);
    (dir, core, store, app)
}

fn chat_summary(core: &Core, chat: &ChatId) -> ChatSummary {
    core.blank_chat(chat)
}

#[tokio::test]
async fn unkeep_defers_sqlite_mutation_until_ack_and_protects_against_expiry_and_disconnect() {
    let (_dir, core, store, app) = sqlite_rig();
    let chat = ChatId::new(ANA);
    store.upsert_chat(&chat_summary(&core, &chat)).unwrap();
    let server_now = now();
    core.observe_authoritative_server_timestamp(server_now);

    std::fs::create_dir_all(&core.media_dir).unwrap();
    let media_path = core.media_dir.join("kept-expired.jpg");
    std::fs::write(&media_path, b"photo-bytes").unwrap();
    let id = MessageId::new("UNKEEP-EXP-1");
    let item = MessageItem {
        id: id.clone(),
        chat_id: chat.clone(),
        sender_id: UserId::new(ANA),
        sender_name: "Ana".into(),
        outgoing: false,
        timestamp: server_now - 120,
        seq: 0,
        kind: MessageKind::Image {
            media: MediaMeta {
                mime_type: "image/jpeg".into(),
                size_bytes: Some(11),
                width: Some(10),
                height: Some(10),
                local_path: Some(media_path.clone()),
                thumbnail_path: None,
                status: MediaStatus::Ready,
                remote_ref: None,
            },
            caption: None,
        },
        reply_to: None,
        reactions: Vec::new(),
        receipt: ReceiptState::Delivered,
        edited: false,
        deleted: false,
        starred: false,
        forwarded: false,
        mentions: Vec::new(),
        view_once: false,
        view_once_opened: false,
        kept: true,
        ephemeral_expiration: 60,
        ephemeral_start: server_now - 100,
        link_preview: None,
        label_ids: Vec::new(),
    };
    store.upsert_message(&item).unwrap();

    actions::keep_message(core.clone(), None, chat.clone(), id.clone(), false).await;
    assert!(store.get_message(&chat, &id).unwrap().unwrap().kept);
    assert!(media_path.exists());

    assert!(
        core.take_nack_or_register(
            "ST-UNKEEP-WAIT".into(),
            PendingAction::Keep {
                chat: chat.clone(),
                target: id.clone(),
                previous_kept: true,
                target_kept: false,
            },
        )
        .is_none()
    );
    assert_eq!(actions::expire_messages(&core), 0);
    assert!(store.get_message(&chat, &id).unwrap().unwrap().kept);
    assert!(media_path.exists());

    ingest::fail_pending_actions_on_disconnect(&core);
    assert!(store.get_message(&chat, &id).unwrap().unwrap().kept);
    assert!(media_path.exists());

    assert!(
        core.take_nack_or_register(
            "ST-UNKEEP-NACK".into(),
            PendingAction::Keep {
                chat: chat.clone(),
                target: id.clone(),
                previous_kept: true,
                target_kept: false,
            },
        )
        .is_none()
    );
    ingest::server_ack(
        &core,
        &ServerAck::builder()
            .id("ST-UNKEEP-NACK".into())
            .class("message".into())
            .error("403".into())
            .build(),
    );
    assert!(store.get_message(&chat, &id).unwrap().unwrap().kept);
    assert!(media_path.exists());

    let mut events = Vec::new();
    app.drain_events(&mut events);
    assert!(events.iter().any(|e| matches!(e, BackendEvent::Error { .. })));

    let woken = core.expiry_wake_notified();
    tokio::pin!(woken);
    woken.as_mut().enable();
    assert!(
        core.take_nack_or_register(
            "ST-UNKEEP-OK".into(),
            PendingAction::Keep {
                chat: chat.clone(),
                target: id.clone(),
                previous_kept: true,
                target_kept: false,
            },
        )
        .is_none()
    );
    ingest::server_ack(
        &core,
        &ServerAck::builder()
            .id("ST-UNKEEP-OK".into())
            .class("message".into())
            .build(),
    );
    assert!(
        tokio::time::timeout(std::time::Duration::from_millis(200), woken)
            .await
            .is_ok()
    );
    let mut ack_events = Vec::new();
    app.drain_events(&mut ack_events);
    assert!(ack_events.iter().any(|e| matches!(
        e,
        BackendEvent::MessageRemoved { chat: c, message_id }
            if c == &chat && message_id == &id
    )));
    assert_eq!(actions::expire_messages(&core), 1);
    assert!(store.get_message(&chat, &id).unwrap().is_none());
    assert!(!media_path.exists());
}

#[test]
fn load_archived_statuses_without_server_clock_does_not_delete() {
    let (_dir, core, store, _app) = sqlite_rig();
    let mut settings = core.settings();
    settings.status_archive_enabled = false;
    core.set_settings(settings);

    let current = core.effective_now();
    let old = StatusItem {
        id: MessageId::new("ARCH-OLD-1"),
        author: UserId::new("15559999999@s.whatsapp.net"),
        author_name: "You".into(),
        wire_author: Some("15559999999@s.whatsapp.net".into()),
        outgoing: true,
        timestamp: current - STATUS_TTL_SECS - 1_000,
        content: StatusContent::Text {
            text: "old archived status".into(),
            background_argb: 0xff000000,
            font: 0,
        },
        viewed: true,
        raw_proto: None,
        audience: None,
    };
    store.upsert_status(&old, None).unwrap();

    actions::load_statuses(&core);
    assert!(store.get_status(&old.id).unwrap().is_some());

    core.observe_authoritative_server_timestamp(current);
    actions::load_statuses(&core);
    assert!(store.get_status(&old.id).unwrap().is_none());
}

#[test]
fn edit_message_proto_preserves_mentions_and_ack_persists_them() {
    let (_dir, core, store, _app) = sqlite_rig();
    let chat = ChatId::new(ANA);
    store.upsert_chat(&chat_summary(&core, &chat)).unwrap();
    let mention = Mention {
        token: "@Ana".into(),
        user: Some(UserId::new(ANA)),
        wire: Some(ANA.to_owned()),
    };

    let text_with_mention = edited_message_content_with_mentions(
        &MessageKind::Text("old".into()),
        None,
        "hi @Ana",
        std::slice::from_ref(&mention),
    )
    .expect("text edit with mention");
    assert!(text_with_mention.conversation.is_none());
    let ext = text_with_mention.extended_text_message.as_option().unwrap();
    assert_eq!(ext.text.as_deref(), Some("hi @Ana"));
    assert_eq!(
        ext.context_info.as_option().unwrap().mentioned_jid,
        vec![ANA.to_owned()]
    );

    let plain_text = edited_message_content_with_mentions(
        &MessageKind::Text("old".into()),
        None,
        "plain",
        &[],
    )
    .expect("plain text edit");
    assert_eq!(plain_text.conversation.as_deref(), Some("plain"));

    let mut orig_img = wa::Message::default();
    let mut img = wa::message::ImageMessage::default();
    img.caption = Some("old".into());
    orig_img.image_message = whatsapp_rust::waproto::protobuf::MessageField::some(img);
    let img_with_mention = edited_message_content_with_mentions(
        &MessageKind::Image {
            media: MediaMeta::default(),
            caption: Some("old".into()),
        },
        Some(orig_img),
        "look @Ana",
        std::slice::from_ref(&mention),
    )
    .expect("image edit with mention");
    assert_eq!(
        img_with_mention
            .image_message
            .as_option()
            .unwrap()
            .context_info
            .as_option()
            .unwrap()
            .mentioned_jid,
        vec![ANA.to_owned()]
    );
    let img_cleared = edited_message_content_with_mentions(
        &MessageKind::Image {
            media: MediaMeta::default(),
            caption: Some("look @Ana".into()),
        },
        Some(img_with_mention),
        "look",
        &[],
    )
    .expect("image edit clearing mentions");
    assert!(
        img_cleared
            .image_message
            .as_option()
            .unwrap()
            .context_info
            .as_option()
            .unwrap()
            .mentioned_jid
            .is_empty()
    );

    let mut orig_doc = wa::Message::default();
    let mut doc = wa::message::DocumentMessage::default();
    doc.caption = Some("old".into());
    orig_doc.document_message = whatsapp_rust::waproto::protobuf::MessageField::some(doc);
    let doc_with_mention = edited_message_content_with_mentions(
        &MessageKind::Document {
            media: MediaMeta::default(),
            file_name: "a.pdf".into(),
            caption: Some("old".into()),
        },
        Some(orig_doc),
        "doc @Ana",
        std::slice::from_ref(&mention),
    )
    .expect("doc edit with mention");
    assert_eq!(
        doc_with_mention
            .document_message
            .as_option()
            .unwrap()
            .context_info
            .as_option()
            .unwrap()
            .mentioned_jid,
        vec![ANA.to_owned()]
    );

    let id = MessageId::new("EDIT-MENTION-1");
    let item = MessageItem {
        id: id.clone(),
        chat_id: chat.clone(),
        sender_id: UserId::new("15559999999@s.whatsapp.net"),
        sender_name: "You".into(),
        outgoing: true,
        timestamp: 100,
        seq: 0,
        kind: MessageKind::Text("before".into()),
        reply_to: None,
        reactions: Vec::new(),
        receipt: ReceiptState::Sent,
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
    store.upsert_message(&item).unwrap();
    let encoded = whatsapp_rust::waproto::protobuf::Message::encode_to_vec(&text_with_mention);
    apply_edit_result_with_mentions(
        &core,
        &chat,
        &id,
        "ST-EDIT-M".into(),
        "hi @Ana",
        vec![mention.clone()],
        &encoded,
    );
    assert!(store.get_message(&chat, &id).unwrap().unwrap().mentions.is_empty());
    ingest::server_ack(
        &core,
        &ServerAck::builder()
            .id("ST-EDIT-M".into())
            .class("message".into())
            .build(),
    );
    let saved = store.get_message(&chat, &id).unwrap().unwrap();
    assert_eq!(saved.kind, MessageKind::Text("hi @Ana".into()));
    assert_eq!(saved.mentions, vec![mention]);
}

#[test]
fn avatar_url_validator_enforces_meta_cdn_allowlist_and_port_443() {
    for allowed in [
        "https://pps.whatsapp.net/avatar.jpg",
        "https://pps.whatsapp.net:443/avatar.jpg",
        "https://media-gru1-1.cdn.whatsapp.net/v/t61.24694-24/pic.jpg",
        "https://scontent.xx.fbcdn.net/v/t1.jpg",
        "https://scontent.cdninstagram.com/v/t2.jpg",
    ] {
        assert!(validate_avatar_url(allowed).is_ok(), "expected allowed: {allowed}");
    }

    for rejected in [
        "https://example.com/avatar.jpg",
        "https://evilwhatsapp.net/avatar.jpg",
        "https://whatsapp.net.evil.com/avatar.jpg",
        "https://fbcdn.net/avatar.jpg",
        "https://cdninstagram.com/avatar.jpg",
        "https://pps.whatsapp.net:8443/avatar.jpg",
        "https://pps.whatsapp.net:80/avatar.jpg",
        "https://8.8.8.8/avatar.jpg",
        "https://127.0.0.1/avatar.jpg",
        "https://[::1]/avatar.jpg",
    ] {
        assert!(validate_avatar_url(rejected).is_err(), "expected rejected: {rejected}");
    }

    assert!(crate::whatsapp::outgoing::is_allowed_avatar_cdn_host("pps.whatsapp.net"));
    assert!(crate::whatsapp::outgoing::is_allowed_avatar_cdn_host("scontent.xx.fbcdn.net"));
    assert!(!crate::whatsapp::outgoing::is_allowed_avatar_cdn_host("example.com"));
    assert!(!crate::whatsapp::outgoing::is_allowed_avatar_cdn_host("8.8.8.8"));
}
