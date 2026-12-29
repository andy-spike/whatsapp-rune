use std::path::PathBuf;
use std::sync::Arc;

use super::*;
use crate::bridge;
use crate::domain::*;
use crate::storage::{ChatStore, SqliteChatStore};
use crate::whatsapp::core::Core;

fn sqlite_rig() -> (Arc<Core>, Arc<SqliteChatStore>, bridge::AppBridge, PathBuf) {
    static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let dir = std::env::temp_dir().join(format!(
        "whatsapp-rune-expiry-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let store = Arc::new(SqliteChatStore::open_in_memory().unwrap());
    let (app, worker) = bridge::channel(None);
    let core = Arc::new(Core::new(store.clone(), worker.sink(), dir.clone()));
    (core, store, app, dir)
}

fn base_message(chat: &ChatId, id: &str, ts: i64, kind: MessageKind, exp: u32) -> MessageItem {
    MessageItem {
        id: MessageId::new(id),
        chat_id: chat.clone(),
        sender_id: UserId::new("15550001111@s.whatsapp.net"),
        sender_name: "Ana".into(),
        outgoing: false,
        timestamp: ts,
        seq: 0,
        kind,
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
        ephemeral_expiration: exp,
        ephemeral_start: 0,
        link_preview: None,
        label_ids: Vec::new(),
    }
}

fn media_message(
    chat: &ChatId,
    id: &str,
    ts: i64,
    local: PathBuf,
    thumb: PathBuf,
    exp: u32,
) -> MessageItem {
    base_message(
        chat,
        id,
        ts,
        MessageKind::Image {
            media: MediaMeta {
                mime_type: "image/jpeg".into(),
                local_path: Some(local),
                thumbnail_path: Some(thumb),
                status: MediaStatus::Ready,
                ..MediaMeta::default()
            },
            caption: Some("cat".into()),
        },
        exp,
    )
}

fn drain(app: &bridge::AppBridge) -> Vec<BackendEvent> {
    let mut events = Vec::new();
    app.drain_events(&mut events);
    events
}

#[test]
fn cleanup_deletes_rows_fts_relations_secrets_and_only_owned_cached_media() {
    let (core, store, app, dir) = sqlite_rig();
    core.observe_authoritative_server_timestamp(crate::whatsapp::core::now());
    let chat = ChatId::new("15550001111@s.whatsapp.net");
    let mut summary = domain_chat(&chat, 100);
    summary.ephemeral_expiration = 86_400;
    store.upsert_chat(&summary).unwrap();

    let media_dir = core.media_dir.clone();
    std::fs::create_dir_all(&media_dir).unwrap();
    let local = media_dir.join("victim.jpg");
    let thumb = media_dir.join("victim.thumb.jpg");
    std::fs::write(&local, b"image").unwrap();
    std::fs::write(&thumb, b"thumb").unwrap();
    let outside = dir.join("user-chosen.jpg");
    std::fs::write(&outside, b"user").unwrap();

    let now = crate::whatsapp::core::now();
    let old_ts = now - 500;
    let mut text = base_message(&chat, "text1", old_ts, MessageKind::Text("secret words".into()), 100);
    text.outgoing = false;
    let media = media_message(&chat, "media1", old_ts, local.clone(), thumb.clone(), 100);
    let outside_msg = media_message(&chat, "outside", old_ts, outside.clone(), thumb.clone(), 100);

    store.upsert_messages(&[text, media, outside_msg]).unwrap();
    store
        .set_reaction(
            &chat,
            &MessageId::new("text1"),
            &Reaction {
                emoji: "👍".into(),
                sender_id: UserId::new("15550002222@s.whatsapp.net"),
                sender_name: Some("Bo".into()),
            },
        )
        .unwrap();
    store
        .set_message_secret(&chat, &MessageId::new("text1"), &[7u8; 32])
        .unwrap();
    store
        .record_message_receipt(
            &chat,
            &MessageId::new("text1"),
            &UserId::new("15550002222@s.whatsapp.net"),
            ReceiptState::Read,
            false,
            1_100,
        )
        .unwrap();
    store
        .set_message_label(&chat, &MessageId::new("text1"), "work", true)
        .unwrap();
    let deleted = expire_messages(&core);
    assert_eq!(deleted, 3);
    assert_eq!(store.test_message_rows(&chat, &MessageId::new("text1")), 0);
    assert_eq!(store.test_message_rows(&chat, &MessageId::new("media1")), 0);
    assert_eq!(store.test_message_rows(&chat, &MessageId::new("outside")), 0);
    assert_eq!(store.test_count("message_reactions"), 0);
    assert_eq!(store.test_count("message_receipts"), 0);
    assert_eq!(store.test_count("message_secrets"), 0);
    assert_eq!(store.test_count("message_labels"), 0);
    assert_eq!(store.test_count("messages_fts"), 0);
    assert_eq!(store.search_messages("secret", None, 10).unwrap().len(), 0);
    assert_eq!(store.expired_messages(crate::whatsapp::core::now(), 10).unwrap().len(), 0);
    assert!(!local.exists());
    assert!(!thumb.exists());
    assert!(outside.exists(), "user-chosen path must never be deleted");
    let events = drain(&app);
    assert_eq!(
        events
            .iter()
            .filter(|event| matches!(event, BackendEvent::MessageRemoved { .. }))
            .count(),
        3
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn shared_cached_media_survives_until_last_referencing_message_expires() {
    let (core, store, _app, dir) = sqlite_rig();
    core.observe_authoritative_server_timestamp(crate::whatsapp::core::now());
    let chat = ChatId::new("15550001111@s.whatsapp.net");
    store.upsert_chat(&domain_chat(&chat, 100)).unwrap();
    let media_dir = core.media_dir.clone();
    std::fs::create_dir_all(&media_dir).unwrap();
    let shared = media_dir.join("shared.jpg");
    let thumb = media_dir.join("shared.thumb.jpg");
    std::fs::write(&shared, b"bytes").unwrap();
    std::fs::write(&thumb, b"thumb").unwrap();
    let now = crate::whatsapp::core::now();
    let old_ts = now - 500;
    let expiring = media_message(&chat, "expiring", old_ts, shared.clone(), thumb.clone(), 100);
    let mut longer = media_message(&chat, "longer", old_ts, shared.clone(), thumb.clone(), 5_000);
    longer.ephemeral_expiration = 5_000;
    store.upsert_messages(&[expiring, longer]).unwrap();

    assert_eq!(expire_messages(&core), 1);
    assert!(shared.exists());
    assert!(thumb.exists());

    let chat2 = ChatId::new("15550002222@s.whatsapp.net");
    store.upsert_chat(&domain_chat(&chat2, 100)).unwrap();
    let mut second = media_message(&chat2, "second", old_ts, shared.clone(), thumb.clone(), 100);
    second.chat_id = chat2.clone();
    store.upsert_message(&second).unwrap();
    assert_eq!(expire_messages(&core), 1);
    assert!(shared.exists(), "other message still uses the file");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn failed_file_deletion_still_removes_the_expired_row() {
    let (core, store, _app, dir) = sqlite_rig();
    core.observe_authoritative_server_timestamp(crate::whatsapp::core::now());
    let chat = ChatId::new("15550001111@s.whatsapp.net");
    store.upsert_chat(&domain_chat(&chat, 100)).unwrap();
    let media_dir = core.media_dir.clone();
    std::fs::create_dir_all(&media_dir).unwrap();
    let blocked = media_dir.join("blocked.jpg");
    std::fs::create_dir(&blocked).unwrap();
    let thumb = media_dir.join("blocked.thumb.jpg");
    std::fs::write(&thumb, b"thumb").unwrap();
    let old_ts = crate::whatsapp::core::now() - 500;
    let message = media_message(&chat, "blocked", old_ts, blocked.clone(), thumb.clone(), 100);
    store.upsert_message(&message).unwrap();
    assert_eq!(expire_messages(&core), 1);
    assert_eq!(store.test_message_rows(&chat, &MessageId::new("blocked")), 0);
    assert!(blocked.is_dir());
    assert!(!thumb.exists());
    assert_eq!(store.pending_file_deletes().unwrap().len(), 1);
    std::fs::remove_dir(&blocked).unwrap();
    std::fs::write(&blocked, b"later").unwrap();
    assert_eq!(expire_messages(&core), 0);
    assert!(!blocked.exists());
    assert!(store.pending_file_deletes().unwrap().is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn expiry_cleanup_runs_after_restart_and_clock_rollback_keeps_expired_hidden() {
    let dir = std::env::temp_dir().join(format!("whatsapp-rune-expiry-restart-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let db = dir.join("app.db");
    let chat = ChatId::new("15550001111@s.whatsapp.net");
    {
        let store = SqliteChatStore::open(&db).unwrap();
        store.upsert_chat(&domain_chat(&chat, 100)).unwrap();
        let now = crate::whatsapp::core::now();
        let old = base_message(&chat, "old", now - 500, MessageKind::Text("old".into()), 100);
        let fresh = base_message(&chat, "fresh", now - 50, MessageKind::Text("fresh".into()), 100);
        store.upsert_messages(&[old, fresh]).unwrap();
        assert!(store.get_message(&chat, &MessageId::new("old")).unwrap().is_none());
        assert!(store.get_message(&chat, &MessageId::new("fresh")).unwrap().is_some());
    }
    let store = Arc::new(SqliteChatStore::open(&db).unwrap());
    let (_app, worker) = bridge::channel(None);
    let core = Arc::new(Core::new(store.clone(), worker.sink(), dir.join("cache")));
    core.observe_authoritative_server_timestamp(crate::whatsapp::core::now());
    assert_eq!(expire_messages(&core), 1);
    assert_eq!(store.test_message_rows(&chat, &MessageId::new("old")), 0);
    assert_eq!(store.test_message_rows(&chat, &MessageId::new("fresh")), 1);
    drop(core);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn clock_behind_newest_message_skips_purge_and_deletes_nothing() {
    let (core, store, _app, dir) = sqlite_rig();
    let chat = ChatId::new("15550001111@s.whatsapp.net");
    store.upsert_chat(&domain_chat(&chat, 100)).unwrap();
    let now = crate::whatsapp::core::now();
    let old = base_message(
        &chat,
        "old",
        now - 500,
        MessageKind::Text("old".into()),
        100,
    );
    let future = base_message(
        &chat,
        "future",
        now + 10 * 365 * 86_400,
        MessageKind::Text("future".into()),
        100,
    );
    store.upsert_messages(&[old, future]).unwrap();
    assert_eq!(expire_messages(&core), 0);
    assert_eq!(store.test_message_rows(&chat, &MessageId::new("old")), 1);
    assert_eq!(store.test_message_rows(&chat, &MessageId::new("future")), 1);
    assert!(next_wake(&core).is_none());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn pending_deletes_retry_respect_cache_folder_still_referenced_and_missing() {
    let (core, store, _app, dir) = sqlite_rig();
    core.observe_authoritative_server_timestamp(crate::whatsapp::core::now());
    let chat = ChatId::new("15550001111@s.whatsapp.net");
    store.upsert_chat(&domain_chat(&chat, 100)).unwrap();
    let media_dir = core.media_dir.clone();
    std::fs::create_dir_all(&media_dir).unwrap();
    let outside = dir.join("outside.jpg");
    std::fs::write(&outside, b"outside").unwrap();
    let shared = media_dir.join("shared-pending.jpg");
    std::fs::write(&shared, b"shared").unwrap();
    let missing = media_dir.join("missing-pending.jpg");
    let now = crate::whatsapp::core::now();
    let old_ts = now - 500;
    for (id, path) in [("keep", shared.clone()), ("gone", outside.clone())] {
        let message = media_message(&chat, id, old_ts, path, media_dir.join("t.jpg"), 100);
        store.upsert_message(&message).unwrap();
    }
    let referenced = base_message(
        &chat,
        "other",
        now - 10,
        MessageKind::Text("other".into()),
        0,
    );
    store.upsert_message(&referenced).unwrap();
    store.test_add_pending_delete(&outside, now);
    store.test_add_pending_delete(&shared, now);
    store.test_add_pending_delete(&missing, now);
    assert_eq!(retry_pending_file_deletes(&core), 0);
    assert!(outside.exists());
    assert!(shared.exists());
    let pending: Vec<_> = store
        .pending_file_deletes()
        .unwrap()
        .into_iter()
        .map(|entry| entry.path)
        .collect();
    assert!(!pending.contains(&outside));
    assert!(pending.contains(&shared));
    assert!(!pending.contains(&missing));
    store.test_add_pending_delete(&outside, now);
    assert_eq!(expire_messages(&core), 2);
    assert!(outside.exists());
    assert!(!shared.exists());
    assert!(store.pending_file_deletes().unwrap().is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}

fn domain_chat(id: &ChatId, ts: i64) -> ChatSummary {
    ChatSummary {
        id: id.clone(),
        kind: ChatKind::Direct,
        title: "Ana".into(),
        avatar_path: None,
        initials: "A".into(),
        last_message_preview: String::new(),
        last_mentions: Vec::new(),
        last_sender: None,
        last_media: None,
        last_message_ts: ts,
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
    }
}

#[tokio::test]
async fn disappearing_timer_change_rolls_back_on_failure() {
    let (core, store, app, dir) = sqlite_rig();
    core.observe_authoritative_server_timestamp(crate::whatsapp::core::now());
    let chat = ChatId::new("15550001111@s.whatsapp.net");
    let mut summary = domain_chat(&chat, 100);
    summary.ephemeral_expiration = 86_400;
    store.upsert_chat(&summary).unwrap();
    set_disappearing_timer(core.clone(), None, chat.clone(), 604_800).await;
    assert_eq!(
        store.get_chat(&chat).unwrap().unwrap().ephemeral_expiration,
        86_400
    );
    let events = drain(&app);
    assert!(events.iter().any(|event| matches!(
        event,
        BackendEvent::ChatUpserted(updated)
            if updated.id == chat && updated.ephemeral_expiration == 86_400
    )));
    assert!(events
        .iter()
        .any(|event| matches!(event, BackendEvent::Error { .. })));
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn pin_message_failure_rolls_back_local_pin() {
    let (core, store, app, dir) = sqlite_rig();
    let chat = ChatId::new("15550001111@s.whatsapp.net");
    let summary = domain_chat(&chat, 100);
    store.upsert_chat(&summary).unwrap();
    let message = base_message(&chat, "pm1", now(), MessageKind::Text("hi".into()), 0);
    store.upsert_message(&message).unwrap();
    pin_message(
        core.clone(),
        None,
        chat.clone(),
        MessageId::new("pm1"),
        86_400,
    )
    .await;
    let saved = store.get_chat(&chat).unwrap().unwrap();
    assert!(saved.pinned_messages.is_empty());
    assert_eq!(saved.pinned_message_id, None);
    let events = drain(&app);
    assert!(events
        .iter()
        .any(|event| matches!(event, BackendEvent::Error { .. })));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn expire_messages_cleans_up_order_thumbnail() {
    let (core, store, _app, dir) = sqlite_rig();
    core.observe_authoritative_server_timestamp(crate::whatsapp::core::now());
    let chat = ChatId::new("15550001111@s.whatsapp.net");
    store.upsert_chat(&domain_chat(&chat, 100)).unwrap();
    let media_dir = core.media_dir.clone();
    std::fs::create_dir_all(&media_dir).unwrap();
    let thumb = media_dir.join("order.thumb.jpg");
    std::fs::write(&thumb, b"order-thumb").unwrap();
    let old_ts = crate::whatsapp::core::now() - 500;
    let order = base_message(
        &chat,
        "order1",
        old_ts,
        MessageKind::Order(OrderCard {
            order_id: "ord-1".into(),
            thumbnail_path: Some(thumb.clone()),
            ..OrderCard::default()
        }),
        100,
    );
    store.upsert_message(&order).unwrap();
    assert_eq!(expire_messages(&core), 1);
    assert_eq!(store.test_message_rows(&chat, &MessageId::new("order1")), 0);
    assert!(!thumb.exists());
    let _ = std::fs::remove_dir_all(&dir);
}
