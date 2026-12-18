use std::io::{Seek, SeekFrom, Write};
use std::sync::Arc;
use std::time::{Duration, Instant};

use super::*;
use crate::bridge;
use crate::storage::{ChatStore, MediaShaSibling, SqliteChatStore};

#[test]
pub fn progress_writer_persists_bytes_and_emits_throttled_monotonic_progress() {
    let (app, worker) = bridge::channel(None);
    let core = Arc::new(Core::new(
        Arc::new(SqliteChatStore::open_in_memory().unwrap()),
        worker.sink(),
        std::env::temp_dir(),
    ));
    let path = std::env::temp_dir().join(format!("wr-progress-{}.bin", std::process::id()));
    let _ = std::fs::remove_file(&path);
    let chat = ChatId::new("c");
    let id = MessageId::new("m");
    let mut writer = ProgressWriter {
        inner: std::fs::File::create(&path).unwrap(),
        core,
        chat: chat.clone(),
        id: id.clone(),
        media: MediaMeta {
            mime_type: "image/jpeg".into(),
            size_bytes: Some(10_000),
            status: MediaStatus::Downloading(0.0),
            ..MediaMeta::default()
        },
        total: 10_000,
        written: 0,
        last_emitted_at: Instant::now() - Duration::from_millis(100),
        last_emitted_pct: 0.0,
    };
    let chunks = [
        vec![1u8; 300],
        vec![2u8; 100],
        vec![3u8; 200],
        vec![4u8; 100],
    ];
    writer.write_all(&chunks[0]).unwrap();
    writer.write_all(&chunks[1]).unwrap();
    std::thread::sleep(Duration::from_millis(70));
    writer.write_all(&chunks[2]).unwrap();
    writer.write_all(&chunks[3]).unwrap();
    writer.flush().unwrap();
    let contents = std::fs::read(&path).unwrap();
    let expected: Vec<u8> = chunks.concat();
    assert_eq!(contents, expected);
    writer.truncate(0).unwrap();
    let position = writer.seek(SeekFrom::Start(0)).unwrap();
    assert_eq!(position, 0);
    drop(writer);
    std::fs::remove_file(&path).unwrap();

    let mut events = Vec::new();
    app.drain_events(&mut events);
    let progress: Vec<f32> = events
        .iter()
        .filter_map(|event| match event {
            BackendEvent::MediaUpdated {
                chat: event_chat,
                message_id,
                media,
            } if event_chat == &chat && message_id == &id => match &media.status {
                MediaStatus::Downloading(pct) => Some(*pct),
                _ => None,
            },
            _ => None,
        })
        .collect();
    assert_eq!(progress.len(), 2);
    assert!((progress[0] - 0.03).abs() < 1e-6);
    assert!((progress[1] - 0.06).abs() < 1e-6);
    assert!(progress.windows(2).all(|pair| pair[1] > pair[0]));
}

use whatsapp_rust::waproto::protobuf::MessageField;

