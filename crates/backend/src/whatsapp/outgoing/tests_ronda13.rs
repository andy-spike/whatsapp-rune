use super::*;
use crate::domain::{ChatKind, ChatSummary, MessageId, MessageItem, MessageKind, ReceiptState, UserId};
use crate::media::test_dir::TestDir;
use crate::storage::{ChatStore, SqliteChatStore};
use crate::whatsapp::test_support::*;
use async_trait::async_trait;
use std::sync::Mutex;

fn sqlite_rig() -> (TestDir, Arc<Core>, Arc<SqliteChatStore>) {
    let dir = TestDir::new();
    let store = Arc::new(SqliteChatStore::open_in_memory().unwrap());
    let (_app, worker) = crate::bridge::channel(None);
    let core = Arc::new(Core::new(
        store.clone(),
        worker.sink(),
        dir.path().join("cache"),
    ));
    core.set_own(jid::parse("15559999999@s.whatsapp.net").as_ref(), None);
    (dir, core, store)
}

fn chat_summary(chat: &ChatId, ephemeral_expiration: u32) -> ChatSummary {
    ChatSummary {
        id: chat.clone(),
        kind: ChatKind::Direct,
        title: "Peer".into(),
        avatar_path: None,
        initials: "P".into(),
        last_message_preview: String::new(),
        last_mentions: Vec::new(),
        last_sender: None,
        last_media: None,
        last_message_ts: 0,
        last_message_outgoing: false,
        last_receipt: None,
        unread_count: 0,
        pinned: false,
        muted_until: None,
        archived: false,
        typing_users: Vec::new(),
        ephemeral_expiration,
        pinned_message_id: None,
        pinned_until: None,
        favorite: false,
        locked: false,
        label_ids: Vec::new(),
        notify_for: Default::default(),
        pinned_messages: Vec::new(),
    }
}

fn stub_upload_fields() -> UploadFields {
    UploadFields {
        url: "https://mmg.whatsapp.net/d/f/test".into(),
        direct_path: "/d/f/test".into(),
        media_key: [1u8; 32],
        file_enc_sha256: [2u8; 32],
        file_sha256: [3u8; 32],
        file_length: 128,
        media_key_timestamp: 1_700_000_000,
        streaming_sidecar: None,
    }
}

struct FakeAlbumTransport {
    sent: Mutex<Vec<(MessageId, wa::Message, u32)>>,
}

#[async_trait]
impl MediaUploader for FakeAlbumTransport {
    async fn upload_media(
        &self,
        _id: &MessageId,
        _bytes: Vec<u8>,
        _media_type: MediaType,
    ) -> std::result::Result<UploadFields, String> {
        Ok(stub_upload_fields())
    }

    async fn upload_file(
        &self,
        _core: &Core,
        _id: &MessageId,
        _path: &Path,
        _media_type: MediaType,
        _size_bytes: u64,
    ) -> std::result::Result<UploadFields, String> {
        Ok(stub_upload_fields())
    }
}

#[async_trait]
impl AlbumTransport for FakeAlbumTransport {
    async fn send_message(
        &self,
        _chat: ChatId,
        id: MessageId,
        message: wa::Message,
        ephemeral: u32,
    ) -> std::result::Result<(), String> {
        lock(&self.sent).push((id, message, ephemeral));
        Ok(())
    }
}

