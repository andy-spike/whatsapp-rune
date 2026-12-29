use crate::bridge;
use crate::domain::*;
use crate::media::test_dir::TestDir;
use crate::storage::{ChatStore, SqliteChatStore};
use crate::whatsapp::core::Core;
use crate::whatsapp::test_support::*;
use crate::whatsapp::{actions, ingest, jid};
use std::sync::Arc;
use whatsapp_rust::Timestamp;
use whatsapp_rust::types::events::InboundMessage;
use whatsapp_rust::types::message::{MessageInfo, MessageSource};
use whatsapp_rust::waproto::protobuf::Message as _;

fn sqlite_core() -> (TestDir, Arc<SqliteChatStore>, Arc<Core>, bridge::AppBridge) {
    let dir = TestDir::new();
    let store = Arc::new(SqliteChatStore::open_in_memory().unwrap());
    let (app, worker) = bridge::channel(None);
    let core = Arc::new(Core::new(
        store.clone(),
        worker.sink(),
        dir.path().join("cache"),
    ));
    core.set_own(jid::parse("15559999999@s.whatsapp.net").as_ref(), None);
    (dir, store, core, app)
}

fn inbound_msg(
    id: &str,
    chat: &str,
    sender: &str,
    from_me: bool,
    ts: i64,
    message: wa::Message,
) -> InboundMessage {
    let source = MessageSource {
        chat: jid::parse(chat).unwrap(),
        sender: jid::parse(sender).unwrap(),
        is_from_me: from_me,
        ..Default::default()
    };
    let info = MessageInfo {
        id: id.into(),
        source,
        timestamp: Timestamp::from_secs(ts).unwrap(),
        ..Default::default()
    };
    InboundMessage::builder()
        .info(Arc::new(info))
        .message(Arc::new(message))
        .build()
}

fn history_entry(
    id: &str,
    ts: u64,
    from_me: bool,
    status: Option<wa::web_message_info::Status>,
    message: wa::Message,
) -> wa::HistorySyncMsg {
    let mut key = wa::MessageKey::default();
    key.id = Some(id.into());
    key.from_me = Some(from_me);
    key.remote_jid = Some(ANA.into());
    let mut info = wa::WebMessageInfo::default();
    info.key = MessageField::some(key);
    info.message_timestamp = Some(ts);
    info.status = status;
    info.message = MessageField::some(message);
    let mut outer = wa::HistorySyncMsg::default();
    outer.message = MessageField::some(info);
    outer
}