#[test]
pub fn patch_media_direct_path_updates_every_downloadable_message_kind() {
    let mut image = wa::message::ImageMessage::default();
    image.direct_path = Some("/old".into());
    image.url = Some("https://old".into());
    image.static_url = Some("https://static".into());
    image.media_key = Some(vec![7; 32]);
    image.file_sha256 = Some(vec![3; 32]);
    image.file_enc_sha256 = Some(vec![8; 32]);
    image.file_length = Some(42);
    let mut message = wa::Message::default();
    message.image_message = MessageField::some(image);
    assert!(patch_media_direct_path(&mut message, "/fresh"));
    let image = message.image_message.as_option().unwrap();
    assert_eq!(image.direct_path.as_deref(), Some("/fresh"));
    assert_eq!(image.url, None);
    assert_eq!(image.static_url, None);
    assert_eq!(image.file_enc_sha256, None);
    assert_eq!(image.media_key.as_deref(), Some(&[7u8; 32][..]));
    assert_eq!(image.file_length, Some(42));

    let mut video = wa::message::VideoMessage::default();
    video.direct_path = Some("/old".into());
    video.url = Some("https://old".into());
    video.static_url = Some("https://static".into());
    video.file_enc_sha256 = Some(vec![8; 32]);
    let mut message = wa::Message::default();
    message.video_message = MessageField::some(video);
    assert!(patch_media_direct_path(&mut message, "/fresh"));
    let video = message.video_message.as_option().unwrap();
    assert_eq!(video.direct_path.as_deref(), Some("/fresh"));
    assert_eq!(video.url, None);
    assert_eq!(video.static_url, None);
    assert_eq!(video.file_enc_sha256, None);

    let mut ptv = wa::message::VideoMessage::default();
    ptv.direct_path = Some("/old".into());
    ptv.url = Some("https://old".into());
    ptv.static_url = Some("https://static".into());
    ptv.file_enc_sha256 = Some(vec![8; 32]);
    let mut message = wa::Message::default();
    message.ptv_message = MessageField::some(ptv);
    assert!(patch_media_direct_path(&mut message, "/fresh"));
    let ptv = message.ptv_message.as_option().unwrap();
    assert_eq!(ptv.direct_path.as_deref(), Some("/fresh"));
    assert_eq!(ptv.url, None);
    assert_eq!(ptv.static_url, None);
    assert_eq!(ptv.file_enc_sha256, None);

    let mut audio = wa::message::AudioMessage::default();
    audio.direct_path = Some("/old".into());
    audio.url = Some("https://old".into());
    audio.file_enc_sha256 = Some(vec![8; 32]);
    let mut message = wa::Message::default();
    message.audio_message = MessageField::some(audio);
    assert!(patch_media_direct_path(&mut message, "/fresh"));
    let audio = message.audio_message.as_option().unwrap();
    assert_eq!(audio.direct_path.as_deref(), Some("/fresh"));
    assert_eq!(audio.url, None);
    assert_eq!(audio.file_enc_sha256, None);

    let mut document = wa::message::DocumentMessage::default();
    document.direct_path = Some("/old".into());
    document.url = Some("https://old".into());
    document.file_enc_sha256 = Some(vec![8; 32]);
    let mut message = wa::Message::default();
    message.document_message = MessageField::some(document);
    assert!(patch_media_direct_path(&mut message, "/fresh"));
    let document = message.document_message.as_option().unwrap();
    assert_eq!(document.direct_path.as_deref(), Some("/fresh"));
    assert_eq!(document.url, None);
    assert_eq!(document.file_enc_sha256, None);

    let mut sticker = wa::message::StickerMessage::default();
    sticker.direct_path = Some("/old".into());
    sticker.url = Some("https://old".into());
    sticker.file_enc_sha256 = Some(vec![8; 32]);
    let mut message = wa::Message::default();
    message.sticker_message = MessageField::some(sticker);
    assert!(patch_media_direct_path(&mut message, "/fresh"));
    let sticker = message.sticker_message.as_option().unwrap();
    assert_eq!(sticker.direct_path.as_deref(), Some("/fresh"));
    assert_eq!(sticker.url, None);
    assert_eq!(sticker.file_enc_sha256, None);

    let mut text = wa::Message::text("no media");
    assert!(!patch_media_direct_path(&mut text, "/fresh"));
}