#[test]
fn h1_apply_ephemeral_expiration_recursive_covers_wrapped_protos() {
    let mut image_inner = wa::Message::default();
    image_inner.image_message = MessageField::some(wa::message::ImageMessage::default());
    let mut view_once_image = wrap_view_once(image_inner, true);
    assert!(view_once_image.view_once_message_v2.is_set());
    assert_eq!(view_once_image.get_base_message().get_ephemeral_expiration(), None);
    apply_ephemeral_expiration_recursive(&mut view_once_image, 86_400);
    assert_eq!(
        view_once_image.get_base_message().get_ephemeral_expiration(),
        Some(86_400)
    );

    let mut video_inner = wa::Message::default();
    video_inner.video_message = MessageField::some(wa::message::VideoMessage::default());
    let mut view_once_video = wrap_view_once(video_inner, true);
    assert!(view_once_video.view_once_message_v2.is_set());
    apply_ephemeral_expiration_recursive(&mut view_once_video, 86_400);
    assert_eq!(
        view_once_video.get_base_message().get_ephemeral_expiration(),
        Some(86_400)
    );

    let mut audio_inner = wa::Message::default();
    audio_inner.audio_message = MessageField::some(wa::message::AudioMessage::default());
    let mut view_once_audio = wrap_view_once(audio_inner, true);
    assert!(view_once_audio.view_once_message_v2_extension.is_set());
    apply_ephemeral_expiration_recursive(&mut view_once_audio, 86_400);
    assert_eq!(
        view_once_audio.get_base_message().get_ephemeral_expiration(),
        Some(86_400)
    );

    let mut album_inner = wa::Message::default();
    album_inner.image_message = MessageField::some(wa::message::ImageMessage::default());
    let mut parent_key = wa::MessageKey::default();
    parent_key.id = Some("PARENT-1".into());
    let mut album_child =
        whatsapp_rust::wacore::proto_helpers::wrap_as_album_child(album_inner, parent_key);
    assert!(album_child.associated_child_message.is_set());
    apply_ephemeral_expiration_recursive(&mut album_child, 86_400);
    assert_eq!(
        album_child.get_base_message().get_ephemeral_expiration(),
        Some(86_400)
    );

    let mut doc_inner = wa::Message::default();
    doc_inner.document_message = MessageField::some(wa::message::DocumentMessage::default());
    let mut doc_fp = wa::message::FutureProofMessage::default();
    doc_fp.message = MessageField::some(doc_inner);
    let mut doc_wrapped = wa::Message::default();
    doc_wrapped.document_with_caption_message = MessageField::some(doc_fp);
    let mut eph_fp = wa::message::FutureProofMessage::default();
    eph_fp.message = MessageField::some(doc_wrapped);
    let mut double_wrapped = wa::Message::default();
    double_wrapped.ephemeral_message = MessageField::some(eph_fp);
    apply_ephemeral_expiration_recursive(&mut double_wrapped, 86_400);
    assert_eq!(
        double_wrapped.get_base_message().get_ephemeral_expiration(),
        Some(86_400)
    );

    let mut group_inner = wa::Message::default();
    group_inner.conversation = Some("hi".into());
    let mut group_fp = wa::message::FutureProofMessage::default();
    group_fp.message = MessageField::some(group_inner);
    let mut group_wrapped = wa::Message::default();
    group_wrapped.group_mentioned_message = MessageField::some(group_fp);
    apply_ephemeral_expiration_recursive(&mut group_wrapped, 86_400);
    assert_eq!(
        group_wrapped.get_base_message().get_ephemeral_expiration(),
        Some(86_400)
    );

    let mut unchanged = wa::Message::default();
    unchanged.image_message = MessageField::some(wa::message::ImageMessage::default());
    apply_ephemeral_expiration_recursive(&mut unchanged, 0);
    assert_eq!(unchanged.get_base_message().get_ephemeral_expiration(), None);
}

#[tokio::test]
async fn h1_album_and_view_once_upload_persist_ephemeral_expiration_in_raw_proto() {
    let (dir, core, store) = sqlite_rig();
    let chat = ChatId::new(ANA);
    store.upsert_chat(&chat_summary(&chat, 86_400)).unwrap();

    let img_a = dir.path().join("a.png");
    let img_b = dir.path().join("b.png");
    image::RgbaImage::from_pixel(16, 16, image::Rgba([255, 0, 0, 255]))
        .save(&img_a)
        .unwrap();
    image::RgbaImage::from_pixel(16, 16, image::Rgba([0, 0, 255, 255]))
        .save(&img_b)
        .unwrap();

    let transport = Arc::new(FakeAlbumTransport {
        sent: Mutex::new(Vec::new()),
    });
    let staged_vo = stage_attachment(
        &core,
        Attachment {
            chat: chat.clone(),
            path: img_a.clone(),
            kind: OutgoingMediaKind::Image,
            caption: None,
            reply_to: None,
            reply_chat: None,
            voice: None,
            view_once: true,
            hd: false,
            gif_playback: false,
            video_note: false,
        },
    )
    .await
    .unwrap();
    let delivery = upload_with(&core, transport.as_ref(), &staged_vo)
        .await
        .unwrap();
    assert!(delivery.message.view_once_message_v2.is_set());
    assert_eq!(
        delivery.message.get_base_message().get_ephemeral_expiration(),
        Some(86_400)
    );
    let vo_raw = raw_message(&core, &chat, &staged_vo.id).unwrap();
    assert!(vo_raw.view_once_message_v2.is_set());
    assert_eq!(
        vo_raw.get_base_message().get_ephemeral_expiration(),
        Some(86_400)
    );

    album_with(
        core.clone(),
        transport.clone(),
        AlbumRequest {
            chat: chat.clone(),
            items: vec![
                crate::domain::AlbumItem {
                    path: img_a,
                    kind: OutgoingMediaKind::Image,
                    caption: None,
                    hd: false,
                    gif_playback: false,
                },
                crate::domain::AlbumItem {
                    path: img_b,
                    kind: OutgoingMediaKind::Image,
                    caption: None,
                    hd: false,
                    gif_playback: false,
                },
            ],
            reply_to: None,
            reply_chat: None,
        },
    )
    .await;

    let sent = lock(&transport.sent);
    assert_eq!(sent.len(), 3);
    let children: Vec<_> = sent
        .iter()
        .filter(|(_, msg, _)| msg.associated_child_message.is_set())
        .collect();
    assert_eq!(children.len(), 2);
    for (id, msg, ephemeral) in children {
        assert_eq!(*ephemeral, 86_400);
        assert_eq!(
            msg.get_base_message().get_ephemeral_expiration(),
            Some(86_400)
        );
        let stored_raw = raw_message(&core, &chat, id).unwrap();
        assert_eq!(
            stored_raw.get_base_message().get_ephemeral_expiration(),
            Some(86_400)
        );
    }
}

