use std::path::{Path, PathBuf};
use std::sync::Arc;

use super::*;
use crate::bridge;
use crate::domain::*;
use crate::storage::{ChatStore, SqliteChatStore};
use crate::whatsapp::actions;
use crate::whatsapp::core::Core;

fn rig(name: &str) -> (Arc<Core>, Arc<SqliteChatStore>, bridge::AppBridge, PathBuf, PathBuf) {
    let dir = std::env::temp_dir().join(format!(
        "whatsapp-rune-storage-{}-{name}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |duration| duration.as_nanos())
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let store = Arc::new(SqliteChatStore::open_in_memory().unwrap());
    let (app, worker) = bridge::channel(None);
    let core = Arc::new(Core::new(store.clone(), worker.sink(), dir.join("cache")));
    std::fs::create_dir_all(&core.media_dir).unwrap();
    let media_dir = core.media_dir.clone();
    (core, store, app, dir, media_dir)
}

fn summary(id: &str, title: &str, locked: bool) -> ChatSummary {
    ChatSummary {
        id: ChatId::new(id),
        kind: ChatKind::Direct,
        title: title.into(),
        avatar_path: None,
        initials: "T".into(),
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
        ephemeral_expiration: 0,
        pinned_message_id: None,
        pinned_until: None,
        favorite: false,
        locked,
        label_ids: Vec::new(),
        notify_for: ChatNotify::All,
        pinned_messages: Vec::new(),
    }
}

fn media_item(
    chat: &str,
    id: &str,
    ts: i64,
    local: &Path,
    thumbnail: Option<&Path>,
    caption: &str,
) -> MessageItem {
    MessageItem {
        id: MessageId::new(id),
        chat_id: ChatId::new(chat),
        sender_id: UserId::new("15550001111@s.whatsapp.net"),
        sender_name: "Ana".into(),
        outgoing: false,
        timestamp: ts,
        seq: 0,
        kind: MessageKind::Image {
            media: MediaMeta {
                mime_type: "image/jpeg".into(),
                size_bytes: Some(1),
                local_path: Some(local.to_path_buf()),
                thumbnail_path: thumbnail.map(Path::to_path_buf),
                status: MediaStatus::Ready,
                ..MediaMeta::default()
            },
            caption: Some(caption.into()),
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
    }
}

fn write_file(dir: &Path, name: &str, len: usize) -> PathBuf {
    let path = dir.join(name);
    std::fs::write(&path, vec![b'x'; len]).unwrap();
    path
}

fn drain(app: &bridge::AppBridge) -> Vec<BackendEvent> {
    let mut events = Vec::new();
    app.drain_events(&mut events);
    events
}

fn overview(events: &[BackendEvent]) -> &StorageOverview {
    events
        .iter()
        .rev()
        .find_map(|event| match event {
            BackendEvent::StorageOverviewLoaded(overview) => Some(overview),
            _ => None,
        })
        .expect("overview event")
}

fn chat_files(events: &[BackendEvent]) -> &StorageChatFiles {
    events
        .iter()
        .rev()
        .find_map(|event| match event {
            BackendEvent::StorageChatFilesLoaded(files) => Some(files),
            _ => None,
        })
        .expect("chat files event")
}

fn deleted_event(events: &[BackendEvent]) -> (Option<ChatId>, u32, u64, u32) {
    events
        .iter()
        .rev()
        .find_map(|event| match event {
            BackendEvent::StorageMediaDeleted {
                chat,
                deleted,
                freed_bytes,
                skipped,
            } => Some((chat.clone(), *deleted, *freed_bytes, *skipped)),
            _ => None,
        })
        .expect("storage deleted event")
}

#[test]
fn storage_overview_hides_locked_expired_and_outside_files_and_marks_irreplaceable() {
    let (core, store, app, dir, media_dir) = rig("overview");
    store.upsert_chat(&summary("c1", "Alpha", false)).unwrap();
    store.upsert_chat(&summary("c2", "Beta", false)).unwrap();
    store.upsert_chat(&summary("locked", "Locked", true)).unwrap();

    let a = write_file(&media_dir, "a.bin", 100);
    let big_size = (5 * 1024 * 1024) + 1;
    let big = write_file(&media_dir, "big.bin", big_size);
    let shared = write_file(&media_dir, "shared.bin", 50);
    let locked = write_file(&media_dir, "locked.bin", 60);
    let expired = write_file(&media_dir, "expired.bin", 70);
    let orphan = write_file(&media_dir, "orphan.bin", 30);
    let outside = write_file(&dir, "outside.jpg", 20);

    let mut expired_item = media_item("c1", "expired", 1, &expired, None, "expired");
    expired_item.ephemeral_expiration = 1;
    store
        .upsert_messages(&[
            media_item("c1", "a", 10, &a, None, "a"),
            media_item("c1", "big", 20, &big, None, "big"),
            media_item("c2", "shared", 30, &shared, None, "shared"),
            media_item("locked", "locked", 40, &locked, None, "locked"),
            expired_item,
            media_item("c2", "outside", 50, &outside, None, "outside"),
        ])
        .unwrap();
    store
        .set_raw_message(&ChatId::new("c1"), &MessageId::new("a"), b"raw-a")
        .unwrap();
    store
        .set_raw_message(&ChatId::new("c2"), &MessageId::new("shared"), b"raw-s")
        .unwrap();
    store
        .set_raw_message(&ChatId::new("locked"), &MessageId::new("locked"), b"raw-l")
        .unwrap();
    store
        .set_raw_message(&ChatId::new("c1"), &MessageId::new("expired"), b"raw-e")
        .unwrap();
    store
        .set_raw_message(&ChatId::new("c2"), &MessageId::new("outside"), b"raw-o")
        .unwrap();

    actions::load_storage_overview(&core);
    let events = drain(&app);
    let overview = overview(&events);
    assert_eq!(
        overview.total_cache_bytes,
        100 + big_size as u64 + 50 + 60 + 70 + 30
    );
    let titles: Vec<&str> = overview.chats.iter().map(|c| c.title.as_str()).collect();
    assert_eq!(titles, ["Alpha", "Beta"]);
    let alpha = &overview.chats[0];
    assert_eq!(alpha.size_bytes, 100 + big_size as u64);
    assert_eq!(alpha.file_count, 2);
    assert_eq!(alpha.irreplaceable_count, 1);
    let beta = &overview.chats[1];
    assert_eq!(beta.size_bytes, 50);
    assert_eq!(beta.file_count, 1);
    assert_eq!(beta.irreplaceable_count, 0);
    assert_eq!(overview.large_files.len(), 1);
    let large = &overview.large_files[0];
    assert_eq!(large.path, big);
    assert_eq!(large.file_name, "big.bin");
    assert!(large.irreplaceable);
    assert_eq!(large.chat_id, ChatId::new("c1"));
    assert_eq!(large.size_bytes, big_size as u64);
    assert!(!overview.large_files.iter().any(|f| f.path == orphan));

    actions::load_storage_chat(&core, ChatId::new("c1"));
    let events = drain(&app);
    let files = chat_files(&events);
    assert_eq!(files.title, "Alpha");
    let names: Vec<&str> = files.files.iter().map(|f| f.file_name.as_str()).collect();
    assert_eq!(names, ["big.bin", "a.bin"]);
    assert!(files.files[0].irreplaceable);
    assert!(!files.files[1].irreplaceable);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn should_auto_download_ignores_locally_deleted_media() {
    let settings = AppSettings {
        auto_download_images: true,
        auto_download_photos: true,
        auto_download_audio: true,
        auto_download_videos: true,
        auto_download_documents: true,
        ..AppSettings::default()
    };
    let kind = |status: MediaStatus| MessageKind::Image {
        media: MediaMeta {
            mime_type: "image/jpeg".into(),
            size_bytes: Some(10),
            status,
            ..MediaMeta::default()
        },
        caption: None,
    };
    assert!(settings.should_auto_download(&kind(MediaStatus::NotDownloaded)));
    assert!(!settings.should_auto_download(&kind(MediaStatus::Deleted)));
    assert!(!settings.should_auto_download(&kind(MediaStatus::DeletedPermanently)));
}

#[test]
fn locked_chat_is_hidden_globally_but_clear_chat_media_works_on_it() {
    let (core, store, app, dir, media_dir) = rig("locked-clear");
    let locked = ChatId::new("locked");
    store.upsert_chat(&summary("locked", "Locked", true)).unwrap();
    let file = write_file(&media_dir, "locked.jpg", 80);
    store
        .upsert_message(&media_item("locked", "locked", 10, &file, None, "locked"))
        .unwrap();
    store
        .set_raw_message(&locked, &MessageId::new("locked"), b"raw")
        .unwrap();

    actions::load_storage_overview(&core);
    let events = drain(&app);
    let overview = overview(&events);
    assert!(overview.chats.is_empty());
    assert!(overview.large_files.is_empty());

    actions::load_storage_chat(&core, locked.clone());
    let events = drain(&app);
    let files = chat_files(&events);
    assert_eq!(files.chat_id, locked);
    assert_eq!(files.files.len(), 1);
    assert_eq!(files.files[0].file_name, "locked.jpg");

    actions::clear_chat_media(&core, locked.clone());
    let events = drain(&app);
    let (chat, deleted, freed, skipped) = deleted_event(&events);
    assert_eq!(chat, Some(locked.clone()));
    assert_eq!((deleted, freed, skipped), (1, 80, 0));
    assert!(!file.exists());
    let message = store
        .get_message(&locked, &MessageId::new("locked"))
        .unwrap()
        .unwrap();
    assert_eq!(message.kind.media().unwrap().status, MediaStatus::Deleted);
    assert_eq!(message.kind.media().unwrap().local_path, None);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn delete_storage_media_respects_prefix_symlink_and_shared_files() {
    let (core, store, app, dir, media_dir) = rig("delete");
    store.upsert_chat(&summary("c1", "Alpha", false)).unwrap();
    store.upsert_chat(&summary("c2", "Beta", false)).unwrap();

    let primary = write_file(&media_dir, "primary.jpg", 100);
    let thumb = write_file(&media_dir, "primary.thumb.jpg", 10);
    let shared = write_file(&media_dir, "shared.jpg", 50);
    let outside = write_file(&dir, "outside.jpg", 20);
    let link = media_dir.join("link.jpg");
    #[cfg(unix)]
    std::os::unix::fs::symlink(&outside, &link).unwrap();
    #[cfg(not(unix))]
    std::fs::write(&link, b"placeholder").unwrap();

    store
        .upsert_messages(&[
            media_item("c1", "primary", 10, &primary, Some(&thumb), "primary"),
            media_item("c1", "shared-c1", 20, &shared, None, "shared"),
            media_item("c2", "shared-c2", 30, &shared, None, "shared"),
            media_item("c1", "outside", 40, &outside, None, "outside"),
            media_item("c1", "link", 50, &link, None, "link"),
        ])
        .unwrap();
    for (chat, id) in [
        ("c1", "primary"),
        ("c1", "shared-c1"),
        ("c2", "shared-c2"),
        ("c1", "outside"),
        ("c1", "link"),
    ] {
        store
            .set_raw_message(&ChatId::new(chat), &MessageId::new(id), b"raw")
            .unwrap();
    }

    actions::delete_storage_media(
        &core,
        vec![
            StorageMediaRef {
                chat_id: ChatId::new("c1"),
                path: primary.clone(),
            },
            StorageMediaRef {
                chat_id: ChatId::new("c1"),
                path: outside.clone(),
            },
            StorageMediaRef {
                chat_id: ChatId::new("c1"),
                path: link.clone(),
            },
            StorageMediaRef {
                chat_id: ChatId::new("c1"),
                path: shared.clone(),
            },
        ],
    );
    let events = drain(&app);
    let (chat, deleted, freed, skipped) = deleted_event(&events);
    assert_eq!(chat, Some(ChatId::new("c1")));
    assert_eq!(deleted, 2);
    assert_eq!(freed, 110);
    assert_eq!(skipped, 2);
    assert!(!primary.exists());
    assert!(!thumb.exists());
    assert!(shared.exists(), "shared with another chat must survive");
    assert!(outside.exists(), "outside path must never be deleted");
    assert!(
        std::fs::symlink_metadata(&link).is_ok(),
        "symlink itself must remain"
    );
    assert!(outside.exists());
    assert!(store.pending_file_deletes().unwrap().is_empty());
    let c1 = ChatId::new("c1");
    let primary_msg = store
        .get_message(&c1, &MessageId::new("primary"))
        .unwrap()
        .unwrap();
    assert_eq!(primary_msg.kind.media().unwrap().status, MediaStatus::Deleted);
    assert_eq!(primary_msg.kind.media().unwrap().local_path, None);
    assert_eq!(primary_msg.kind.media().unwrap().thumbnail_path, None);
    let shared_msg = store
        .get_message(&c1, &MessageId::new("shared-c1"))
        .unwrap()
        .unwrap();
    assert_eq!(shared_msg.kind.media().unwrap().status, MediaStatus::Deleted);
    let outside_msg = store
        .get_message(&c1, &MessageId::new("outside"))
        .unwrap()
        .unwrap();
    assert_eq!(outside_msg.kind.media().unwrap().status, MediaStatus::Ready);
    assert_eq!(
        outside_msg.kind.media().unwrap().local_path.as_deref(),
        Some(outside.as_path())
    );
    let link_msg = store
        .get_message(&c1, &MessageId::new("link"))
        .unwrap()
        .unwrap();
    assert_eq!(link_msg.kind.media().unwrap().status, MediaStatus::Ready);
    let c2_msg = store
        .get_message(&ChatId::new("c2"), &MessageId::new("shared-c2"))
        .unwrap()
        .unwrap();
    assert_eq!(c2_msg.kind.media().unwrap().status, MediaStatus::Ready);
    assert_eq!(
        c2_msg.kind.media().unwrap().local_path.as_deref(),
        Some(shared.as_path())
    );
    assert!(events.iter().any(|event| matches!(
        event,
        BackendEvent::MediaUpdated { chat, message_id, media }
            if chat == &c1
                && message_id == &MessageId::new("primary")
                && media.status == MediaStatus::Deleted
    )));

    actions::delete_storage_media(
        &core,
        vec![StorageMediaRef {
            chat_id: ChatId::new("c2"),
            path: shared.clone(),
        }],
    );
    let events = drain(&app);
    let (chat, deleted, freed, skipped) = deleted_event(&events);
    assert_eq!(chat, Some(ChatId::new("c2")));
    assert_eq!((deleted, freed, skipped), (1, 50, 0));
    assert!(!shared.exists());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn clear_chat_media_marks_downloadable_and_permanent_deletion_and_keeps_outside() {
    let (core, store, app, dir, media_dir) = rig("clear");
    store.upsert_chat(&summary("c1", "Alpha", false)).unwrap();
    store.upsert_chat(&summary("c2", "Beta", false)).unwrap();
    let downloadable = write_file(&media_dir, "a.jpg", 100);
    let thumb = write_file(&media_dir, "a.thumb.jpg", 10);
    let permanent = write_file(&media_dir, "b.jpg", 200);
    let shared = write_file(&media_dir, "shared.jpg", 50);
    let outside = write_file(&dir, "outside.jpg", 20);

    store
        .upsert_messages(&[
            media_item("c1", "a", 10, &downloadable, Some(&thumb), "a"),
            media_item("c1", "b", 20, &permanent, None, "b"),
            media_item("c1", "shared", 30, &shared, None, "shared"),
            media_item("c2", "shared-2", 40, &shared, None, "shared"),
            media_item("c1", "outside", 50, &outside, None, "outside"),
        ])
        .unwrap();
    store
        .set_raw_message(&ChatId::new("c1"), &MessageId::new("a"), b"raw")
        .unwrap();
    store
        .set_raw_message(&ChatId::new("c1"), &MessageId::new("shared"), b"raw")
        .unwrap();
    store
        .set_raw_message(&ChatId::new("c2"), &MessageId::new("shared-2"), b"raw")
        .unwrap();
    store
        .set_raw_message(&ChatId::new("c1"), &MessageId::new("outside"), b"raw")
        .unwrap();

    actions::clear_chat_media(&core, ChatId::new("c1"));
    let events = drain(&app);
    let (chat, deleted, freed, skipped) = deleted_event(&events);
    assert_eq!(chat, Some(ChatId::new("c1")));
    assert_eq!(deleted, 3);
    assert_eq!(freed, 310);
    assert_eq!(skipped, 0);
    assert!(!downloadable.exists());
    assert!(!thumb.exists());
    assert!(!permanent.exists());
    assert!(shared.exists());
    assert!(outside.exists());
    assert!(store.pending_file_deletes().unwrap().is_empty());

    let c1 = ChatId::new("c1");
    let a = store.get_message(&c1, &MessageId::new("a")).unwrap().unwrap();
    assert_eq!(a.kind.media().unwrap().status, MediaStatus::Deleted);
    assert_eq!(a.kind.media().unwrap().local_path, None);
    let b = store.get_message(&c1, &MessageId::new("b")).unwrap().unwrap();
    assert_eq!(
        b.kind.media().unwrap().status,
        MediaStatus::DeletedPermanently
    );
    assert_eq!(b.kind.media().unwrap().local_path, None);
    let shared_c1 = store
        .get_message(&c1, &MessageId::new("shared"))
        .unwrap()
        .unwrap();
    assert_eq!(shared_c1.kind.media().unwrap().status, MediaStatus::Deleted);
    let outside_msg = store
        .get_message(&c1, &MessageId::new("outside"))
        .unwrap()
        .unwrap();
    assert_eq!(outside_msg.kind.media().unwrap().status, MediaStatus::Ready);
    assert_eq!(
        outside_msg.kind.media().unwrap().local_path.as_deref(),
        Some(outside.as_path())
    );
    let shared_c2 = store
        .get_message(&ChatId::new("c2"), &MessageId::new("shared-2"))
        .unwrap()
        .unwrap();
    assert_eq!(shared_c2.kind.media().unwrap().status, MediaStatus::Ready);
    assert!(events.iter().any(|event| matches!(
        event,
        BackendEvent::MediaUpdated { chat, message_id, media }
            if chat == &c1
                && message_id == &MessageId::new("b")
                && media.status == MediaStatus::DeletedPermanently
    )));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn status_items_and_storage_keep_each_others_media_files() {
    let (core, store, app, dir, media_dir) = rig("status-refs");
    let own = "15559999999@s.whatsapp.net";
    let timestamp = crate::whatsapp::core::now() - STATUS_TTL_SECS - 100;
    let archived_status = |id: &str, path: &Path, thumb: Option<&Path>| StatusItem {
        id: MessageId::new(id),
        author: UserId::new(own),
        author_name: "You".into(),
        wire_author: None,
        outgoing: true,
        timestamp,
        content: StatusContent::Image {
            media: MediaMeta {
                mime_type: "image/jpeg".into(),
                local_path: Some(path.to_path_buf()),
                thumbnail_path: thumb.map(Path::to_path_buf),
                status: MediaStatus::Ready,
                ..MediaMeta::default()
            },
            caption: None,
        },
        viewed: true,
        raw_proto: None,
        audience: None,
    };
    store.upsert_chat(&summary("c1", "Alpha", false)).unwrap();
    store.upsert_chat(&summary("c2", "Beta", false)).unwrap();
    let status_file = write_file(&media_dir, "status-shared.jpg", 80);
    let status_thumb = write_file(&media_dir, "status-shared.thumb.jpg", 8);
    let message_file = write_file(&media_dir, "message-shared.jpg", 70);
    store
        .upsert_messages(&[
            media_item("c1", "m1", 10, &status_file, Some(&status_thumb), "status"),
            media_item("c2", "m2", 20, &message_file, None, "message"),
        ])
        .unwrap();
    store
        .upsert_status(&archived_status("archived-status", &status_file, Some(&status_thumb)), None)
        .unwrap();
    store
        .upsert_status(&archived_status("archived-message", &message_file, None), None)
        .unwrap();

    actions::clear_chat_media(&core, ChatId::new("c1"));
    let events = drain(&app);
    let (chat, deleted, freed, skipped) = deleted_event(&events);
    assert_eq!(chat, Some(ChatId::new("c1")));
    assert_eq!((deleted, freed, skipped), (0, 0, 0));
    assert!(status_file.exists());
    assert!(status_thumb.exists());
    assert!(store.pending_file_deletes().unwrap().is_empty());
    let cleared = store
        .get_message(&ChatId::new("c1"), &MessageId::new("m1"))
        .unwrap()
        .unwrap();
    assert_eq!(cleared.kind.media().unwrap().local_path, None);
    assert!(store.get_status(&MessageId::new("archived-status")).unwrap().is_some());

    actions::clear_archived_statuses(&core);
    let events = drain(&app);
    assert!(events.iter().any(|event| matches!(
        event,
        BackendEvent::Toast { message, .. } if message == "Archived statuses deleted"
    )));
    assert!(store.get_status(&MessageId::new("archived-message")).unwrap().is_none());
    assert!(message_file.exists());
    assert!(store.media_path_referenced_any(&message_file).unwrap());

    actions::clear_chat_media(&core, ChatId::new("c2"));
    let events = drain(&app);
    let (chat, deleted, freed, skipped) = deleted_event(&events);
    assert_eq!(chat, Some(ChatId::new("c2")));
    assert_eq!((deleted, freed, skipped), (1, 70, 0));
    assert!(!message_file.exists());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn sticker_sound_sidecars_are_deleted_when_sticker_is_cleared_and_kept_when_shared() {
    let (core, store, app, dir, media_dir) = rig("sticker-sound");
    store.upsert_chat(&summary("c1", "Alpha", false)).unwrap();
    store.upsert_chat(&summary("c2", "Beta", false)).unwrap();
    let sticker_item = |chat: &str, id: &str, path: &Path| MessageItem {
        id: MessageId::new(id),
        chat_id: ChatId::new(chat),
        sender_id: UserId::new("15550001111@s.whatsapp.net"),
        sender_name: "Ana".into(),
        outgoing: false,
        timestamp: 10,
        seq: 0,
        kind: MessageKind::Sticker {
            media: MediaMeta {
                mime_type: "image/webp".into(),
                size_bytes: Some(100),
                local_path: Some(path.to_path_buf()),
                status: MediaStatus::Ready,
                ..MediaMeta::default()
            },
            sound: Some(StickerSound {
                mime_type: "audio/ogg".into(),
                duration_secs: Some(3),
            }),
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
    let solo = write_file(&media_dir, "solo.webp", 100);
    let solo_sound = write_file(&media_dir, "solo.sound.ogg", 40);
    let solo_ogg = write_file(&media_dir, "solo.ogg", 25);
    let shared = write_file(&media_dir, "shared.webp", 80);
    let shared_sound = write_file(&media_dir, "shared.sound.ogg", 30);
    store
        .upsert_messages(&[
            sticker_item("c1", "s1", &solo),
            sticker_item("c1", "sh1", &shared),
            sticker_item("c2", "sh2", &shared),
        ])
        .unwrap();
    for (chat, id) in [("c1", "s1"), ("c1", "sh1"), ("c2", "sh2")] {
        store
            .set_raw_message(&ChatId::new(chat), &MessageId::new(id), b"raw")
            .unwrap();
    }

    actions::clear_chat_media(&core, ChatId::new("c1"));
    let events = drain(&app);
    let (_, deleted, freed, skipped) = deleted_event(&events);
    assert_eq!((deleted, freed, skipped), (3, 165, 0));
    assert!(!solo.exists());
    assert!(!solo_sound.exists());
    assert!(!solo_ogg.exists());
    assert!(shared.exists());
    assert!(shared_sound.exists());

    actions::delete_storage_media(
        &core,
        vec![StorageMediaRef {
            chat_id: ChatId::new("c2"),
            path: shared.clone(),
        }],
    );
    let events = drain(&app);
    let (_, deleted, freed, skipped) = deleted_event(&events);
    assert_eq!((deleted, freed, skipped), (2, 110, 0));
    assert!(!shared.exists());
    assert!(!shared_sound.exists());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn delete_storage_media_resolves_merged_chat_ids() {
    let (core, store, app, dir, media_dir) = rig("merged-delete");
    let pn = ChatId::new("15550001111@s.whatsapp.net");
    let lid = ChatId::new("111222333@lid");
    store.upsert_chat(&summary(&pn.0, "Ana", false)).unwrap();
    store.upsert_lid_pn(&lid.0, &pn.0).unwrap();
    core.learn(
        &crate::whatsapp::jid::parse(&lid.0).unwrap(),
        &crate::whatsapp::jid::parse(&pn.0).unwrap(),
    );
    let file = write_file(&media_dir, "merged.bin", 64);
    store
        .upsert_message(&media_item(&pn.0, "m1", 10, &file, None, "merged"))
        .unwrap();
    store
        .set_raw_message(&pn, &MessageId::new("m1"), b"raw")
        .unwrap();
    actions::delete_storage_media(
        &core,
        vec![StorageMediaRef {
            chat_id: lid,
            path: file.clone(),
        }],
    );
    let events = drain(&app);
    let (chat, deleted, freed, skipped) = deleted_event(&events);
    assert_eq!((chat, deleted, freed, skipped), (Some(pn), 1, 64, 0));
    assert!(!file.exists());
    let _ = std::fs::remove_dir_all(&dir);
}