#[test]
pub fn patch_media_key_updates_every_downloadable_message_kind() {
    let key = [5u8; 32];
    let mut message = wa::Message::default();
    message.image_message = MessageField::some(wa::message::ImageMessage::default());
    assert!(patch_media_key(&mut message, &key));
    assert_eq!(
        message
            .image_message
            .as_option()
            .unwrap()
            .media_key
            .as_deref(),
        Some(&key[..])
    );

    let mut message = wa::Message::default();
    message.video_message = MessageField::some(wa::message::VideoMessage::default());
    assert!(patch_media_key(&mut message, &key));
    assert_eq!(
        message
            .video_message
            .as_option()
            .unwrap()
            .media_key
            .as_deref(),
        Some(&key[..])
    );

    let mut message = wa::Message::default();
    message.ptv_message = MessageField::some(wa::message::VideoMessage::default());
    assert!(patch_media_key(&mut message, &key));
    assert_eq!(
        message
            .ptv_message
            .as_option()
            .unwrap()
            .media_key
            .as_deref(),
        Some(&key[..])
    );

    let mut message = wa::Message::default();
    message.audio_message = MessageField::some(wa::message::AudioMessage::default());
    assert!(patch_media_key(&mut message, &key));
    assert_eq!(
        message
            .audio_message
            .as_option()
            .unwrap()
            .media_key
            .as_deref(),
        Some(&key[..])
    );

    let mut message = wa::Message::default();
    message.document_message = MessageField::some(wa::message::DocumentMessage::default());
    assert!(patch_media_key(&mut message, &key));
    assert_eq!(
        message
            .document_message
            .as_option()
            .unwrap()
            .media_key
            .as_deref(),
        Some(&key[..])
    );

    let mut message = wa::Message::default();
    message.sticker_message = MessageField::some(wa::message::StickerMessage::default());
    assert!(patch_media_key(&mut message, &key));
    assert_eq!(
        message
            .sticker_message
            .as_option()
            .unwrap()
            .media_key
            .as_deref(),
        Some(&key[..])
    );

    let mut text = wa::Message::text("no media");
    assert!(!patch_media_key(&mut text, &key));
}

#[test]
pub fn media_file_sha256_returns_only_thirty_two_byte_hashes() {
    let mut image = wa::message::ImageMessage::default();
    image.file_sha256 = Some(vec![1; 32]);
    let mut message = wa::Message::default();
    message.image_message = MessageField::some(image);
    assert_eq!(media_file_sha256(&message), Some(&[1u8; 32][..]));

    let mut too_short = wa::message::ImageMessage::default();
    too_short.file_sha256 = Some(vec![1; 31]);
    let mut message = wa::Message::default();
    message.image_message = MessageField::some(too_short);
    assert_eq!(media_file_sha256(&message), None);
    assert_eq!(media_file_sha256(&wa::Message::text("none")), None);
}

#[test]
pub fn patched_media_without_encrypted_hash_uses_reupload_params() {
    let mut image = wa::message::ImageMessage::default();
    image.direct_path = Some("/old".into());
    image.file_enc_sha256 = Some(vec![8; 32]);
    image.media_key = Some(vec![9; 32]);
    image.file_sha256 = Some(vec![4; 32]);
    image.file_length = Some(123);
    let mut message = wa::Message::default();
    message.image_message = MessageField::some(image);
    assert!(patch_media_direct_path(&mut message, "/fresh"));
    let source = downloadable(&message).unwrap();
    assert!(source.file_enc_sha256().is_none());
    let params = super::recovery::reupload_params_if_needed(source)
        .unwrap()
        .expect("reupload params");
    assert_eq!(params.direct_path(), Some("/fresh"));
    assert_eq!(params.media_key(), Some(&[9u8; 32][..]));
    assert_eq!(params.file_sha256(), Some(&[4u8; 32][..]));
    assert!(!params.requires_encrypted_hash());

    let mut complete = wa::message::ImageMessage::default();
    complete.direct_path = Some("/old".into());
    complete.file_enc_sha256 = Some(vec![8; 32]);
    complete.media_key = Some(vec![9; 32]);
    complete.file_sha256 = Some(vec![4; 32]);
    let mut message = wa::Message::default();
    message.image_message = MessageField::some(complete);
    let source = downloadable(&message).unwrap();
    assert!(
        super::recovery::reupload_params_if_needed(source)
            .unwrap()
            .is_none()
    );
}