#[test]
fn h2_forward_from_disappearing_chat_strips_ephemeral_context_fields() {
    let (_dir, core, store) = sqlite_rig();
    let disappearing_chat = ChatId::new(ANA);
    let normal_chat = ChatId::new(BOB);
    store
        .upsert_chat(&chat_summary(&disappearing_chat, 86_400))
        .unwrap();
    store.upsert_chat(&chat_summary(&normal_chat, 0)).unwrap();

    let mut ctx = wa::ContextInfo::default();
    ctx.expiration = Some(86_400);
    ctx.ephemeral_setting_timestamp = Some(1_700_000_123);
    let mut mode = wa::DisappearingMode::default();
    mode.initiator = Some(wa::disappearing_mode::Initiator::CHANGED_IN_CHAT);
    ctx.disappearing_mode = MessageField::some(mode);
    ctx.ephemeral_shared_secret = Some(vec![7u8; 32]);
    ctx.stanza_id = Some("Q-1".into());
    ctx.participant = Some(ANA.into());

    let mut ext = wa::message::ExtendedTextMessage::default();
    ext.text = Some("ephemeral secret".into());
    ext.context_info = MessageField::some(ctx);
    let mut raw = wa::Message::default();
    raw.extended_text_message = MessageField::some(ext);

    let now_ts = crate::whatsapp::core::now();
    let msg_id = MessageId::new("MSG-DISP-1");
    let item = MessageItem {
        id: msg_id.clone(),
        chat_id: disappearing_chat.clone(),
        sender_id: UserId::new(ANA),
        sender_name: "Ana".into(),
        outgoing: false,
        timestamp: now_ts,
        seq: 0,
        kind: MessageKind::Text("ephemeral secret".into()),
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
        kept: false,
        ephemeral_expiration: 86_400,
        ephemeral_start: now_ts,
        link_preview: None,
        label_ids: Vec::new(),
    };
    store.upsert_message(&item).unwrap();
    store
        .set_raw_message(&disappearing_chat, &msg_id, &raw.encode_to_vec())
        .unwrap();

    let deliveries = forward(&core, &disappearing_chat, &[msg_id], std::slice::from_ref(&normal_chat));
    assert_eq!(deliveries.len(), 1);
    let fwd = &deliveries[0].message;
    let fwd_ctx = fwd
        .extended_text_message
        .as_option()
        .unwrap()
        .context_info
        .as_option()
        .unwrap();
    assert_eq!(fwd_ctx.is_forwarded, Some(true));
    assert_eq!(fwd_ctx.expiration, None);
    assert_eq!(fwd_ctx.ephemeral_setting_timestamp, None);
    assert!(fwd_ctx.disappearing_mode.is_unset());
    assert_eq!(fwd_ctx.ephemeral_shared_secret, None);

    let persisted = raw_message(&core, &normal_chat, &deliveries[0].id).unwrap();
    let persisted_ctx = persisted
        .extended_text_message
        .as_option()
        .unwrap()
        .context_info
        .as_option()
        .unwrap();
    assert_eq!(persisted_ctx.expiration, None);
    assert_eq!(persisted_ctx.ephemeral_setting_timestamp, None);
    assert!(persisted_ctx.disappearing_mode.is_unset());
    assert_eq!(persisted_ctx.ephemeral_shared_secret, None);

    let mut nested_ctx = wa::ContextInfo::default();
    nested_ctx.expiration = Some(604_800);
    nested_ctx.ephemeral_setting_timestamp = Some(1_700_000_555);
    nested_ctx.disappearing_mode = MessageField::some(wa::DisappearingMode::default());
    nested_ctx.ephemeral_shared_secret = Some(vec![9u8; 32]);
    let mut nested_img = wa::message::ImageMessage::default();
    nested_img.context_info = MessageField::some(nested_ctx);
    let mut nested_inner = wa::Message::default();
    nested_inner.image_message = MessageField::some(nested_img);
    let mut parent_key = wa::MessageKey::default();
    parent_key.id = Some("PARENT-2".into());
    let mut wrapped =
        whatsapp_rust::wacore::proto_helpers::wrap_as_album_child(nested_inner, parent_key);
    strip_ephemeral_context_info(&mut wrapped);
    let inner_ctx = wrapped
        .get_base_message()
        .image_message
        .as_option()
        .unwrap()
        .context_info
        .as_option()
        .unwrap();
    assert_eq!(inner_ctx.expiration, None);
    assert_eq!(inner_ctx.ephemeral_setting_timestamp, None);
    assert!(inner_ctx.disappearing_mode.is_unset());
    assert_eq!(inner_ctx.ephemeral_shared_secret, None);
}
