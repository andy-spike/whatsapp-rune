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

    struct ClockSpy<'a> {
        inner: &'a SqliteChatStore,
        seen_count_now: std::sync::atomic::AtomicI64,
        seen_stream_now: std::sync::atomic::AtomicI64,
    }
    impl crate::storage::ChatStoreExtras for ClockSpy<'_> {}
    impl ChatStore for ClockSpy<'_> {
        fn upsert_chat(&self, c: &ChatSummary) -> crate::storage::Result<()> { self.inner.upsert_chat(c) }
        fn list_chats(&self, f: ChatFilter) -> crate::storage::Result<Vec<ChatSummary>> { self.inner.list_chats(f) }
        fn get_chat(&self, c: &ChatId) -> crate::storage::Result<Option<ChatSummary>> { self.inner.get_chat(c) }
        fn delete_chat(&self, c: &ChatId) -> crate::storage::Result<bool> { self.inner.delete_chat(c) }
        fn merge_chat_atomic(&self, a: &ChatId, b: &ChatId) -> crate::storage::Result<Option<(ChatSummary, bool)>> { self.inner.merge_chat_atomic(a, b) }
        fn clear_messages_before(&self, c: &ChatId, t: i64, s: bool) -> crate::storage::Result<usize> { self.inner.clear_messages_before(c, t, s) }
        fn set_pinned(&self, c: &ChatId, p: bool) -> crate::storage::Result<bool> { self.inner.set_pinned(c, p) }
        fn set_muted_until(&self, c: &ChatId, u: Option<i64>) -> crate::storage::Result<bool> { self.inner.set_muted_until(c, u) }
        fn set_archived(&self, c: &ChatId, a: bool) -> crate::storage::Result<bool> { self.inner.set_archived(c, a) }
        fn set_chat_favorite(&self, c: &ChatId, f: bool) -> crate::storage::Result<bool> { self.inner.set_chat_favorite(c, f) }
        fn replace_favorite_chats(&self, cs: &[ChatId]) -> crate::storage::Result<()> { self.inner.replace_favorite_chats(cs) }
        fn set_chat_locked(&self, c: &ChatId, l: bool) -> crate::storage::Result<bool> { self.inner.set_chat_locked(c, l) }
        fn list_labels(&self) -> crate::storage::Result<Vec<ChatLabel>> { self.inner.list_labels() }
        fn upsert_label(&self, l: &ChatLabel) -> crate::storage::Result<()> { self.inner.upsert_label(l) }
        fn delete_label(&self, id: &str) -> crate::storage::Result<()> { self.inner.delete_label(id) }
        fn set_chat_label(&self, c: &ChatId, l: &str, v: bool) -> crate::storage::Result<()> { self.inner.set_chat_label(c, l, v) }
        fn replace_labels_snapshot(&self, ls: &[ChatLabel], ms: &[(ChatId, String)]) -> crate::storage::Result<()> { self.inner.replace_labels_snapshot(ls, ms) }
        fn list_quick_replies(&self) -> crate::storage::Result<Vec<QuickReply>> { self.inner.list_quick_replies() }
        fn upsert_quick_reply(&self, r: &QuickReply) -> crate::storage::Result<()> { self.inner.upsert_quick_reply(r) }
        fn delete_quick_reply(&self, id: &str) -> crate::storage::Result<()> { self.inner.delete_quick_reply(id) }
        fn set_unread_count(&self, c: &ChatId, n: u32) -> crate::storage::Result<bool> { self.inner.set_unread_count(c, n) }
        fn set_chat_ephemeral(&self, c: &ChatId, s: u32) -> crate::storage::Result<bool> { self.inner.set_chat_ephemeral(c, s) }
        fn set_chat_pinned_message(&self, c: &ChatId, id: Option<&MessageId>, u: Option<i64>) -> crate::storage::Result<bool> { self.inner.set_chat_pinned_message(c, id, u) }
        fn set_chat_pinned_messages(&self, c: &ChatId, p: &[ChatPin]) -> crate::storage::Result<bool> { self.inner.set_chat_pinned_messages(c, p) }
        fn set_chat_notify_for(&self, c: &ChatId, n: ChatNotify) -> crate::storage::Result<bool> { self.inner.set_chat_notify_for(c, n) }
        fn upsert_message(&self, m: &MessageItem) -> crate::storage::Result<()> { self.inner.upsert_message(m) }
        fn upsert_messages(&self, ms: &[MessageItem]) -> crate::storage::Result<()> { self.inner.upsert_messages(ms) }
        fn list_messages(&self, c: &ChatId, b: Option<&MessageCursor>, l: usize) -> crate::storage::Result<Vec<MessageItem>> { self.inner.list_messages(c, b, l) }
        fn list_messages_around(&self, c: &ChatId, id: &MessageId, l: usize) -> crate::storage::Result<Vec<MessageItem>> { self.inner.list_messages_around(c, id, l) }
        fn get_message(&self, c: &ChatId, id: &MessageId) -> crate::storage::Result<Option<MessageItem>> { self.inner.get_message(c, id) }
        fn has_nearby_call_message(&self, c: &ChatId, t: i64, v: bool, o: bool) -> crate::storage::Result<bool> { self.inner.has_nearby_call_message(c, t, v, o) }
        fn delete_message(&self, c: &ChatId, id: &MessageId) -> crate::storage::Result<bool> { self.inner.delete_message(c, id) }
        fn mark_deleted(&self, c: &ChatId, id: &MessageId) -> crate::storage::Result<bool> { self.inner.mark_deleted(c, id) }
        fn update_body(&self, c: &ChatId, id: &MessageId, b: &str) -> crate::storage::Result<bool> { self.inner.update_body(c, id, b) }
        fn update_message_kind(&self, c: &ChatId, id: &MessageId, k: &MessageKind) -> crate::storage::Result<bool> { self.inner.update_message_kind(c, id, k) }
        fn set_message_timestamp(&self, c: &ChatId, id: &MessageId, t: i64) -> crate::storage::Result<bool> { self.inner.set_message_timestamp(c, id, t) }
        fn update_receipt(&self, c: &ChatId, id: &MessageId, r: ReceiptState) -> crate::storage::Result<bool> { self.inner.update_receipt(c, id, r) }
        fn record_message_receipt(&self, c: &ChatId, id: &MessageId, u: &UserId, r: ReceiptState, p: bool, a: i64) -> crate::storage::Result<bool> { self.inner.record_message_receipt(c, id, u, r, p, a) }
        fn list_message_receipts(&self, c: &ChatId, id: &MessageId) -> crate::storage::Result<Vec<MessageReceiptEntry>> { self.inner.list_message_receipts(c, id) }
        fn set_receipt_failed(&self, c: &ChatId, id: &MessageId) -> crate::storage::Result<bool> { self.inner.set_receipt_failed(c, id) }
        fn mark_incoming_read(&self, c: &ChatId) -> crate::storage::Result<usize> { self.inner.mark_incoming_read(c) }
        fn mark_incoming_read_up_to(&self, c: &ChatId, t: i64) -> crate::storage::Result<usize> { self.inner.mark_incoming_read_up_to(c, t) }
        fn count_unread_incoming_after(&self, c: &ChatId, t: i64) -> crate::storage::Result<u32> { self.inner.count_unread_incoming_after(c, t) }
        fn fail_all_pending_outgoing(&self) -> crate::storage::Result<usize> { self.inner.fail_all_pending_outgoing() }
        fn set_reaction(&self, c: &ChatId, id: &MessageId, r: &Reaction) -> crate::storage::Result<bool> { self.inner.set_reaction(c, id, r) }
        fn set_starred(&self, c: &ChatId, id: &MessageId, s: bool) -> crate::storage::Result<bool> { self.inner.set_starred(c, id, s) }
        fn set_message_kept(&self, c: &ChatId, id: &MessageId, k: bool) -> crate::storage::Result<bool> { self.inner.set_message_kept(c, id, k) }
        fn mark_view_once_opened(&self, c: &ChatId, id: &MessageId) -> crate::storage::Result<bool> { self.inner.mark_view_once_opened(c, id) }
        fn set_raw_message(&self, c: &ChatId, id: &MessageId, r: &[u8]) -> crate::storage::Result<bool> { self.inner.set_raw_message(c, id, r) }
        fn get_raw_message(&self, c: &ChatId, id: &MessageId) -> crate::storage::Result<Option<Vec<u8>>> { self.inner.get_raw_message(c, id) }
        fn set_message_secret(&self, c: &ChatId, id: &MessageId, s: &[u8]) -> crate::storage::Result<bool> { self.inner.set_message_secret(c, id, s) }
        fn get_message_secret(&self, c: &ChatId, id: &MessageId) -> crate::storage::Result<Option<Vec<u8>>> { self.inner.get_message_secret(c, id) }
        fn search_messages(&self, q: &str, c: Option<&ChatId>, l: usize) -> crate::storage::Result<Vec<SearchHit>> { self.inner.search_messages(q, c, l) }
        fn search_messages_filtered(&self, q: &str, c: Option<&ChatId>, f: Option<SearchMediaFilter>, l: usize) -> crate::storage::Result<Vec<SearchHit>> { self.inner.search_messages_filtered(q, c, f, l) }
        fn list_starred_messages(&self, c: Option<&ChatId>, l: usize) -> crate::storage::Result<Vec<MessageItem>> { self.inner.list_starred_messages(c, l) }
        fn list_chat_gallery(&self, c: &ChatId, l: usize) -> crate::storage::Result<Vec<MessageItem>> { self.inner.list_chat_gallery(c, l) }
        fn find_message_on_or_after(&self, c: &ChatId, t: i64) -> crate::storage::Result<Option<MessageId>> { self.inner.find_message_on_or_after(c, t) }
        fn upsert_contact(&self, c: &ContactInfo) -> crate::storage::Result<()> { self.inner.upsert_contact(c) }
        fn get_contact(&self, id: &UserId) -> crate::storage::Result<Option<ContactInfo>> { self.inner.get_contact(id) }
        fn list_contacts(&self) -> crate::storage::Result<Vec<ContactInfo>> { self.inner.list_contacts() }
        fn upsert_group(&self, g: &GroupInfo) -> crate::storage::Result<()> { self.inner.upsert_group(g) }
        fn get_group(&self, id: &ChatId) -> crate::storage::Result<Option<GroupInfo>> { self.inner.get_group(id) }
        fn list_common_groups(&self, u: &UserId) -> crate::storage::Result<Vec<GroupInfo>> { self.inner.list_common_groups(u) }
        fn update_media(&self, c: &ChatId, id: &MessageId, s: &MediaStatus, l: Option<&Path>, t: Option<&Path>) -> crate::storage::Result<bool> { self.inner.update_media(c, id, s, l, t) }
        fn set_media_sha256(&self, c: &ChatId, id: &MessageId, s: &[u8]) -> crate::storage::Result<bool> { self.inner.set_media_sha256(c, id, s) }
        fn set_media_sha256_batch(&self, es: &[(ChatId, MessageId, Vec<u8>)]) -> crate::storage::Result<usize> { self.inner.set_media_sha256_batch(es) }
        fn find_media_by_sha256(&self, s: &[u8], ec: &ChatId, ei: &MessageId, l: usize) -> crate::storage::Result<Vec<crate::storage::MediaShaSibling>> { self.inner.find_media_by_sha256(s, ec, ei, l) }
        fn list_unindexed_media_raw(&self, l: usize) -> crate::storage::Result<Vec<(ChatId, MessageId, Vec<u8>)>> { self.inner.list_unindexed_media_raw(l) }
        fn list_unindexed_media_raw_after(&self, a: i64, l: usize) -> crate::storage::Result<Vec<crate::storage::UnindexedMediaRawRow>> { self.inner.list_unindexed_media_raw_after(a, l) }
        fn clear_media_path(&self, p: &Path) -> crate::storage::Result<usize> { self.inner.clear_media_path(p) }
        fn load_settings(&self) -> crate::storage::Result<AppSettings> { self.inner.load_settings() }
        fn save_settings(&self, s: &AppSettings) -> crate::storage::Result<()> { self.inner.save_settings(s) }
        fn upsert_call_log(&self, r: &CallRecord) -> crate::storage::Result<()> { self.inner.upsert_call_log(r) }
        fn list_call_logs(&self, l: usize) -> crate::storage::Result<Vec<CallRecord>> { self.inner.list_call_logs(l) }
        fn delete_call_log(&self, id: &str) -> crate::storage::Result<bool> { self.inner.delete_call_log(id) }
        fn clear_call_logs(&self) -> crate::storage::Result<()> { self.inner.clear_call_logs() }
        fn clear_account_data(&self) -> crate::storage::Result<()> { self.inner.clear_account_data() }
        fn effective_now(&self) -> i64 { self.inner.effective_now() }
        fn count_export_excluded(&self, c: &ChatId) -> crate::storage::Result<u64> { self.inner.count_export_excluded(c) }
        fn count_export_messages(&self, c: &ChatId, now: i64) -> crate::storage::Result<u64> {
            self.seen_count_now.store(now, std::sync::atomic::Ordering::SeqCst);
            self.inner.count_export_messages(c, now)
        }
        fn stream_export_messages(&self, c: &ChatId, now: i64, v: &mut dyn FnMut(MessageItem) -> crate::storage::Result<bool>) -> crate::storage::Result<()> {
            self.seen_stream_now.store(now, std::sync::atomic::Ordering::SeqCst);
            self.inner.stream_export_messages(c, now, v)
        }
    }
    let spy = ClockSpy {
        inner: &store,
        seen_count_now: std::sync::atomic::AtomicI64::new(0),
        seen_stream_now: std::sync::atomic::AtomicI64::new(0),
    };
    let summary = export_chat_to_zip(&spy, &chat, false, &target, &|| false, &mut |_, _| {}).unwrap();
    assert_eq!(summary.messages, 1);
    assert_eq!(summary.excluded, 1);
    assert!((spy.seen_count_now.load(std::sync::atomic::Ordering::SeqCst) - (host_now + 3600)).abs() <= 5);
    assert!((spy.seen_stream_now.load(std::sync::atomic::Ordering::SeqCst) - (host_now + 3600)).abs() <= 5);
    let entries = zip_entries(&target);
    let txt = String::from_utf8(entries[0].1.clone()).unwrap();
    assert!(txt.contains("hello"));
    assert!(!txt.contains("expires under server clock"));
    let _ = std::fs::remove_dir_all(&dir);
}