#[tokio::test]
pub async fn local_sibling_reuse_copies_verified_file_and_rejects_corrupted_source() {
    use crate::media::test_dir::TestDir;
    let dir = TestDir::new();
    let (app, worker) = bridge::channel(None);
    let store = Arc::new(SqliteChatStore::open_in_memory().unwrap());
    let core = Core::new(store, worker.sink(), dir.path().join("media-cache"));
    let chat = ChatId::new("15551230001@s.whatsapp.net");
    let bytes = b"verified sibling media bytes".to_vec();
    let expected = super::recovery::sha256_bytes(&bytes);
    let good_source = dir.path().join("good.bin");
    let bad_source = dir.path().join("bad.bin");
    std::fs::write(&good_source, &bytes).unwrap();
    std::fs::write(&bad_source, b"corrupted sibling bytes").unwrap();

    let bad_dest = dir.path().join("bad-dest.bin");
    assert!(!super::recovery::verified_copy(&bad_source, &bad_dest, &expected).await);
    assert!(!bad_dest.exists());
    let good_dest = dir.path().join("good-dest.bin");
    assert!(super::recovery::verified_copy(&good_source, &good_dest, &expected).await);
    assert_eq!(std::fs::read(&good_dest).unwrap(), bytes);

    let message = placeholder(&chat, "m1");
    let dest = dir.path().join("sibling-dest.bin");
    let corrupted = MediaShaSibling {
        chat_id: ChatId::new("other@s.whatsapp.net"),
        message_id: MessageId::new("s1"),
        local_path: Some(bad_source),
        raw_proto: None,
        timestamp: 20,
    };
    assert!(
        !super::recovery::reuse_local_media(
            &core,
            &message,
            &expected,
            std::slice::from_ref(&corrupted),
            &dest,
        )
        .await
    );
    assert!(!dest.exists());
    let healthy = MediaShaSibling {
        chat_id: ChatId::new("other@s.whatsapp.net"),
        message_id: MessageId::new("s2"),
        local_path: Some(good_source),
        raw_proto: None,
        timestamp: 10,
    };
    assert!(
        super::recovery::reuse_local_media(
            &core,
            &message,
            &expected,
            &[corrupted, healthy],
            &dest
        )
        .await
    );
    assert_eq!(tokio::fs::read(&dest).await.unwrap(), bytes);
    drop(app);
}

#[test]
pub fn reupload_params_skip_stale_ciphertext_hash_and_keep_plaintext_integrity() {
    let mut image = wa::message::ImageMessage::default();
    image.direct_path = Some("/old".into());
    image.media_key = Some(vec![9; 32]);
    image.file_sha256 = Some(vec![4; 32]);
    image.file_enc_sha256 = Some(vec![8; 32]);
    image.file_length = Some(123);
    let mut message = wa::Message::default();
    message.image_message = MessageField::some(image);
    let source = downloadable(&message).unwrap();
    let params = reupload_download_params(source, "/fresh".into(), &[9; 32]).unwrap();
    assert_eq!(params.direct_path(), Some("/fresh"));
    assert_eq!(params.media_key(), Some(&[9u8; 32][..]));
    assert_eq!(params.file_sha256(), Some(&[4u8; 32][..]));
    assert_eq!(params.file_length(), Some(123));
    assert!(!params.requires_encrypted_hash());

    let mut incomplete = wa::message::ImageMessage::default();
    incomplete.media_key = Some(vec![9; 32]);
    incomplete.file_length = Some(123);
    let mut message = wa::Message::default();
    message.image_message = MessageField::some(incomplete);
    let source = downloadable(&message).unwrap();
    assert!(reupload_download_params(source, "/fresh".into(), &[9; 32]).is_err());
}

pub fn placeholder(chat: &ChatId, id: &str) -> MessageItem {
    MessageItem {
        id: MessageId::new(id),
        chat_id: chat.clone(),
        sender_id: UserId::new("15551230001@s.whatsapp.net"),
        sender_name: "Ana".into(),
        outgoing: false,
        timestamp: 1_700_000_123,
        kind: MessageKind::Unavailable,
        reply_to: None,
        reactions: Vec::new(),
        receipt: ReceiptState::Pending,
        edited: false,
        deleted: false,
        starred: false,
        forwarded: false,
        mentions: Vec::new(),
        view_once: false,
        view_once_opened: false,
        kept: false,
        ephemeral_expiration: 0,
        link_preview: None,
    }
}

