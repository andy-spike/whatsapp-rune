use super::*;
use crate::domain::ChatSummary;
use crate::media::test_dir::TestDir;
use crate::storage::{ChatStore, OfflineActionKind, SqliteChatStore};
use crate::whatsapp::actions::{OfflineExecResult, flush_offline_queue_with};
use crate::whatsapp::test_support::*;
use std::sync::Mutex;

fn sqlite_rig() -> (TestDir, Arc<Core>, Arc<SqliteChatStore>, crate::bridge::AppBridge) {
    let dir = TestDir::new();
    let store = Arc::new(SqliteChatStore::open_in_memory().unwrap());
    let (app, worker) = crate::bridge::channel(None);
    let core = Arc::new(Core::new(
        store.clone(),
        worker.sink(),
        dir.path().join("cache"),
    ));
    core.set_own(jid::parse("15559999999@s.whatsapp.net").as_ref(), None);
    (dir, core, store, app)
}

fn chat_summary(core: &Core, chat: &ChatId, ephemeral_expiration: u32) -> ChatSummary {
    let mut summary = core.blank_chat(chat);
    summary.ephemeral_expiration = ephemeral_expiration;
    summary
}

fn write_animated_gif(path: &Path) {
    use image::codecs::gif::{GifEncoder, Repeat};
    use image::{Delay, Frame, Rgba, RgbaImage};
    let file = std::fs::File::create(path).unwrap();
    let mut encoder = GifEncoder::new(file);
    encoder.set_repeat(Repeat::Infinite).unwrap();
    let frame_a = Frame::from_parts(
        RgbaImage::from_pixel(16, 16, Rgba([255, 0, 0, 255])),
        0,
        0,
        Delay::from_numer_denom_ms(100, 1),
    );
    let frame_b = Frame::from_parts(
        RgbaImage::from_pixel(16, 16, Rgba([0, 0, 255, 255])),
        0,
        0,
        Delay::from_numer_denom_ms(100, 1),
    );
    encoder.encode_frame(frame_a).unwrap();
    encoder.encode_frame(frame_b).unwrap();
}

#[tokio::test]
async fn deliver_with_and_offline_flush_persist_updated_ephemeral_expiration() {
    let (_dir, core, store, app) = sqlite_rig();
    let chat = ChatId::new(ANA);
    store.upsert_chat(&chat_summary(&core, &chat, 0)).unwrap();

    let delivery = prepare_text(&core, &chat, "hello".into(), None, None, Vec::new()).unwrap();
    let id = delivery.id.clone();
    assert_eq!(
        store.get_message(&chat, &id).unwrap().unwrap().ephemeral_expiration,
        0
    );

    store.upsert_chat(&chat_summary(&core, &chat, 86_400)).unwrap();
    let sent_exp = Arc::new(Mutex::new(None));
    let sent_exp_clone = sent_exp.clone();
    let phase = deliver_with(core.clone(), delivery, move |_c, _id, _m, exp| async move {
        *lock(&sent_exp_clone) = Some(exp);
        Ok(())
    })
    .await;
    assert_eq!(phase, DeliveryPhase::AwaitingAck);
    assert_eq!(*lock(&sent_exp), Some(86_400));
    assert_eq!(
        store.get_message(&chat, &id).unwrap().unwrap().ephemeral_expiration,
        86_400
    );
    let mut events = Vec::new();
    app.drain_events(&mut events);
    assert!(events.iter().any(|e| matches!(
        e,
        BackendEvent::MessageUpserted(m) if m.id == id && m.ephemeral_expiration == 86_400
    )));

    let chat2 = ChatId::new(BOB);
    store.upsert_chat(&chat_summary(&core, &chat2, 0)).unwrap();
    let offline_delivery =
        prepare_text(&core, &chat2, "queued".into(), None, None, Vec::new()).unwrap();
    let offline_id = offline_delivery.id.clone();
    store
        .enqueue_offline_action(
            &chat2,
            &OfflineActionKind::SendMessage {
                message_id: offline_id.clone(),
                handed_to_socket: false,
            },
            now(),
        )
        .unwrap();
    store.upsert_chat(&chat_summary(&core, &chat2, 3_600)).unwrap();

    lock(&core.sending).remove(offline_id.as_str());

    let flushed_exp = Arc::new(Mutex::new(None));
    let flushed_exp_clone = flushed_exp.clone();
    flush_offline_queue_with(
        core.clone(),
        || true,
        move |_c, _kind, payload, _range| {
            let flushed_exp_inner = flushed_exp_clone.clone();
            async move {
                *lock(&flushed_exp_inner) = payload.map(|(_, exp)| exp);
                OfflineExecResult::Succeeded
            }
        },
    )
    .await;
    assert_eq!(*lock(&flushed_exp), Some(3_600));
    assert_eq!(
        store
            .get_message(&chat2, &offline_id)
            .unwrap()
            .unwrap()
            .ephemeral_expiration,
        3_600
    );
    let mut flush_events = Vec::new();
    app.drain_events(&mut flush_events);
    assert!(flush_events.iter().any(|e| matches!(
        e,
        BackendEvent::MessageUpserted(m) if m.id == offline_id && m.ephemeral_expiration == 3_600
    )));
}

