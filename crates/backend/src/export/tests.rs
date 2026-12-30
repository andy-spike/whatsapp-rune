use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};

use super::*;
use crate::domain::*;
use crate::storage::{ChatStore, SqliteChatStore};

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "whatsapp-rune-export-{}-{name}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |duration| duration.as_nanos())
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn store_with_chat() -> (SqliteChatStore, ChatId) {
    let store = SqliteChatStore::open_in_memory().unwrap();
    let chat = ChatId::new("15550001111@s.whatsapp.net");
    let summary = ChatSummary {
        id: chat.clone(),
        kind: ChatKind::Direct,
        title: "Ana".into(),
        avatar_path: None,
        initials: "A".into(),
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
        locked: false,
        label_ids: Vec::new(),
        notify_for: ChatNotify::All,
        pinned_messages: Vec::new(),
    };
    store.upsert_chat(&summary).unwrap();
    (store, chat)
}

fn message(chat: &ChatId, id: &str, ts: i64, kind: MessageKind) -> MessageItem {
    MessageItem {
        id: MessageId::new(id),
        chat_id: chat.clone(),
        sender_id: UserId::new(chat.0.clone()),
        sender_name: "Ana".into(),
        outgoing: false,
        timestamp: ts,
        seq: 0,
        kind,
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

fn media(kind: &str, size: u64, path: &Path) -> MediaMeta {
    MediaMeta {
        mime_type: kind.into(),
        size_bytes: Some(size),
        local_path: Some(path.to_path_buf()),
        status: MediaStatus::Ready,
        ..MediaMeta::default()
    }
}

fn zip_entries(path: &Path) -> Vec<(String, Vec<u8>)> {
    let file = File::open(path).unwrap();
    let mut archive = zip::ZipArchive::new(file).unwrap();
    let mut entries = Vec::new();
    for index in 0..archive.len() {
        let mut entry = archive.by_index(index).unwrap();
        let name = entry.name().unwrap().into_owned();
        let mut bytes = Vec::new();
        entry.read_to_end(&mut bytes).unwrap();
        entries.push((name, bytes));
    }
    entries
}

fn has_part_file(dir: &Path) -> bool {
    std::fs::read_dir(dir).unwrap().flatten().any(|entry| {
        entry
            .file_name()
            .to_string_lossy()
            .contains(".part-")
    })
}

#[test]
fn export_streams_chat_txt_and_media_with_private_zip_and_exclusions() {
    let dir = temp_dir("full");
    let out_dir = dir.join("out");
    std::fs::create_dir_all(&out_dir).unwrap();
    let target = out_dir.join("chat.zip");
    let (store, chat) = store_with_chat();
    let photo_path = dir.join("photo-source.jpg");
    let doc_path = dir.join("doc-source.bin");
    let photo_bytes = b"invented-photo-bytes".to_vec();
    let doc_bytes = b"invented-pdf-bytes".to_vec();
    std::fs::write(&photo_path, &photo_bytes).unwrap();
    std::fs::write(&doc_path, &doc_bytes).unwrap();

    let base = 1_700_000_000i64;
    let mut old = message(&chat, "old", base, MessageKind::Text("Hello there".into()));
    old.outgoing = false;
    let mut edited = message(
        &chat,
        "edited",
        base + 10,
        MessageKind::Text("Fixed typo".into()),
    );
    edited.edited = true;
    let mut deleted = message(
        &chat,
        "deleted",
        base + 20,
        MessageKind::Text("gone".into()),
    );
    deleted.outgoing = true;
    deleted.deleted = true;
    let image = message(
        &chat,
        "image",
        base + 30,
        MessageKind::Image {
            media: media("image/jpeg", photo_bytes.len() as u64, &photo_path),
            caption: Some("Sunset".into()),
        },
    );
    let doc = message(
        &chat,
        "doc",
        base + 40,
        MessageKind::Document {
            media: media("application/pdf", doc_bytes.len() as u64, &doc_path),
            file_name: "../../secret plans/My Report.pdf".into(),
            caption: Some("Plans".into()),
        },
    );
    let system = message(
        &chat,
        "system",
        base + 50,
        MessageKind::System("Ana joined using an invite link".into()),
    );
    let mut view_once = message(
        &chat,
        "vo",
        base + 60,
        MessageKind::Image {
            media: media("image/jpeg", 10, &photo_path),
            caption: Some("Secret once".into()),
        },
    );
    view_once.view_once = true;
    let mut disappearing = message(
        &chat,
        "ephemeral",
        base + 70,
        MessageKind::Text("Ephemeral note".into()),
    );
    disappearing.ephemeral_expiration = 86_400;
    store
        .upsert_messages(&[
            old,
            edited,
            deleted,
            image,
            doc,
            system,
            view_once,
            disappearing,
        ])
        .unwrap();

    let mut progress = Vec::new();
    let summary = export_chat_to_zip(
        &store,
        &chat,
        true,
        &target,
        &|| false,
        &mut |done, total| progress.push((done, total)),
    )
    .unwrap();
    assert_eq!(summary.messages, 6);
    assert_eq!(summary.excluded, 2);
    assert_eq!(summary.media_files, 2);
    assert!(progress.last().is_some_and(|(done, total)| done == total && *total == 8));
    assert!(target.is_file());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            std::fs::metadata(&target).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }
    assert!(!has_part_file(&out_dir));

    let entries = zip_entries(&target);
    let names: Vec<&str> = entries.iter().map(|(name, _)| name.as_str()).collect();
    assert_eq!(names.len(), 3);
    assert!(names.contains(&"chat.txt"));
    for name in &names {
        assert!(!name.contains('/'), "unsafe entry {name}");
        assert!(!name.contains('\\'), "unsafe entry {name}");
        assert!(!name.contains(".."), "unsafe entry {name}");
    }
    let image_entry = entries
        .iter()
        .find(|(name, bytes)| name.starts_with("photo-") && bytes == &photo_bytes)
        .expect("photo entry");
    assert!(image_entry.0.ends_with(".jpg"));
    let doc_entry = entries
        .iter()
        .find(|(name, bytes)| name.starts_with("My Report-") && bytes == &doc_bytes)
        .expect("sanitized document entry");
    assert!(doc_entry.0.ends_with(".pdf"));
    assert_ne!(image_entry.0, doc_entry.0);
    assert!(doc_entry.0.contains("-5.pdf"));

    let chat_txt = String::from_utf8(
        entries
            .iter()
            .find(|(name, _)| name == "chat.txt")
            .unwrap()
            .1
            .clone(),
    )
    .unwrap();
    assert!(chat_txt.contains("] Ana: Hello there"));
    assert!(chat_txt.contains("] Ana: Fixed typo (edited)"));
    assert!(chat_txt.contains("] You: This message was deleted"));
    assert!(!chat_txt.contains("(deleted)"));
    assert!(chat_txt.contains(&format!("] Ana: {}: Sunset", image_entry.0)));
    assert!(chat_txt.contains(&format!("] Ana: {}: Plans", doc_entry.0)));
    assert!(chat_txt.contains("Ana joined using an invite link"));
    assert!(chat_txt.contains("2 view-once or disappearing messages were left out."));
    assert!(!chat_txt.contains("Secret once"));
    assert!(!chat_txt.contains("Ephemeral note"));
    assert!(!chat_txt.contains("gone"));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn export_without_media_only_writes_chat_txt() {
    let dir = temp_dir("no-media");
    let target = dir.join("chat.zip");
    let (store, chat) = store_with_chat();
    let photo_path = dir.join("photo.jpg");
    std::fs::write(&photo_path, b"photo").unwrap();
    let image = message(
        &chat,
        "image",
        1_700_000_000,
        MessageKind::Image {
            media: media("image/jpeg", 5, &photo_path),
            caption: None,
        },
    );
    store.upsert_message(&image).unwrap();
    let summary = export_chat_to_zip(
        &store,
        &chat,
        false,
        &target,
        &|| false,
        &mut |_, _| {},
    )
    .unwrap();
    assert_eq!(summary.messages, 1);
    assert_eq!(summary.media_files, 0);
    let entries = zip_entries(&target);
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].0, "chat.txt");
    let chat_txt = String::from_utf8(entries[0].1.clone()).unwrap();
    assert!(chat_txt.contains("<media omitted>"));
    assert!(!chat_txt.contains("photo-"));
    assert!(chat_txt.contains("0 view-once or disappearing messages were left out."));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn export_omits_missing_media_with_caption_and_document_name() {
    let dir = temp_dir("omitted");
    let target = dir.join("chat.zip");
    let (store, chat) = store_with_chat();
    let missing = dir.join("does-not-exist.jpg");
    let image = message(
        &chat,
        "image",
        1_700_000_000,
        MessageKind::Image {
            media: media("image/jpeg", 5, &missing),
            caption: Some("Sunset".into()),
        },
    );
    let doc = message(
        &chat,
        "doc",
        1_700_000_010,
        MessageKind::Document {
            media: media("application/pdf", 5, &missing),
            file_name: "notes.pdf".into(),
            caption: Some("Draft".into()),
        },
    );
    store.upsert_messages(&[image, doc]).unwrap();
    let summary = export_chat_to_zip(
        &store,
        &chat,
        true,
        &target,
        &|| false,
        &mut |_, _| {},
    )
    .unwrap();
    assert_eq!(summary.media_files, 0);
    let entries = zip_entries(&target);
    assert_eq!(entries.len(), 1);
    let chat_txt = String::from_utf8(entries[0].1.clone()).unwrap();
    assert!(chat_txt.contains("] Ana: <media omitted>: Sunset"));
    assert!(chat_txt.contains("] Ana: <media omitted>: notes.pdf — Draft"));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn export_releases_store_read_lock_while_writing() {
    let dir = temp_dir("lock");
    let db_path = dir.join("app.db");
    let store = std::sync::Arc::new(SqliteChatStore::open(&db_path).unwrap());
    let chat = ChatId::new("15550001111@s.whatsapp.net");
    store
        .upsert_messages(&[
            message(&chat, "a", 1_700_000_000, MessageKind::Text("one".into())),
            message(&chat, "b", 1_700_000_010, MessageKind::Text("two".into())),
        ])
        .unwrap();
    let target = dir.join("chat.zip");
    let (started_tx, started_rx) = std::sync::mpsc::channel();
    let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
    let export_store = store.clone();
    let export_chat = chat.clone();
    let export_target = target.clone();
    let export_handle = std::thread::spawn(move || {
        export_chat_to_zip(
            export_store.as_ref(),
            &export_chat,
            false,
            &export_target,
            &|| false,
            &mut |done, total| {
                if done == 1 && total >= 1 {
                    let _ = started_tx.send(());
                    let _ = release_rx.recv();
                }
            },
        )
    });
    started_rx
        .recv_timeout(std::time::Duration::from_secs(5))
        .expect("export reached the writer");
    let list_store = store.clone();
    let (list_tx, list_rx) = std::sync::mpsc::channel();
    let list_handle = std::thread::spawn(move || {
        let ok = list_store.list_chats(ChatFilter::All).is_ok();
        let _ = list_tx.send(ok);
    });
    let list_result = list_rx.recv_timeout(std::time::Duration::from_secs(2));
    if list_result.is_err() {
        let _ = release_tx.send(());
        let _ = export_handle.join();
        let _ = list_handle.join();
        panic!("list_chats blocked while the export was writing");
    }
    assert_eq!(list_result, Ok(true));
    release_tx.send(()).unwrap();
    assert!(export_handle.join().unwrap().is_ok());
    let _ = list_handle.join();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn export_uses_frozen_attachment_plan_when_message_removed_between_passes() {
    let dir = temp_dir("removed-between");
    let target = dir.join("chat.zip");
    let (store, chat) = store_with_chat();
    let path_a = dir.join("a.jpg");
    let path_b = dir.join("b.jpg");
    std::fs::write(&path_a, b"bytes-a").unwrap();
    std::fs::write(&path_b, b"bytes-b").unwrap();
    store
        .upsert_messages(&[
            message(
                &chat,
                "a",
                1_700_000_000,
                MessageKind::Image {
                    media: media("image/jpeg", 7, &path_a),
                    caption: Some("A".into()),
                },
            ),
            message(
                &chat,
                "b",
                1_700_000_010,
                MessageKind::Image {
                    media: media("image/jpeg", 7, &path_b),
                    caption: Some("B".into()),
                },
            ),
        ])
        .unwrap();
    let removed = std::cell::Cell::new(false);
    let summary = export_chat_to_zip(
        &store,
        &chat,
        true,
        &target,
        &|| false,
        &mut |done, total| {
            if !removed.get() && total == 2 && done == total {
                store.delete_message(&chat, &MessageId::new("a")).unwrap();
                removed.set(true);
            }
        },
    )
    .unwrap();
    assert!(removed.get());
    assert_eq!(summary.messages, 2);
    assert_eq!(summary.media_files, 2);
    let entries = zip_entries(&target);
    assert_eq!(entries.len(), 3);
    let entry_a = entries
        .iter()
        .find(|(_, bytes)| bytes == b"bytes-a")
        .expect("frozen attachment a remains in the zip");
    let entry_b = entries
        .iter()
        .find(|(_, bytes)| bytes == b"bytes-b")
        .expect("attachment b remains in the zip");
    let chat_txt = String::from_utf8(
        entries
            .iter()
            .find(|(name, _)| name == "chat.txt")
            .unwrap()
            .1
            .clone(),
    )
    .unwrap();
    assert!(chat_txt.contains(&format!("] Ana: {}: A", entry_a.0)));
    assert!(chat_txt.contains(&format!("] Ana: {}: B", entry_b.0)));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn export_skips_file_vanished_between_passes_and_notes_it() {
    let dir = temp_dir("vanished-between");
    let target = dir.join("chat.zip");
    let (store, chat) = store_with_chat();
    let path_a = dir.join("a.jpg");
    let path_b = dir.join("b.jpg");
    std::fs::write(&path_a, b"bytes-a").unwrap();
    std::fs::write(&path_b, b"bytes-b").unwrap();
    store
        .upsert_messages(&[
            message(
                &chat,
                "a",
                1_700_000_000,
                MessageKind::Image {
                    media: media("image/jpeg", 7, &path_a),
                    caption: Some("A".into()),
                },
            ),
            message(
                &chat,
                "b",
                1_700_000_010,
                MessageKind::Image {
                    media: media("image/jpeg", 7, &path_b),
                    caption: Some("B".into()),
                },
            ),
        ])
        .unwrap();
    let vanished = std::cell::Cell::new(false);
    let summary = export_chat_to_zip(
        &store,
        &chat,
        true,
        &target,
        &|| false,
        &mut |done, total| {
            if !vanished.get() && total == 2 && done == total {
                std::fs::remove_file(&path_b).unwrap();
                vanished.set(true);
            }
        },
    )
    .unwrap();
    assert!(vanished.get());
    assert_eq!(summary.media_files, 1);
    let entries = zip_entries(&target);
    assert_eq!(entries.len(), 2);
    assert!(entries.iter().any(|(_, bytes)| bytes == b"bytes-a"));
    assert!(!entries.iter().any(|(_, bytes)| bytes == b"bytes-b"));
    let chat_txt = String::from_utf8(
        entries
            .iter()
            .find(|(name, _)| name == "chat.txt")
            .unwrap()
            .1
            .clone(),
    )
    .unwrap();
    assert!(chat_txt.contains("1 media file was missing and not included."));
    assert!(chat_txt.contains("] Ana: <media omitted>: B"));
    assert!(!chat_txt.contains("photo-1700000010-2.jpg"));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn export_cancel_and_failure_leave_nothing_behind() {
    let dir = temp_dir("cancel");
    let target = dir.join("cancelled.zip");
    let (store, chat) = store_with_chat();
    let big_path = dir.join("big.bin");
    std::fs::write(&big_path, vec![7u8; 300 * 1024]).unwrap();
    let image = message(
        &chat,
        "big",
        1_700_000_000,
        MessageKind::Document {
            media: media("application/octet-stream", 300 * 1024, &big_path),
            file_name: "big.bin".into(),
            caption: None,
        },
    );
    store.upsert_message(&image).unwrap();
    let calls = std::cell::Cell::new(0u32);
    let result = export_chat_to_zip(
        &store,
        &chat,
        true,
        &target,
        &|| {
            let next = calls.get() + 1;
            calls.set(next);
            next > 4
        },
        &mut |_, _| {},
    );
    assert_eq!(result, Err(ExportError::Cancelled));
    assert!(!target.exists());
    assert!(!has_part_file(&dir));

    let failed_target = dir.join("occupied.zip");
    std::fs::create_dir(&failed_target).unwrap();
    let result = export_chat_to_zip(
        &store,
        &chat,
        false,
        &failed_target,
        &|| false,
        &mut |_, _| {},
    );
    assert!(matches!(result, Err(ExportError::Failed(_))));
    assert!(failed_target.is_dir());
    assert!(!has_part_file(&dir));

    let missing_parent = dir.join("missing").join("out.zip");
    let result = export_chat_to_zip(
        &store,
        &chat,
        false,
        &missing_parent,
        &|| false,
        &mut |_, _| {},
    );
    assert!(matches!(result, Err(ExportError::Failed(_))));
    assert!(!missing_parent.exists());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn export_uses_store_effective_now_with_clock_offset() {
    let dir = temp_dir("effective-now");
    let target = dir.join("chat.zip");
    let (store, chat) = store_with_chat();
    let host_now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64);
    store.set_clock_offset_secs(3600);
    let eff = store.effective_now();
    assert!((eff - (host_now + 3600)).abs() <= 5);

    let normal = message(&chat, "keep", host_now - 10, MessageKind::Text("hello".into()));
    let mut expiring = message(
        &chat,
        "exp",
        host_now - 10,
        MessageKind::Text("expires under server clock".into()),
    );
    expiring.ephemeral_expiration = 60;
    store.upsert_messages(&[normal, expiring]).unwrap();

    let mut seen_totals = Vec::new();
    let summary = export_chat_to_zip(
        &store,
        &chat,
        false,
        &target,
        &|| false,
        &mut |_, total| seen_totals.push(total),
    )
    .unwrap();
    assert_eq!(summary.messages, 1);
    assert_eq!(summary.excluded, 1);
    assert!(!seen_totals.is_empty());
    assert!(seen_totals.iter().all(|&total| total == 1));
    let entries = zip_entries(&target);
    let txt = String::from_utf8(entries[0].1.clone()).unwrap();
    assert!(txt.contains("hello"));
    assert!(!txt.contains("expires under server clock"));
    let _ = std::fs::remove_dir_all(&dir);
}
