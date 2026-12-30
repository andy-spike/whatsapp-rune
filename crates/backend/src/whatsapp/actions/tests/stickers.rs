use super::*;
use crate::whatsapp::test_support::*;
use crate::whatsapp::{actions, ingest, outgoing};

fn test_webp_bytes() -> Vec<u8> {
    let mut cursor = std::io::Cursor::new(Vec::new());
    image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
        6,
        4,
        image::Rgba([30, 180, 120, 255]),
    ))
    .write_to(&mut cursor, image::ImageFormat::WebP)
    .unwrap();
    cursor.into_inner()
}

fn sticker_test_core() -> (
    Arc<Core>,
    AppBridge,
    crate::media::test_dir::TestDir,
    PathBuf,
) {
    let dir = crate::media::test_dir::TestDir::new();
    let cache = dir.path().join("media");
    let store = Arc::new(SqliteChatStore::open_in_memory().unwrap());
    let (app, worker) = bridge::channel(None);
    let core = Arc::new(Core::new(store, worker.sink(), cache.clone()));
    (core, app, dir, cache)
}

#[test]
fn sticker_sync_events_update_the_local_catalog() {
    use crate::media::{StickerCatalog, sticker_filehash};
    use whatsapp_rust::types::events::{FavoriteStickerUpdate, RemoveRecentStickerUpdate};
    let (core, app, _dir, cache) = sticker_test_core();
    let bytes = test_webp_bytes();
    let filehash = sticker_filehash(&bytes);
    std::fs::create_dir_all(&core.media_dir).unwrap();
    let path = core.media_dir.join("known.webp");
    std::fs::write(&path, &bytes).unwrap();
    let timestamp = whatsapp_rust::time::from_secs_or_now(1_700_000_000);
    let mut action = wa::sync_action_value::StickerAction::default();
    action.is_favorite = Some(true);
    action.width = Some(6);
    action.height = Some(4);
    let favorite_event = Event::FavoriteStickerUpdate(
        FavoriteStickerUpdate::builder()
            .filehash(filehash.clone())
            .timestamp(timestamp)
            .action(Box::new(action.clone()))
            .from_full_sync(false)
            .build(),
    );
    ingest::handle(&core, &favorite_event);
    let entries = core.sticker_entries();
    assert_eq!(entries.len(), 1);
    assert!(entries[0].favorite);
    assert_eq!(entries[0].filehash, filehash);
    assert_eq!(entries[0].path, path);
    assert_eq!((entries[0].width, entries[0].height), (Some(6), Some(4)));
    let mut events = Vec::new();
    app.drain_events(&mut events);
    assert!(events.iter().any(|event| matches!(
        event,
        BackendEvent::StickersLoaded(entries) if entries.len() == 1
    )));
    let saved = StickerCatalog::load(&cache);
    assert_eq!(saved.favorites().len(), 1);
    assert_eq!(
        StickerCatalog::file_path(&cache),
        cache.join("stickers.json")
    );

    core.update_sticker_catalog(|catalog| {
        catalog.record_sent(
            filehash.clone(),
            path.clone(),
            1_700_000_100,
            Some(6),
            Some(4),
        )
    });
    let mut remove_recent = wa::sync_action_value::RemoveRecentStickerAction::default();
    remove_recent.last_sticker_sent_ts = Some(1_700_000_000_000);
    ingest::handle(
        &core,
        &Event::RemoveRecentStickerUpdate(
            RemoveRecentStickerUpdate::builder()
                .filehash(filehash.clone())
                .timestamp(timestamp)
                .action(Box::new(remove_recent))
                .from_full_sync(false)
                .build(),
        ),
    );
    assert!(core.sticker_entries()[0].recent);
    let remove_recent = wa::sync_action_value::RemoveRecentStickerAction::default();
    ingest::handle(
        &core,
        &Event::RemoveRecentStickerUpdate(
            RemoveRecentStickerUpdate::builder()
                .filehash(filehash.clone())
                .timestamp(timestamp)
                .action(Box::new(remove_recent))
                .from_full_sync(false)
                .build(),
        ),
    );
    let entries = core.sticker_entries();
    assert_eq!(entries.len(), 1);
    assert!(entries[0].favorite && !entries[0].recent);

    action.is_favorite = Some(false);
    ingest::handle(
        &core,
        &Event::FavoriteStickerUpdate(
            FavoriteStickerUpdate::builder()
                .filehash(filehash)
                .timestamp(timestamp)
                .action(Box::new(action))
                .from_full_sync(false)
                .build(),
        ),
    );
    assert!(core.sticker_entries().is_empty());
}

