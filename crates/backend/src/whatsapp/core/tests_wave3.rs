use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use super::{ActionAckState, Core, PendingAction};
use crate::bridge;
use crate::domain::{
    ChatId, MediaMeta, MediaStatus, MessageId, StatusContent, StatusItem, UserId,
};
use crate::storage::{ChatStore, SqliteChatStore, StorageError};
use crate::whatsapp::actions::clock_behind;
use crate::whatsapp::jid;
use crate::whatsapp::test_support::*;

fn temp_dir(prefix: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "{prefix}-{}-{}",
        std::process::id(),
        super::now()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn pending_edit(chat: &ChatId, id: &str) -> PendingAction {
    PendingAction::Edit {
        chat: chat.clone(),
        id: MessageId::new(id),
        new_body: "new".into(),
        new_mentions: Vec::new(),
        new_raw: Vec::new(),
        edited_at: 1_750_000_100,
    }
}

#[test]
fn wipe_epoch_quarantine_and_history_import_wait_coordinate_safely() {
    let store = Arc::new(SqliteChatStore::open_in_memory().unwrap());
    let (_app, worker) = bridge::channel(None);
    let core = Arc::new(Core::new(
        store,
        worker.sink(),
        temp_dir("wr-core-w3-fence"),
    ));

    let e0 = core.wipe_epoch();
    assert!(!core.is_quarantined());
    assert!(!core.is_fenced(e0));

    let (import_epoch, guard) = core.begin_blocking_db_work().expect("import allowed");
    assert_eq!(import_epoch, e0);
    assert!(!core.wait_for_blocking_db_work(Duration::from_millis(25)));

    let waiter_core = core.clone();
    let waiter =
        std::thread::spawn(move || waiter_core.wait_for_blocking_db_work(Duration::from_secs(2)));
    std::thread::sleep(Duration::from_millis(20));
    drop(guard);
    assert!(waiter.join().unwrap());

    core.set_quarantined(true);
    assert!(core.is_quarantined());
    assert!(core.is_fenced(e0));
    assert!(core.begin_blocking_db_work().is_none());

    core.set_quarantined(false);
    let e1 = core.advance_wipe_epoch();
    assert!(e1 > e0);
    assert!(core.is_fenced(e0));
    assert!(!core.is_fenced(e1));

    core.observe_authoritative_server_timestamp(super::now() - 86_400);
    assert!(core.has_server_clock());
    core.request_offline_flush();
    assert!(core.take_offline_flush_requested());
    assert!(!core.take_offline_flush_requested());
    assert_eq!(core.upload_memory_permits().available_permits(), 512);

    assert!(core.wipe());
    assert!(core.wipe_epoch() > e1);
    assert!(!core.has_server_clock());
}

#[test]
fn pair_success_mismatch_and_read_error_quarantine_synchronously() {
    let dir = temp_dir("wr-core-w3-pair-quarantine");
    let app_db = dir.join("app.db");
    let store = Arc::new(SqliteChatStore::open(&app_db).unwrap());
    let (_app, worker) = bridge::channel(None);
    let core = Core::new(store, worker.sink(), dir.join("cache"));

    let pn_a = jid::parse("15550001111@s.whatsapp.net").unwrap();
    let lid_a = jid::parse("100000000000001@lid").unwrap();
    let pn_b = jid::parse("15550002222@s.whatsapp.net").unwrap();
    let lid_b = jid::parse("100000000000002@lid").unwrap();
    core.ensure_account_owner(Some(&pn_a), Some(&lid_a));
    assert!(!core.is_quarantined());

    let pair_b = Event::PairSuccess(
        whatsapp_rust::types::events::PairSuccess::builder()
            .id(pn_b.clone())
            .lid(lid_b.clone())
            .business_name(String::new())
            .platform(String::new())
            .build(),
    );
    let signals = crate::whatsapp::ingest::handle(&core, &pair_b);
    assert!(matches!(
        signals.as_slice(),
        [crate::whatsapp::ingest::Signal::AccountSwitchConfirmRequired { .. }]
    ));
    assert!(core.is_quarantined());

    core.set_quarantined(false);
    let conn = rusqlite::Connection::open(&app_db).unwrap();
    conn.execute("DROP TABLE account_meta", []).unwrap();
    drop(conn);
    let signals = crate::whatsapp::ingest::handle(&core, &pair_b);
    assert_eq!(signals, vec![crate::whatsapp::ingest::Signal::Ended]);
    assert!(core.is_quarantined());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn server_clock_requires_quorum_for_live_and_ignores_stale_samples() {
    let rig = Rig::new();
    let base = super::now();
    let future = base + 3_600;

    rig.core.observe_live_timestamp(future);
    assert!(!rig.core.has_server_clock());
    assert!((rig.core.effective_now() - base).abs() <= 5);

    rig.core.observe_live_timestamp(future + 15);
    assert!(!rig.core.has_server_clock());
    assert!((rig.core.effective_now() - base).abs() <= 5);

    rig.core.observe_live_timestamp(future + 30);
    assert!(rig.core.has_server_clock());
    assert!((rig.core.effective_now() - (future + 15)).abs() <= 5);

    let stale = base - 5 * 86_400;
    rig.core.observe_authoritative_server_timestamp(stale);
    assert!((rig.core.effective_now() - (future + 15)).abs() <= 5);

    rig.core.observe_live_timestamp(future + 10_000);
    rig.core.observe_live_timestamp(future + 11_000);
    rig.core.observe_live_timestamp(future + 12_000);
    assert!((rig.core.effective_now() - (future + 15)).abs() <= 5);

    let rig_back = Rig::new();
    let old_anchor = base - 2 * 86_400;
    rig_back.core.observe_authoritative_server_timestamp(old_anchor);
    assert!((rig_back.core.effective_now() - old_anchor).abs() <= 5);
    rig_back.core.observe_live_timestamp(old_anchor + 10);
    rig_back.core.observe_live_timestamp(old_anchor + 20);
    rig_back.core.observe_live_timestamp(old_anchor + 30);
    assert!((rig_back.core.effective_now() - (old_anchor + 20)).abs() <= 5);
}

#[test]
fn clock_behind_respects_server_clock_and_2050_plausibility_cap() {
    let store = Arc::new(SqliteChatStore::open_in_memory().unwrap());
    let (_app, worker) = bridge::channel(None);
    let core = Core::new(
        store.clone(),
        worker.sink(),
        temp_dir("wr-core-w3-clock-behind"),
    );
    let chat = ChatId::new(ANA);
    store.upsert_chat(&core.blank_chat(&chat)).unwrap();

    let make_msg = |id: &str, ts: i64| MessageItem {
        id: MessageId::new(id),
        chat_id: chat.clone(),
        sender_id: UserId::new(ANA),
        sender_name: "Ana".into(),
        outgoing: false,
        timestamp: ts,
        seq: 0,
        kind: MessageKind::Text("ts".into()),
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
        ephemeral_expiration: 0,
        ephemeral_start: 0,
        link_preview: None,
        label_ids: Vec::new(),
    };

    store.upsert_message(&make_msg("ROGUE-2099", 4_070_908_800)).unwrap();
    assert!(!core.has_server_clock());
    assert!(!clock_behind(&core));

    store.delete_chat(&chat).unwrap();
    store.upsert_chat(&core.blank_chat(&chat)).unwrap();
    store
        .upsert_message(&make_msg("FUTURE-2D", super::now() + 2 * 86_400))
        .unwrap();
    assert!(clock_behind(&core));

    core.observe_authoritative_server_timestamp(super::now());
    assert!(core.has_server_clock());
    assert!(!clock_behind(&core));
}

#[test]
fn scope_storage_failures_ignores_concurrent_errors_on_other_threads() {
    let rig = Rig::new();
    let other_core = rig.core.clone();
    let (started_tx, started_rx) = std::sync::mpsc::channel();
    let (proceed_tx, proceed_rx) = std::sync::mpsc::channel();

    let (value, failed) = {
        let handle = std::thread::spawn(move || {
            started_rx.recv().unwrap();
            let _: Option<()> = other_core.checked(Err(StorageError::Corrupt("other".into())));
            proceed_tx.send(()).unwrap();
        });
        let outcome = rig.core.scope_storage_failures(|| {
            started_tx.send(()).unwrap();
            proceed_rx.recv().unwrap();
            42
        });
        handle.join().unwrap();
        outcome
    };
    assert_eq!(value, 42);
    assert!(!failed);
    assert_eq!(rig.core.storage_failures(), 1);

    let (_, outer_failed) = rig.core.scope_storage_failures(|| {
        let (_, inner_failed) = rig.core.scope_storage_failures(|| {
            let _: Option<()> = rig.core.checked(Err(StorageError::Corrupt("same".into())));
        });
        assert!(inner_failed);
    });
    assert!(outer_failed);
}

#[test]
fn prune_media_cache_protects_archived_own_status_media_and_thumbnail() {
    let dir = temp_dir("wr-core-w3-status-prune");
    let store = Arc::new(SqliteChatStore::open_in_memory().unwrap());
    let (_app, worker) = bridge::channel(None);
    let core = Core::new(store.clone(), worker.sink(), dir.join("cache"));
    std::fs::create_dir_all(&core.media_dir).unwrap();

    let archived_media = core.media_dir.join("archived-own.jpg");
    let archived_thumb = core.media_dir.join("archived-own-thumb.jpg");
    let prunable = core.media_dir.join("prunable.jpg");
    for path in [&archived_media, &archived_thumb, &prunable] {
        std::fs::write(path, vec![7u8; 4096]).unwrap();
        let old = std::time::SystemTime::now() - Duration::from_secs(3600);
        std::fs::File::options()
            .write(true)
            .open(path)
            .unwrap()
            .set_modified(old)
            .unwrap();
    }

    let chat = ChatId::new(ANA);
    store.upsert_chat(&core.blank_chat(&chat)).unwrap();
    let prunable_id = MessageId::new("PRUNABLE-STATUS-TEST");
    store
        .upsert_message(&MessageItem {
            id: prunable_id.clone(),
            chat_id: chat.clone(),
            sender_id: UserId::new(ANA),
            sender_name: "Ana".into(),
            outgoing: false,
            timestamp: 100,
            seq: 0,
            kind: MessageKind::Image {
                media: MediaMeta {
                    status: MediaStatus::Ready,
                    local_path: Some(prunable.clone()),
                    thumbnail_path: None,
                    mime_type: "image/jpeg".into(),
                    size_bytes: Some(4096),
                    width: None,
                    height: None,
                    remote_ref: None,
                },
                caption: None,
            },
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
            ephemeral_expiration: 0,
            ephemeral_start: 0,
            link_preview: None,
            label_ids: Vec::new(),
        })
        .unwrap();
    store
        .set_raw_message(&chat, &prunable_id, b"raw-media")
        .unwrap();

    store
        .upsert_status(
            &StatusItem {
                id: MessageId::new("OWN-ARCHIVED"),
                author: UserId::new("me"),
                author_name: "You".into(),
                wire_author: None,
                outgoing: true,
                timestamp: super::now() - crate::domain::STATUS_TTL_SECS - 3600,
                content: StatusContent::Image {
                    media: MediaMeta {
                        status: MediaStatus::Ready,
                        local_path: Some(archived_media.clone()),
                        thumbnail_path: Some(archived_thumb.clone()),
                        mime_type: "image/jpeg".into(),
                        size_bytes: Some(4096),
                        width: None,
                        height: None,
                        remote_ref: None,
                    },
                    caption: None,
                },
                viewed: true,
                raw_proto: None,
                audience: None,
            },
            None,
        )
        .unwrap();

    assert_eq!(core.prune_media_cache(0), 1);
    assert!(archived_media.exists());
    assert!(archived_thumb.exists());
    assert!(!prunable.exists());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn pending_actions_and_nacks_evict_fifo_and_take_removes_on_ack() {
    let rig = Rig::new();
    let chat = ChatId::new(ANA);

    for idx in 1..=257 {
        let id = format!("PA-{idx}");
        assert!(
            rig.core
                .take_nack_or_register(id.clone(), pending_edit(&chat, &id))
                .is_none()
        );
    }
    assert!(rig.core.record_nack("PA-1", "403").is_none());
    assert!(rig.core.record_nack("PA-2", "403").is_some());
    assert!(rig.core.take_pending_action("PA-3").is_some());
    assert!(rig.core.record_nack("PA-3", "403").is_none());
    assert!(rig.core.record_nack("PA-257", "403").is_some());

    for idx in 1..=257 {
        let id = format!("NK-{idx}");
        assert!(rig.core.record_nack(&id, "403").is_none());
    }
    assert!(
        rig.core
            .take_nack_or_register("NK-1".into(), pending_edit(&chat, "NK-1"))
            .is_none()
    );
    assert_eq!(
        rig.core
            .take_nack_or_register("NK-2".into(), pending_edit(&chat, "NK-2"))
            .as_deref(),
        Some("403")
    );
    assert_eq!(
        rig.core
            .take_nack_or_register("NK-257".into(), pending_edit(&chat, "NK-257"))
            .as_deref(),
        Some("403")
    );
}

#[test]
fn edit_nack_rollback_restores_exact_edited_flag_and_timestamp() {
    let dir = temp_dir("wr-core-w4-edit-nack");
    let store = Arc::new(SqliteChatStore::open_in_memory().unwrap());
    let (_app, worker) = bridge::channel(None);
    let core = Arc::new(Core::new(store.clone(), worker.sink(), dir.clone()));
    let chat = ChatId::new(ANA);
    store.upsert_chat(&core.blank_chat(&chat)).unwrap();
    let id = MessageId::new("EDIT-L4");
    let original_item = MessageItem {
        id: id.clone(),
        chat_id: chat.clone(),
        sender_id: UserId::new("me"),
        sender_name: "You".into(),
        outgoing: true,
        timestamp: 1_750_000_000,
        seq: 0,
        kind: MessageKind::Text("original".into()),
        reply_to: None,
        reactions: Vec::new(),
        receipt: ReceiptState::Sent,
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
    store.upsert_message(&original_item).unwrap();
    let raw_v2 =
        whatsapp_rust::waproto::protobuf::Message::encode_to_vec(&wa::Message::text("bad edit"));
    core.observe_authoritative_server_timestamp(1_750_000_100);
    crate::whatsapp::actions::apply_edit_result(
        &core,
        &chat,
        &id,
        "EDIT-NACK-1".into(),
        "bad edit",
        &raw_v2,
    );
    let pending_edit_msg = store.get_message(&chat, &id).unwrap().unwrap();
    assert_eq!(pending_edit_msg.kind, MessageKind::Text("original".into()));
    assert!(!pending_edit_msg.edited);
    assert_eq!(store.get_message_edited_at(&chat, &id).unwrap(), Some(0));
    let action = core.record_nack("EDIT-NACK-1", "403").expect("pending edit");
    crate::whatsapp::ingest::rollback_action(&core, action, "403");
    let rolled_back = store.get_message(&chat, &id).unwrap().unwrap();
    assert_eq!(rolled_back.kind, MessageKind::Text("original".into()));
    assert!(!rolled_back.edited);
    assert_eq!(store.get_message_edited_at(&chat, &id).unwrap(), Some(0));

    let prior_ts = 1_750_000_123;
    assert!(store.update_body_at(&chat, &id, "first edit", prior_ts).unwrap());
    let raw_v3 =
        whatsapp_rust::waproto::protobuf::Message::encode_to_vec(&wa::Message::text("second bad"));
    core.observe_authoritative_server_timestamp(1_750_000_500);
    crate::whatsapp::actions::apply_edit_result(
        &core,
        &chat,
        &id,
        "EDIT-NACK-2".into(),
        "second bad",
        &raw_v3,
    );
    let pending_edit_msg2 = store.get_message(&chat, &id).unwrap().unwrap();
    assert_eq!(pending_edit_msg2.kind, MessageKind::Text("first edit".into()));
    assert!(pending_edit_msg2.edited);
    assert_eq!(store.get_message_edited_at(&chat, &id).unwrap(), Some(prior_ts));
    let action = core.record_nack("EDIT-NACK-2", "403").expect("pending edit 2");
    crate::whatsapp::ingest::rollback_action(&core, action, "403");
    let restored = store.get_message(&chat, &id).unwrap().unwrap();
    assert_eq!(restored.kind, MessageKind::Text("first edit".into()));
    assert!(restored.edited);
    assert_eq!(store.get_message_edited_at(&chat, &id).unwrap(), Some(prior_ts));
    crate::whatsapp::actions::apply_edit_result(
        &core,
        &chat,
        &id,
        "EDIT-ACK-1".into(),
        "confirmed edit",
        &raw_v3,
    );
    assert_eq!(
        store.get_message(&chat, &id).unwrap().unwrap().kind,
        MessageKind::Text("first edit".into())
    );
    crate::whatsapp::ingest::server_ack(
        &core,
        &whatsapp_rust::types::events::ServerAck::builder()
            .id("EDIT-ACK-1".into())
            .class("message".into())
            .build(),
    );
    let confirmed = store.get_message(&chat, &id).unwrap().unwrap();
    assert_eq!(confirmed.kind, MessageKind::Text("confirmed edit".into()));
    assert!(confirmed.edited);
    assert!(store.get_message_edited_at(&chat, &id).unwrap().unwrap() >= 1_750_000_500 - 5);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn save_thumbnails_write_private_mode_atomically_without_part_files() {
    use crate::domain::LinkPreview;

    let dir = temp_dir("wr-core-w4-private-thumbs");
    let store = Arc::new(SqliteChatStore::open_in_memory().unwrap());
    let (_app, worker) = bridge::channel(None);
    let core = Core::new(store, worker.sink(), dir.join("cache"));
    let mut item = MessageItem {
        id: MessageId::new("THUMB-1"),
        chat_id: ChatId::new(ANA),
        sender_id: UserId::new(ANA),
        sender_name: "Ana".into(),
        outgoing: false,
        timestamp: 100,
        seq: 0,
        kind: MessageKind::Image {
            media: MediaMeta {
                mime_type: "image/jpeg".into(),
                ..MediaMeta::default()
            },
            caption: None,
        },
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
        ephemeral_expiration: 0,
        ephemeral_start: 0,
        link_preview: Some(LinkPreview {
            url: "https://example.invalid".into(),
            title: Some("Example".into()),
            description: None,
            canonical_url: None,
            thumbnail_path: None,
        }),
        label_ids: Vec::new(),
    };
    core.save_thumbnail(&mut item, b"thumb-bytes");
    core.save_link_preview_thumbnail(&mut item, b"link-bytes");
    let thumb_path = item.kind.media().unwrap().thumbnail_path.clone().unwrap();
    let link_path = item.link_preview.unwrap().thumbnail_path.unwrap();
    assert_eq!(std::fs::read(&thumb_path).unwrap(), b"thumb-bytes");
    assert_eq!(std::fs::read(&link_path).unwrap(), b"link-bytes");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            std::fs::metadata(&core.media_dir)
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o700
        );
        assert_eq!(
            std::fs::metadata(&thumb_path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert_eq!(
            std::fs::metadata(&link_path).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }
    let has_part = std::fs::read_dir(&core.media_dir)
        .unwrap()
        .flatten()
        .any(|entry| entry.file_name().to_string_lossy().ends_with(".part"));
    assert!(!has_part);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn positive_ack_ring_evicts_fifo_and_matches_early_acks() {
    let rig = Rig::new();
    let chat = ChatId::new(ANA);

    for idx in 1..=257 {
        assert!(rig.core.record_ack(&format!("AK-{idx}")).is_none());
    }
    assert_eq!(
        rig.core
            .take_ack_or_nack_or_register("AK-1".into(), pending_edit(&chat, "AK-1")),
        ActionAckState::Pending
    );
    assert_eq!(
        rig.core
            .take_ack_or_nack_or_register("AK-2".into(), pending_edit(&chat, "AK-2")),
        ActionAckState::Acked
    );
    assert_eq!(
        rig.core
            .take_ack_or_nack_or_register("AK-257".into(), pending_edit(&chat, "AK-257")),
        ActionAckState::Acked
    );

    assert_eq!(
        rig.core
            .take_ack_or_nack_or_register("P-1".into(), pending_edit(&chat, "P-1")),
        ActionAckState::Pending
    );
    assert!(rig.core.record_ack("P-1").is_some());
    assert!(rig.core.record_nack("P-1", "403").is_none());

    assert!(rig.core.record_nack("EARLY-NACK", "479").is_none());
    assert_eq!(
        rig.core
            .take_ack_or_nack_or_register("EARLY-NACK".into(), pending_edit(&chat, "EARLY-NACK")),
        ActionAckState::Nacked("479".into())
    );
}

#[test]
fn set_avatar_deletes_superseded_unreferenced_avatar_and_full_sibling() {
    let dir = temp_dir("wr-core-w5-avatar-evict");
    let store = Arc::new(SqliteChatStore::open_in_memory().unwrap());
    let (_app, worker) = bridge::channel(None);
    let core = Core::new(store.clone(), worker.sink(), dir.join("cache"));
    let ana = ChatId::new(ANA);
    let bob = ChatId::new("15550009999@s.whatsapp.net");
    store.upsert_chat(&core.blank_chat(&ana)).unwrap();
    store.upsert_chat(&core.blank_chat(&bob)).unwrap();

    let avatars_dir = core.media_dir.join("avatars");
    std::fs::create_dir_all(&avatars_dir).unwrap();
    let old_path = core.avatar_path(&ana, "old");
    let old_full = crate::domain::full_avatar_path(&old_path);
    let shared_path = core.avatar_path(&ana, "shared");
    let shared_full = crate::domain::full_avatar_path(&shared_path);
    let new_path = core.avatar_path(&ana, "new");
    std::fs::write(&old_path, b"old").unwrap();
    std::fs::write(&old_full, b"old-full").unwrap();
    std::fs::write(&shared_path, b"shared").unwrap();
    std::fs::write(&shared_full, b"shared-full").unwrap();
    std::fs::write(&new_path, b"new").unwrap();

    core.set_avatar(&ana, Some(old_path.clone()));
    core.set_avatar(&ana, Some(shared_path.clone()));
    assert!(!old_path.exists());
    assert!(!old_full.exists());
    assert!(shared_path.exists());
    assert!(shared_full.exists());

    core.set_avatar(&bob, Some(shared_path.clone()));
    core.set_avatar(&ana, Some(new_path.clone()));
    assert!(shared_path.exists());
    assert!(shared_full.exists());
    assert!(new_path.exists());

    core.set_avatar(&bob, None);
    assert!(!shared_path.exists());
    assert!(!shared_full.exists());
    assert!(new_path.exists());
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn schedule_offline_flush_sets_flag_and_wakes_waiter() {
    let store = Arc::new(SqliteChatStore::open_in_memory().unwrap());
    let (_app, worker) = bridge::channel(None);
    let core = Arc::new(Core::new(
        store,
        worker.sink(),
        temp_dir("wr-core-w4-flush-wake"),
    ));
    let notified = core.offline_flush_notified();
    tokio::pin!(notified);
    notified.as_mut().enable();
    core.schedule_offline_flush();
    assert!(core.offline_flush_requested());
    tokio::time::timeout(Duration::from_secs(1), notified)
        .await
        .expect("offline flush waiter should wake");
    assert!(core.take_offline_flush_requested());
    assert!(!core.offline_flush_requested());
}