#[test]
pub fn placeholder_info_preserves_route_sender_and_timestamp() {
    let (_app, worker) = bridge::channel(None);
    let core = Core::new(
        Arc::new(SqliteChatStore::open_in_memory().unwrap()),
        worker.sink(),
        std::env::temp_dir(),
    );
    let group = ChatId::new("120363000000000001@g.us");
    let wire = "203040904720543@lid";
    let id = MessageId::new("placeholder-1");
    let message = placeholder(&group, "placeholder-1");
    core.remember_wire_sender(&group, &id, &jid::parse(wire).unwrap());

    let info = placeholder_message_info(&core, &group, &message).unwrap();
    assert_eq!(info.id.as_str(), "placeholder-1");
    assert_eq!(info.source.chat.to_non_ad_string(), group.as_str());
    assert_eq!(info.source.sender.to_non_ad_string(), wire);
    assert!(info.source.is_group);
    assert!(!info.source.is_from_me);
    assert_eq!(info.timestamp.as_secs(), 1_700_000_123);
    assert_eq!(info.push_name.as_str(), "Ana");

    let direct_chat = ChatId::new("15550001111@s.whatsapp.net");
    let mut direct_message = placeholder(&direct_chat, "placeholder-2");
    direct_message.outgoing = true;
    let info = placeholder_message_info(&core, &direct_chat, &direct_message).unwrap();
    assert!(!info.source.is_group);
    assert!(info.source.is_from_me);
    assert_eq!(
        info.source.chat.to_non_ad_string(),
        "15550001111@s.whatsapp.net"
    );
}

#[tokio::test]
pub async fn retry_placeholder_reports_offline_only_for_placeholders() {
    let (app, worker) = bridge::channel(None);
    let store = Arc::new(SqliteChatStore::open_in_memory().unwrap());
    let core = Arc::new(Core::new(
        store.clone(),
        worker.sink(),
        std::env::temp_dir(),
    ));
    let chat = ChatId::new("15551230001@s.whatsapp.net");
    store.upsert_chat(&core.blank_chat(&chat)).unwrap();
    let mut text_message = placeholder(&chat, "text-1");
    text_message.kind = MessageKind::Text("hi".into());
    store
        .upsert_messages(&[placeholder(&chat, "placeholder-1"), text_message])
        .unwrap();

    retry_placeholder(
        core.clone(),
        None,
        chat.clone(),
        MessageId::new("placeholder-1"),
    )
    .await;
    let mut events = Vec::new();
    app.drain_events(&mut events);
    assert!(events.iter().any(|event| matches!(
        event,
        BackendEvent::Error { message, .. }
            if message.contains("Could not request this message again")
                && message.contains("Not connected to WhatsApp")
    )));

    retry_placeholder(core.clone(), None, chat.clone(), MessageId::new("text-1")).await;
    let mut events = Vec::new();
    app.drain_events(&mut events);
    assert!(events.is_empty());
}

#[test]
pub fn admin_revoke_target_uses_original_wire_sender_and_not_from_me() {
    let (_app, worker) = bridge::channel(None);
    let core = Core::new(
        Arc::new(SqliteChatStore::open_in_memory().unwrap()),
        worker.sink(),
        std::env::temp_dir(),
    );
    let group = ChatId::new("120363000000000001@g.us");
    let id = MessageId::new("m1");
    let wire = "203040904720543:4@lid";
    let incoming = placeholder(&group, "m1");
    core.remember_wire_sender(&group, &id, &jid::parse(wire).unwrap());
    let target = Target::of(&core, &incoming).unwrap();
    assert!(!target.from_me);
    assert_eq!(target.chat.to_non_ad_string(), group.as_str());
    assert_eq!(
        target
            .sender
            .as_ref()
            .map(|sender| sender.to_non_ad_string()),
        Some("203040904720543@lid".to_owned())
    );
    let reference = target.as_ref().unwrap();
    assert!(!reference.from_me());
    assert!(reference.chat().is_group());
    assert_eq!(
        reference.sender().map(|sender| sender.to_non_ad_string()),
        Some("203040904720543@lid".to_owned())
    );
    assert_eq!(reference.id().as_str(), "m1");

    let mut outgoing = placeholder(&group, "m2");
    outgoing.outgoing = true;
    let target = Target::of(&core, &outgoing).unwrap();
    assert!(target.from_me);
    assert!(target.sender.is_none());
    let reference = target.as_ref().unwrap();
    assert!(reference.from_me());
    assert!(reference.sender().is_none());
}