#[test]
fn m4_history_sync_advancing_outgoing_view_once_receipt_scrubs_media() {
    let (_dir, store, core, _app) = sqlite_core();
    let chat = ChatId::new(ANA);
    store.upsert_chat(&core.blank_chat(&chat)).unwrap();
    std::fs::create_dir_all(&core.media_dir).unwrap();
    let local_path = core.media_dir.join("vo-history.jpg");
    let thumb_path = core.media_dir.join("vo-history.thumb.jpg");
    std::fs::write(&local_path, b"secret-image").unwrap();
    std::fs::write(&thumb_path, b"secret-thumb").unwrap();

    let id = MessageId::new("VO-HIST-1");
    let item = MessageItem {
        id: id.clone(),
        chat_id: chat.clone(),
        sender_id: UserId::new("15559999999@s.whatsapp.net"),
        sender_name: "You".into(),
        outgoing: true,
        timestamp: 100,
        seq: 0,
        kind: MessageKind::Image {
            media: MediaMeta {
                mime_type: "image/jpeg".into(),
                local_path: Some(local_path.clone()),
                thumbnail_path: Some(thumb_path.clone()),
                status: MediaStatus::Ready,
                ..MediaMeta::default()
            },
            caption: Some("secret caption".into()),
        },
        reply_to: None,
        reactions: Vec::new(),
        receipt: ReceiptState::Pending,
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
    let raw = wa::Message::text("raw-secret").encode_to_vec();
    store.upsert_message(&item).unwrap();
    store.set_raw_message(&chat, &id, &raw).unwrap();

    let mut conv = wa::Conversation::default();
    conv.id = ANA.into();
    conv.conversation_timestamp = Some(100);
    conv.messages = vec![history_entry(
        "VO-HIST-1",
        100,
        true,
        Some(wa::web_message_info::Status::READ),
        wa::Message::text("ignored"),
    )];
    let mut sync = wa::HistorySync::default();
    sync.conversations = vec![conv];
    ingest::history(&core, &sync);

    let updated = store.get_message(&chat, &id).unwrap().unwrap();
    assert_eq!(updated.receipt, ReceiptState::Read);
    assert!(updated.view_once_opened);
    let MessageKind::Image { media, caption } = updated.kind else {
        panic!("expected image");
    };
    assert_eq!(caption, None);
    assert_eq!(media.status, MediaStatus::DeletedPermanently);
    assert_eq!(media.local_path, None);
    assert_eq!(media.thumbnail_path, None);
    assert!(store.get_raw_message(&chat, &id).unwrap().is_none());
    assert!(!local_path.exists());
    assert!(!thumb_path.exists());
}

#[tokio::test]
async fn m8_deleted_message_tombstone_blocks_history_sync_and_live_replay() {
    let (_dir, store, core, _app) = sqlite_core();
    let chat = ChatId::new(ANA);
    let del_id = MessageId::new("DEL-ME");
    let live = inbound_msg("DEL-ME", ANA, ANA, false, 150, wa::Message::text("gone"));
    ingest::message(&core, &live, true);
    assert!(store.get_message(&chat, &del_id).unwrap().is_some());

    actions::delete_message(core.clone(), None, chat.clone(), del_id.clone(), false).await;
    assert!(store.is_message_deleted_tombstone(&chat, &del_id).unwrap());
    assert!(store.get_message(&chat, &del_id).unwrap().is_none());

    let mut conv = wa::Conversation::default();
    conv.id = ANA.into();
    conv.conversation_timestamp = Some(160);
    conv.messages = vec![
        history_entry("DEL-ME", 150, false, None, wa::Message::text("resurrect")),
        history_entry("KEEP-ME", 160, false, None, wa::Message::text("alive")),
    ];
    let mut sync = wa::HistorySync::default();
    sync.conversations = vec![conv];
    ingest::history(&core, &sync);

    assert!(store.get_message(&chat, &del_id).unwrap().is_none());
    assert!(
        store
            .get_message(&chat, &MessageId::new("KEEP-ME"))
            .unwrap()
            .is_some()
    );

    ingest::message(&core, &live, true);
    assert!(store.get_message(&chat, &del_id).unwrap().is_none());
}

#[test]
fn l1_forged_status_cannot_overwrite_existing_status_thumbnail() {
    let (_dir, store, core, _app) = sqlite_core();
    let status_image = |thumb: &[u8]| {
        let mut image = wa::message::ImageMessage::default();
        image.jpeg_thumbnail = Some(thumb.to_vec());
        image.mimetype = Some("image/jpeg".into());
        image.url = Some("https://example.invalid/s.jpg".into());
        let mut msg = wa::Message::default();
        msg.image_message = MessageField::some(image);
        msg
    };

    let ts = crate::whatsapp::core::now();
    let ana_status = inbound_msg(
        "ST-OWN-1",
        "status@broadcast",
        ANA,
        false,
        ts,
        status_image(b"ana-thumb"),
    );
    ingest::status_message(&core, &ana_status);
    let stored = store.get_status(&MessageId::new("ST-OWN-1")).unwrap().unwrap();
    let thumb_path = stored
        .content
        .media()
        .and_then(|m| m.thumbnail_path.clone())
        .expect("ana thumbnail path");
    assert_eq!(std::fs::read(&thumb_path).unwrap(), b"ana-thumb");

    let forged = inbound_msg(
        "ST-OWN-1",
        "status@broadcast",
        BOB,
        false,
        ts + 10,
        status_image(b"bob-forged"),
    );
    ingest::status_message(&core, &forged);
    assert_eq!(std::fs::read(&thumb_path).unwrap(), b"ana-thumb");
    let after = store.get_status(&MessageId::new("ST-OWN-1")).unwrap().unwrap();
    assert_eq!(after.author, UserId::new(ANA));
    assert_eq!(
        after.content.media().and_then(|m| m.thumbnail_path.as_ref()),
        Some(&thumb_path)
    );
}
