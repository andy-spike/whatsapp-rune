use super::*;
use crate::storage::{ChatStore, SqliteChatStore};
use crate::whatsapp::ingest;
use crate::whatsapp::test_support::*;
use async_trait::async_trait;
use std::net::IpAddr;
use whatsapp_rust::types::events::ServerAck;

fn sqlite_core() -> (Arc<Core>, Arc<SqliteChatStore>, crate::bridge::AppBridge) {
    let store = Arc::new(SqliteChatStore::open_in_memory().unwrap());
    let (app, worker) = crate::bridge::channel(None);
    let dir = std::env::temp_dir().join(format!(
        "whatsapp-rune-out-wave5-{}",
        std::process::id()
    ));
    let _ = std::fs::create_dir_all(&dir);
    let core = Arc::new(Core::new(store.clone(), worker.sink(), dir));
    let own = jid::parse("15559999999@s.whatsapp.net").unwrap();
    core.set_own(Some(&own), None);
    (core, store, app)
}

#[tokio::test]
async fn h1_deliver_with_keeps_pending_sending_and_offline_row_until_server_ack() {
    let (core, store, _app) = sqlite_core();
    let chat = ChatId::new(ANA);
    store.upsert_chat(&core.blank_chat(&chat)).unwrap();
    let delivery = text(&core, &chat, "ack me".into(), None, Vec::new()).unwrap();
    let id = delivery.id.clone();

    let phase = deliver_with(core.clone(), delivery, |_, _, _, _| async { Ok(()) }).await;
    assert_eq!(phase, DeliveryPhase::AwaitingAck);
    assert_eq!(
        store.get_message(&chat, &id).unwrap().unwrap().receipt,
        ReceiptState::Pending
    );
    assert!(lock(&core.sending).contains_key(id.as_str()));
    assert!(store.has_queued_offline_send(&chat, &id).unwrap());

    ingest::server_ack(
        &core,
        &ServerAck::builder()
            .id(id.0.clone())
            .class("message".into())
            .from(jid::parse(ANA).unwrap())
            .build(),
    );
    assert_eq!(
        store.get_message(&chat, &id).unwrap().unwrap().receipt,
        ReceiptState::Sent
    );
    assert!(!lock(&core.sending).contains_key(id.as_str()));
    assert!(!store.has_queued_offline_send(&chat, &id).unwrap());

    let raced = text(&core, &chat, "early ack".into(), None, Vec::new()).unwrap();
    let raced_id = raced.id.clone();
    let race_core = core.clone();
    let race_id = raced_id.clone();
    let phase = deliver_with(core.clone(), raced, move |_, _, _, _| async move {
        ingest::server_ack(
            &race_core,
            &ServerAck::builder()
                .id(race_id.0.clone())
                .class("message".into())
                .from(jid::parse(ANA).unwrap())
                .build(),
        );
        Ok(())
    })
    .await;
    assert_eq!(phase, DeliveryPhase::AwaitingAck);
    assert_eq!(
        store.get_message(&chat, &raced_id).unwrap().unwrap().receipt,
        ReceiptState::Sent
    );
    assert!(!lock(&core.sending).contains_key(raced_id.as_str()));
    assert!(!store.has_queued_offline_send(&chat, &raced_id).unwrap());
}

