use super::*;
use crate::media::test_dir::TestDir;
use crate::storage::{ChatStore, SqliteChatStore};
use crate::whatsapp::test_support::*;
use async_trait::async_trait;
use std::process::{Command, Stdio};
use std::sync::Mutex;

const VIDEO_SECRETS: [&str; 4] = ["40.6892", "074.0445", "SecretHome", "PrivatePhone"];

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

fn bytes_contain(haystack: &[u8], needle: &[u8]) -> bool {
    !needle.is_empty() && haystack.windows(needle.len()).any(|window| window == needle)
}

fn synthesize_tagged_mp4(path: &Path) -> bool {
    let status = Command::new("ffmpeg")
        .args([
            "-nostdin",
            "-hide_banner",
            "-loglevel",
            "error",
            "-f",
            "lavfi",
            "-i",
            "color=c=green:s=64x64:d=1",
            "-f",
            "lavfi",
            "-i",
            "anullsrc=r=16000:cl=mono",
            "-t",
            "1",
            "-shortest",
            "-c:v",
            "mpeg4",
            "-c:a",
            "aac",
            "-metadata",
            "location=+40.6892-074.0445/",
            "-metadata",
            "title=SecretHome",
            "-metadata:s:v:0",
            "comment=PrivatePhone",
            "-y",
        ])
        .arg(path)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    status.is_ok_and(|s| s.success()) && path.is_file()
}

fn assert_no_video_secrets(bytes: &[u8], context: &str) {
    for secret in VIDEO_SECRETS {
        assert!(
            !bytes_contain(bytes, secret.as_bytes()),
            "{context} leaked {secret}"
        );
    }
}

struct RecordingAlbumTransport {
    uploaded: Mutex<Vec<(MediaType, Vec<u8>)>>,
}

#[async_trait]
impl MediaUploader for RecordingAlbumTransport {
    async fn upload_media(
        &self,
        _id: &MessageId,
        bytes: Vec<u8>,
        media_type: MediaType,
    ) -> std::result::Result<UploadFields, String> {
        lock(&self.uploaded).push((media_type, bytes));
        Ok(UploadFields {
            url: "https://mmg.whatsapp.net/d/f/test".into(),
            direct_path: "/d/f/test".into(),
            media_key: [1u8; 32],
            file_enc_sha256: [2u8; 32],
            file_sha256: [3u8; 32],
            file_length: 128,
            media_key_timestamp: 1_700_000_000,
            streaming_sidecar: None,
        })
    }
}

#[async_trait]
impl AlbumTransport for RecordingAlbumTransport {
    async fn send_message(
        &self,
        _chat: ChatId,
        _id: MessageId,
        _message: wa::Message,
        _ephemeral: u32,
    ) -> std::result::Result<(), String> {
        Ok(())
    }
}

#[tokio::test]
async fn stage_attachment_strips_metadata_from_video_variants() {
    let (dir, core, store, _app) = sqlite_rig();
    let chat = ChatId::new(ANA);
    store.upsert_chat(&core.blank_chat(&chat)).unwrap();

    let source = dir.path().join("gps.mp4");
    assert!(synthesize_tagged_mp4(&source), "ffmpeg failed to synthesize tagged mp4");
    let source_bytes = std::fs::read(&source).unwrap();
    assert!(bytes_contain(&source_bytes, b"SecretHome"));

    for (label, gif_playback, video_note, view_once) in [
        ("regular", false, false, false),
        ("ptv", false, true, false),
        ("gif", true, false, false),
        ("view_once", false, false, true),
    ] {
        let staged = stage_attachment(
            &core,
            Attachment {
                chat: chat.clone(),
                path: source.clone(),
                kind: OutgoingMediaKind::Video,
                caption: None,
                reply_to: None,
                reply_chat: None,
                voice: None,
                view_once,
                hd: false,
                gif_playback,
                video_note,
            },
        )
        .await
        .expect(label);
        let media = staged.kind.media().unwrap();
        let cached = media.local_path.as_ref().unwrap();
        assert_ne!(cached, &source);
        let clean_bytes = std::fs::read(cached).unwrap();
        assert_no_video_secrets(&clean_bytes, label);
        assert_eq!(media.size_bytes, Some(clean_bytes.len() as u64));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(cached).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }
    }
    assert_eq!(std::fs::read(&source).unwrap(), source_bytes);
}

#[tokio::test]
async fn album_strips_metadata_from_video_items_before_upload() {
    let (dir, core, store, _app) = sqlite_rig();
    let chat = ChatId::new(ANA);
    store.upsert_chat(&core.blank_chat(&chat)).unwrap();

    let video = dir.path().join("album_gps.mp4");
    assert!(synthesize_tagged_mp4(&video), "ffmpeg failed to synthesize tagged mp4");
    let photo = dir.path().join("album.png");
    image::RgbaImage::from_pixel(16, 16, image::Rgba([20, 200, 90, 255]))
        .save(&photo)
        .unwrap();

    let transport = Arc::new(RecordingAlbumTransport {
        uploaded: Mutex::new(Vec::new()),
    });
    album_with(
        core.clone(),
        transport.clone(),
        AlbumRequest {
            chat: chat.clone(),
            items: vec![
                crate::domain::AlbumItem {
                    path: video,
                    kind: OutgoingMediaKind::Video,
                    caption: None,
                    hd: false,
                    gif_playback: false,
                },
                crate::domain::AlbumItem {
                    path: photo,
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

    let uploaded = lock(&transport.uploaded);
    let video_uploads: Vec<_> = uploaded
        .iter()
        .filter(|(media_type, _)| *media_type == MediaType::Video)
        .collect();
    assert_eq!(video_uploads.len(), 1);
    assert_no_video_secrets(&video_uploads[0].1, "album upload");

    for message in store.list_messages(&chat, None, 10).unwrap() {
        if let MessageKind::Video { media, .. } = message.kind {
            let cached = media.local_path.unwrap();
            assert_no_video_secrets(&std::fs::read(cached).unwrap(), "album cached video");
        }
    }
}

#[tokio::test]
async fn corrupt_video_fails_closed_without_queueing_or_caching() {
    let (dir, core, store, app) = sqlite_rig();
    let chat = ChatId::new(ANA);
    store.upsert_chat(&core.blank_chat(&chat)).unwrap();

    let corrupt = dir.path().join("corrupt.mp4");
    std::fs::write(&corrupt, b"not a valid video SecretHome +40.6892-074.0445/").unwrap();

    let staged = stage_attachment(
        &core,
        Attachment {
            chat: chat.clone(),
            path: corrupt,
            kind: OutgoingMediaKind::Video,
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
    .await;
    assert!(staged.is_none());
    assert!(store.list_messages(&chat, None, 10).unwrap().is_empty());
    let leftovers: Vec<_> = std::fs::read_dir(&core.media_dir)
        .map(|entries| entries.flatten().collect())
        .unwrap_or_default();
    assert!(leftovers.is_empty(), "leftover cached files: {leftovers:?}");

    let mut events = Vec::new();
    app.drain_events(&mut events);
    assert!(events.iter().any(|event| matches!(
        event,
        BackendEvent::Error { chat: Some(err_chat), message }
            if err_chat == &chat && message == "Couldn't prepare the video for sending."
    )));
}