#[test]
fn newsletter_media_upload_helpers_and_plaintext_protos() {
    assert_eq!(base64_url_safe_no_pad(b""), "");
    assert_eq!(base64_url_safe_no_pad(b"f"), "Zg");
    assert_eq!(base64_url_safe_no_pad(b"fo"), "Zm8");
    assert_eq!(base64_url_safe_no_pad(b"foo"), "Zm9v");
    assert_eq!(base64_url_safe_no_pad(&[0xfb, 0xff, 0xfe]), "-__-");

    let hash = [0xab; 32];
    let token = base64_url_safe_no_pad(&hash);
    let img_req = build_newsletter_upload_request(
        "mmg.whatsapp.net",
        NewsletterUploadKind::Image,
        "auth-tok",
        &token,
    )
    .unwrap();
    assert_eq!(
        img_req.url,
        format!("https://mmg.whatsapp.net/newsletter/newsletter-image/{token}?auth=auth-tok&token={token}")
    );
    assert_eq!(
        img_req.headers.get("Content-Type").map(String::as_str),
        Some("application/octet-stream")
    );
    assert_eq!(
        img_req.headers.get("Origin").map(String::as_str),
        Some("https://web.whatsapp.com")
    );
    assert!(
        build_newsletter_upload_request(
            "bad/host",
            NewsletterUploadKind::Video,
            "auth",
            &token,
        )
        .is_err()
    );

    let parsed = parse_newsletter_upload_response(
        200,
        br#"{"url":"https://mmg.whatsapp.net/newsletter/newsletter-image/abc","direct_path":"/newsletter/newsletter-image/abc"}"#,
        hash,
        42,
    )
    .unwrap();
    assert_eq!(parsed.direct_path, "/newsletter/newsletter-image/abc");
    assert!(parse_newsletter_upload_response(403, b"{}", hash, 42).is_err());
    assert!(parse_newsletter_upload_response(200, br#"{"url":"","direct_path":""}"#, hash, 42).is_err());

    let img_msg = newsletter_image_message(
        parsed,
        "image/jpeg".into(),
        vec![1, 2, 3],
        Some("caption".into()),
    );
    let img = img_msg.image_message.as_option().unwrap();
    assert!(img.direct_path.as_deref().unwrap().starts_with("/newsletter/newsletter-image/"));
    assert_eq!(img.file_sha256.as_deref(), Some(hash.as_slice()));
    assert_eq!(img.url.as_deref(), Some("https://mmg.whatsapp.net/newsletter/newsletter-image/abc"));
    assert_eq!(img.media_key, None);
    assert_eq!(img.file_enc_sha256, None);

    let vid_upload = parse_newsletter_upload_response(
        200,
        br#"{"url":"https://mmg.whatsapp.net/newsletter/newsletter-video/xyz","direct_path":"/newsletter/newsletter-video/xyz"}"#,
        hash,
        128,
    )
    .unwrap();
    let vid_msg = newsletter_video_message(vid_upload, "video/mp4".into(), vec![4, 5], None);
    let vid = vid_msg.video_message.as_option().unwrap();
    assert!(vid.direct_path.as_deref().unwrap().starts_with("/newsletter/newsletter-video/"));
    assert_eq!(vid.file_sha256.as_deref(), Some(hash.as_slice()));
    assert_eq!(vid.url.as_deref(), Some("https://mmg.whatsapp.net/newsletter/newsletter-video/xyz"));
    assert_eq!(vid.media_key, None);
    assert_eq!(vid.file_enc_sha256, None);
}

#[tokio::test]
async fn stage_attachment_transcodes_gif_to_mp4_video() {
    if std::process::Command::new("ffmpeg")
        .arg("-version")
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .is_err()
    {
        return;
    }
    let (dir, core, store, _app) = sqlite_rig();
    let chat = ChatId::new(ANA);
    store.upsert_chat(&chat_summary(&core, &chat, 0)).unwrap();
    let gif_path = dir.path().join("anim.gif");
    write_animated_gif(&gif_path);

    let staged = stage_attachment(
        &core,
        Attachment {
            chat: chat.clone(),
            path: gif_path.clone(),
            kind: OutgoingMediaKind::Image,
            caption: None,
            reply_to: None,
            reply_chat: None,
            voice: None,
            view_once: false,
            hd: false,
            gif_playback: true,
            video_note: false,
        },
    )
    .await
    .expect("gif staged as mp4");
    match staged.kind {
        MessageKind::Video {
            media,
            gif_playback,
            ptv,
            ..
        } => {
            assert!(gif_playback);
            assert!(!ptv);
            assert_eq!(media.mime_type, "video/mp4");
            let local = media.local_path.expect("cached mp4 path");
            assert_eq!(local.extension().and_then(|e| e.to_str()), Some("mp4"));
            let bytes = std::fs::read(&local).unwrap();
            assert!(bytes.windows(4).any(|w| w == b"ftyp"));
            assert!(!bytes.starts_with(&[0xff, 0xd8]));
            assert!(!bytes.starts_with(b"GIF8"));
        }
        other => panic!("expected video gif, got {other:?}"),
    }

    let doc_staged = stage_attachment(
        &core,
        Attachment {
            chat,
            path: gif_path,
            kind: OutgoingMediaKind::Document,
            caption: None,
            reply_to: None,
            reply_chat: None,
            voice: None,
            view_once: false,
            hd: false,
            gif_playback: false,
            video_note: false,
        },
    )
    .await
    .expect("gif document staged");
    assert!(matches!(doc_staged.kind, MessageKind::Document { .. }));
}