#[test]
fn h8_reply_context_redacts_view_once_media_secrets() {
    let (core, store, _app) = sqlite_core();
    let chat = ChatId::new(ANA);
    store.upsert_chat(&core.blank_chat(&chat)).unwrap();
    let vo_id = MessageId::new("VO-SECRET");
    let vo_item = MessageItem {
        id: vo_id.clone(),
        chat_id: chat.clone(),
        sender_id: UserId::new(ANA),
        sender_name: "Ana".into(),
        outgoing: false,
        timestamp: now(),
        seq: 0,
        kind: MessageKind::Image {
            media: MediaMeta {
                mime_type: "image/jpeg".into(),
                ..MediaMeta::default()
            },
            caption: Some("secret caption".into()),
        },
        reply_to: None,
        reactions: Vec::new(),
        receipt: ReceiptState::Delivered,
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
    let mut image = wa::message::ImageMessage::default();
    image.url = Some("https://mmg.whatsapp.net/secret".into());
    image.direct_path = Some("/v/secret".into());
    image.media_key = Some(vec![7u8; 32]);
    image.jpeg_thumbnail = Some(vec![0xff, 0xd8, 0xff]);
    image.caption = Some("secret caption".into());
    image.view_once = Some(true);
    let mut inner = wa::Message::default();
    inner.image_message = MessageField::some(image);
    let raw = wrap_view_once(inner, true);
    store.upsert_message(&vo_item).unwrap();
    store
        .set_raw_message(&chat, &vo_id, &raw.encode_to_vec())
        .unwrap();

    let ctx = reply_context(&core, &chat, Some(&vo_id), None).expect("reply context");
    let quoted = ctx.quoted_message.as_option().expect("quoted message");
    assert!(quoted.image_message.is_unset());
    assert!(quoted.view_once_message_v2.is_unset());
    assert!(quoted.conversation.is_some());
    assert!(!quoted.conversation.as_deref().unwrap_or("").contains("secret caption"));
    let encoded = quoted.encode_to_vec();
    assert!(!encoded.windows(4).any(|w| w == [7u8; 4]));
    assert!(!encoded.windows(9).any(|w| w == b"/v/secret"));
    assert!(!encoded.windows(3).any(|w| w == [0xff, 0xd8, 0xff]));
}

#[test]
fn m1_wrap_view_once_uses_v2_extension_for_audio_only() {
    let mut audio = wa::message::AudioMessage::default();
    audio.mimetype = Some("audio/ogg; codecs=opus".into());
    audio.ptt = Some(true);
    let mut audio_msg = wa::Message::default();
    audio_msg.audio_message = MessageField::some(audio);
    let wrapped_audio = wrap_view_once(audio_msg, true);
    assert!(wrapped_audio.view_once_message_v2_extension.is_set());
    assert!(wrapped_audio.view_once_message_v2.is_unset());
    assert_eq!(
        wrapped_audio
            .view_once_message_v2_extension
            .as_option()
            .and_then(|w| w.message.as_option())
            .and_then(|m| m.audio_message.as_option())
            .and_then(|a| a.view_once),
        Some(true)
    );

    let mut image = wa::message::ImageMessage::default();
    image.mimetype = Some("image/jpeg".into());
    let mut image_msg = wa::Message::default();
    image_msg.image_message = MessageField::some(image);
    let wrapped_image = wrap_view_once(image_msg, true);
    assert!(wrapped_image.view_once_message_v2.is_set());
    assert!(wrapped_image.view_once_message_v2_extension.is_unset());

    let mut video = wa::message::VideoMessage::default();
    video.mimetype = Some("video/mp4".into());
    let mut video_msg = wa::Message::default();
    video_msg.video_message = MessageField::some(video);
    let wrapped_video = wrap_view_once(video_msg, true);
    assert!(wrapped_video.view_once_message_v2.is_set());
    assert!(wrapped_video.view_once_message_v2_extension.is_unset());
}

#[tokio::test]
async fn m7_ssrf_guards_reject_non_public_ips_and_loopback_urls() {
    for blocked in [
        "127.0.0.1",
        "10.0.0.1",
        "172.16.0.1",
        "192.168.1.1",
        "169.254.169.254",
        "100.64.0.1",
        "0.0.0.0",
        "224.0.0.1",
        "::1",
        "::",
        "fe80::1",
        "fc00::1",
        "::ffff:127.0.0.1",
    ] {
        let ip: IpAddr = blocked.parse().unwrap();
        assert!(!is_public_ip(ip), "expected blocked IP: {blocked}");
    }
    for allowed in ["93.184.216.34", "2606:2800:220:1:248:1893:25c8:1946"] {
        let ip: IpAddr = allowed.parse().unwrap();
        assert!(is_public_ip(ip), "expected public IP: {allowed}");
    }
    assert!(fetch_link_metadata("https://127.0.0.1/").await.is_none());
    assert!(fetch_link_metadata("https://localhost/").await.is_none());
    assert!(fetch_link_metadata("https://user:pass@93.184.216.34/").await.is_none());
    assert!(fetch_link_metadata("http://93.184.216.34/").await.is_none());
    assert!(fetch_link_metadata("https://internal.local/").await.is_none());
    assert!(fetch_link_metadata("https://svc.internal/").await.is_none());
}

struct OfflineAlbumTransport {
    logged_in: bool,
}

#[async_trait]
impl MediaUploader for OfflineAlbumTransport {
    async fn upload_media(
        &self,
        id: &MessageId,
        bytes: Vec<u8>,
        _media_type: MediaType,
    ) -> std::result::Result<UploadFields, String> {
        Ok(UploadFields {
            url: format!("https://example.invalid/{}", id.as_str()),
            direct_path: format!("/v/{}", id.as_str()),
            media_key: [1; 32],
            file_enc_sha256: [2; 32],
            file_sha256: [3; 32],
            file_length: bytes.len() as u64,
            media_key_timestamp: 1,
            streaming_sidecar: None,
        })
    }
}

#[async_trait]
impl AlbumTransport for OfflineAlbumTransport {
    async fn send_message(
        &self,
        _chat: ChatId,
        _id: MessageId,
        _message: wa::Message,
        _ephemeral: u32,
    ) -> std::result::Result<(), String> {
        Err("timed out".to_owned())
    }

    fn is_logged_in(&self) -> bool {
        self.logged_in
    }
}

#[tokio::test]
async fn l1_album_item_queued_offline_schedules_flush_only_when_logged_in() {
    let dir = crate::media::test_dir::TestDir::new();
    let photo = dir.path().join("a.png");
    image::RgbImage::from_pixel(8, 8, image::Rgb([10, 20, 30]))
        .save(&photo)
        .unwrap();
    for logged_in in [false, true] {
        let (core, store, _app) = sqlite_core();
        let chat = ChatId::new(ANA);
        store.upsert_chat(&core.blank_chat(&chat)).unwrap();
        let transport: Arc<dyn AlbumTransport> = Arc::new(OfflineAlbumTransport { logged_in });
        album_with(
            core.clone(),
            transport,
            AlbumRequest {
                chat: chat.clone(),
                items: vec![
                    crate::domain::AlbumItem {
                        path: photo.clone(),
                        kind: OutgoingMediaKind::Image,
                        caption: None,
                        hd: false,
                        gif_playback: false,
                    },
                    crate::domain::AlbumItem {
                        path: dir.path().join("missing.png"),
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
        assert_eq!(core.take_offline_flush_requested(), logged_in);
    }
}