#[tokio::test]
async fn set_favorite_sticker_and_sent_sticker_update_catalog() {
    use crate::media::{StickerCatalog, sticker_filehash};
    let (core, app, dir, cache) = sticker_test_core();
    let chat = ChatId::new(ANA);
    core.store.upsert_chat(&core.blank_chat(&chat)).unwrap();
    let bytes = test_webp_bytes();
    let filehash = sticker_filehash(&bytes);
    let source = dir.path().join("sticker.webp");
    std::fs::write(&source, &bytes).unwrap();
    let local = core.media_dir.join("local.webp");
    std::fs::create_dir_all(&core.media_dir).unwrap();
    std::fs::write(&local, &bytes).unwrap();
    let message = MessageItem {
        id: MessageId::new("S1"),
        chat_id: chat.clone(),
        sender_id: UserId::new(ANA),
        sender_name: "Ana".into(),
        outgoing: false,
        timestamp: 1_700_000_000,
        seq: 0,
        kind: MessageKind::Sticker {
            media: MediaMeta {
                mime_type: "image/webp".into(),
                size_bytes: Some(bytes.len() as u64),
                width: Some(6),
                height: Some(4),
                local_path: Some(local.clone()),
                status: MediaStatus::Ready,
                ..MediaMeta::default()
            },
            sound: None,
        },
        reply_to: None,
        reactions: Vec::new(),
        receipt: ReceiptState::Read,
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
    core.store.upsert_message(&message).unwrap();
    actions::set_sticker_favorite(core.clone(), None, chat.clone(), message.id.clone(), true).await;
    assert!(core.sticker_entries().is_empty());
    let mut offline_events = Vec::new();
    app.drain_events(&mut offline_events);
    assert!(offline_events.iter().any(|event| matches!(
        event,
        BackendEvent::Error { message, .. } if message.contains("offline")
    )));

    core.update_sticker_catalog(|catalog| {
        catalog.set_favorite(
            &filehash,
            true,
            1_700_000_000,
            Some(local.clone()),
            Some(6),
            Some(4),
        )
    });
    let entries = core.sticker_entries();
    assert_eq!(entries.len(), 1);
    assert!(entries[0].favorite);
    assert_eq!(entries[0].path, local);
    assert_eq!(entries[0].filehash, filehash);

    actions::set_sticker_favorite(core.clone(), None, chat.clone(), message.id.clone(), false).await;
    let entries = core.sticker_entries();
    assert_eq!(entries.len(), 1);
    assert!(entries[0].favorite);

    let delivery = outgoing::attachment(
        core.clone(),
        None,
        outgoing::Attachment {
            chat,
            path: source.clone(),
            kind: crate::bridge::OutgoingMediaKind::Sticker,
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
    assert!(delivery.is_none());
    let entries = core.sticker_entries();
    assert_eq!(entries.len(), 1);
    assert!(entries[0].favorite && entries[0].recent);
    assert!(entries[0].path.is_file());
    assert_ne!(entries[0].path, source);

    let bad = dir.path().join("bad.webp");
    std::fs::write(&bad, b"not a webp").unwrap();
    actions::import_sticker(&core, &bad);
    let mut events = Vec::new();
    app.drain_events(&mut events);
    assert!(events.iter().any(|event| matches!(
        event,
        BackendEvent::Error { message, .. } if message.contains("WebP stickers")
    )));

    let imported = StickerCatalog::import_webp(&cache, &source, 1_700_000_100).unwrap();
    assert!(imported.path.starts_with(cache.join("stickers")));
    assert!(imported.favorite && imported.recent);
}
