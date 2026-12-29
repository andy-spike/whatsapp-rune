use std::path::PathBuf;
use std::sync::Arc;

use super::{AccountOwnerOutcome, Core};
use crate::bridge::{self, BackendEvent};
use crate::domain::{ChatId, ChatKind, MessageId, UserId};
use crate::storage::{AccountOwner, ChatStore, SqliteChatStore};
use crate::whatsapp::jid;
use crate::whatsapp::test_support::*;

#[test]
fn ensure_account_owner_fails_closed_on_wipe_or_read_error_and_switches_cleanly() {
    let dir = std::env::temp_dir().join(format!(
        "wr-owner-fail-closed-{}-{}",
        std::process::id(),
        super::now()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let app_db = dir.join("app.db");
    let store = Arc::new(SqliteChatStore::open(&app_db).unwrap());
    let (app, worker) = bridge::channel(None);
    let core = Core::new(store.clone(), worker.sink(), dir.join("cache"));

    let pn_a = jid::parse("15550001111@s.whatsapp.net").unwrap();
    let lid_a = jid::parse("100000000000001@lid").unwrap();
    let pn_b = jid::parse("15550002222@s.whatsapp.net").unwrap();
    let lid_b = jid::parse("100000000000002@lid").unwrap();

    assert_eq!(
        core.ensure_account_owner(Some(&pn_a), Some(&lid_a)),
        AccountOwnerOutcome::Matched
    );
    let chat_id = ChatId::new(ANA);
    let mut chat = core.blank_chat(&chat_id);
    chat.kind = ChatKind::Direct;
    chat.title = "Ana".into();
    store.upsert_chat(&chat).unwrap();

    let external = rusqlite::Connection::open(&app_db).unwrap();
    external
        .execute(
            "CREATE TRIGGER fail_wipe BEFORE DELETE ON chats
             BEGIN SELECT RAISE(ABORT, 'disk full'); END",
            [],
        )
        .unwrap();
    drop(external);

    let mut events = Vec::new();
    app.drain_events(&mut events);
    assert_eq!(
        core.ensure_account_owner(Some(&pn_b), Some(&lid_b)),
        AccountOwnerOutcome::WipeFailed
    );
    assert_eq!(
        store.get_account_owner().unwrap(),
        Some(AccountOwner {
            pn: Some("15550001111@s.whatsapp.net".into()),
            lid: Some("100000000000001@lid".into()),
        })
    );
    assert_eq!(core.own().pn.as_deref(), Some("15550001111@s.whatsapp.net"));
    assert!(store.get_chat(&chat_id).unwrap().is_some());
    app.drain_events(&mut events);
    assert!(!events.iter().any(|e| matches!(e, BackendEvent::LoggedOut)));

    let external = rusqlite::Connection::open(&app_db).unwrap();
    external.execute("DROP TRIGGER fail_wipe", []).unwrap();
    drop(external);

    let signals = crate::whatsapp::ingest::handle(
        &core,
        &Event::PairSuccess(
            whatsapp_rust::types::events::PairSuccess::builder()
                .id(pn_b.clone())
                .lid(lid_b.clone())
                .business_name(String::new())
                .platform(String::new())
                .build(),
        ),
    );
    assert_eq!(signals.len(), 1);
    match &signals[0] {
        crate::whatsapp::ingest::Signal::AccountSwitchConfirmRequired { pn, lid, prompt } => {
            assert_eq!(pn.as_deref(), Some("15550002222@s.whatsapp.net"));
            assert_eq!(lid.as_deref(), Some("100000000000002@lid"));
            assert_eq!(prompt.previous_label, "+•••1111");
            assert_eq!(prompt.new_label, "+•••2222");
        }
        other => panic!("expected AccountSwitchConfirmRequired, got {other:?}"),
    }
    assert!(store.get_chat(&chat_id).unwrap().is_some());
    assert_eq!(
        store.get_account_owner().unwrap(),
        Some(AccountOwner {
            pn: Some("15550001111@s.whatsapp.net".into()),
            lid: Some("100000000000001@lid".into()),
        })
    );

    assert_eq!(
        core.ensure_account_owner(Some(&pn_b), Some(&lid_b)),
        AccountOwnerOutcome::Switched
    );
    assert_eq!(
        store.get_account_owner().unwrap(),
        Some(AccountOwner {
            pn: Some("15550002222@s.whatsapp.net".into()),
            lid: Some("100000000000002@lid".into()),
        })
    );
    app.drain_events(&mut events);
    let logged_out_idx = events
        .iter()
        .position(|e| matches!(e, BackendEvent::LoggedOut))
        .expect("LoggedOut");
    assert!(events.iter().any(|e| matches!(
        e,
        BackendEvent::ScheduledMessagesLoaded(items) if items.is_empty()
    )));
    assert!(events.iter().any(|e| matches!(
        e,
        BackendEvent::ChatThemesLoaded(items) if items.is_empty()
    )));
    let own_idx = events
        .iter()
        .position(|e| {
            matches!(e, BackendEvent::OwnUserLoaded(id) if id.as_str() == "15550002222@s.whatsapp.net")
        })
        .expect("OwnUserLoaded");
    assert!(logged_out_idx < own_idx);

    let external = rusqlite::Connection::open(&app_db).unwrap();
    external.execute("DROP TABLE account_meta", []).unwrap();
    drop(external);
    assert_eq!(core.account_owner_mismatch(Some(&pn_a), Some(&lid_a)), Err(()));
    assert_eq!(
        core.ensure_account_owner(Some(&pn_a), Some(&lid_a)),
        AccountOwnerOutcome::WipeFailed
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn wipe_resets_account_scoped_settings_and_removes_temp_cache_dirs() {
    use crate::domain::{AppLockTimeout, AppSettings};

    let dir = std::env::temp_dir().join(format!(
        "wr-wipe-settings-temp-{}-{}",
        std::process::id(),
        super::now()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    let cache = dir.join("cache");
    std::fs::create_dir_all(cache.join("video-posters")).unwrap();
    std::fs::create_dir_all(cache.join("paste")).unwrap();
    std::fs::create_dir_all(cache.join("tmp-dir-1")).unwrap();
    std::fs::write(cache.join("video-posters/a.jpg"), b"poster").unwrap();
    std::fs::write(cache.join("paste/b.png"), b"paste").unwrap();
    std::fs::write(cache.join("tmp-upload.bin"), b"tmp").unwrap();
    std::fs::write(cache.join("tmp-dir-1/c.bin"), b"tmp").unwrap();
    std::fs::write(cache.join("keep.txt"), b"keep").unwrap();

    let store = Arc::new(SqliteChatStore::open_in_memory().unwrap());
    let (app, worker) = bridge::channel(None);
    let core = Core::new(store.clone(), worker.sink(), cache.clone());
    core.observe_server_timestamp(super::now() - 86_400);
    core.set_settings(AppSettings {
        app_lock_hash: Some("hash".into()),
        app_lock_timeout: AppLockTimeout::OneHour,
        app_lock_failed_attempts: 4,
        app_lock_lockout_until: 999_999,
        chat_lock_passcode_hash: Some("chat-hash".into()),
        chat_lock_passcode_salt: Some("chat-salt".into()),
        channel_notifications: vec!["ch@newsletter".into()],
        call_favorite_contacts: vec![ANA.into()],
        keep_chats_archived: false,
        disable_link_previews: true,
        notification_sound: false,
        ..AppSettings::default()
    });
    let mut events = Vec::new();
    app.drain_events(&mut events);

    assert!(core.wipe());
    assert!(!cache.join("video-posters").exists());
    assert!(!cache.join("paste").exists());
    assert!(!cache.join("tmp-upload.bin").exists());
    assert!(!cache.join("tmp-dir-1").exists());
    assert!(cache.join("keep.txt").exists());
    assert!(!core.clock_ahead());

    let loaded = store.load_settings().unwrap();
    assert_eq!(loaded.app_lock_hash, None);
    assert_eq!(loaded.app_lock_timeout, AppLockTimeout::default());
    assert_eq!(loaded.app_lock_failed_attempts, 0);
    assert_eq!(loaded.app_lock_lockout_until, 0);
    assert_eq!(loaded.chat_lock_passcode_hash, None);
    assert_eq!(loaded.chat_lock_passcode_salt, None);
    assert!(loaded.channel_notifications.is_empty());
    assert!(loaded.call_favorite_contacts.is_empty());
    assert!(loaded.keep_chats_archived);
    assert!(!loaded.disable_link_previews);
    assert!(!loaded.notification_sound);
    app.drain_events(&mut events);
    assert!(
        events
            .iter()
            .any(|e| matches!(e, BackendEvent::SettingsLoaded(_)))
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn prune_media_cache_emits_media_updated_and_protects_irreplaceable() {
    use crate::domain::MediaMeta;
    use std::time::{Duration, SystemTime};

    let dir = std::env::temp_dir().join(format!(
        "wr-prune-media-{}-{}",
        std::process::id(),
        super::now()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    let cache = dir.join("cache");
    let store = Arc::new(SqliteChatStore::open_in_memory().unwrap());
    let (app, worker) = bridge::channel(None);
    let core = Core::new(store.clone(), worker.sink(), cache);
    std::fs::create_dir_all(&core.media_dir).unwrap();

    let chat = ChatId::new(ANA);
    store.upsert_chat(&core.blank_chat(&chat)).unwrap();
    let prunable_id = MessageId::new("PRUNE-1");
    let irrep_id = MessageId::new("IRREP-1");
    let prunable_path = core.media_path(&chat, &prunable_id, "jpg");
    let irrep_path = core.media_path(&chat, &irrep_id, "jpg");
    std::fs::write(&prunable_path, vec![1u8; 4096]).unwrap();
    std::fs::write(&irrep_path, vec![2u8; 4096]).unwrap();
    let old = SystemTime::now() - Duration::from_secs(3600);
    for path in [&prunable_path, &irrep_path] {
        std::fs::File::options()
            .write(true)
            .open(path)
            .unwrap()
            .set_modified(old)
            .unwrap();
    }

    let make_media_msg = |id: MessageId, outgoing: bool, path: PathBuf| MessageItem {
        id,
        chat_id: chat.clone(),
        sender_id: UserId::new(if outgoing { "me" } else { ANA }),
        sender_name: "Ana".into(),
        outgoing,
        timestamp: 100,
        seq: 0,
        kind: MessageKind::Image {
            media: MediaMeta {
                status: MediaStatus::Ready,
                local_path: Some(path),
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
    };
    store
        .upsert_message(&make_media_msg(
            prunable_id.clone(),
            false,
            prunable_path.clone(),
        ))
        .unwrap();
    store
        .set_raw_message(&chat, &prunable_id, b"raw-image-proto")
        .unwrap();
    store
        .upsert_message(&make_media_msg(irrep_id.clone(), true, irrep_path.clone()))
        .unwrap();

    assert_eq!(core.prune_media_cache(0), 1);
    assert!(!prunable_path.exists());
    assert!(irrep_path.exists());
    let mut events = Vec::new();
    app.drain_events(&mut events);
    assert!(events.iter().any(|e| matches!(
        e,
        BackendEvent::MediaUpdated { chat: c, message_id, media }
            if c == &chat && message_id == &prunable_id && media.local_path.is_none()
    )));
    assert!(!events.iter().any(|e| matches!(
        e,
        BackendEvent::MediaUpdated { message_id, .. } if message_id == &irrep_id
    )));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn set_settings_refuses_overwrite_when_initial_load_failed() {
    let dir = std::env::temp_dir().join(format!(
        "wr-settings-protect-{}-{}",
        std::process::id(),
        super::now()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let app_db = dir.join("app.db");
    let store = Arc::new(SqliteChatStore::open(&app_db).unwrap());
    let initial = AppSettings {
        notification_preview: false,
        ..AppSettings::default()
    };
    store.save_settings(&initial).unwrap();
    let conn = rusqlite::Connection::open(&app_db).unwrap();
    conn.execute(
        "UPDATE settings SET json = '{corrupt' WHERE id = 1",
        [],
    )
    .unwrap();
    drop(conn);

    let (_app, worker) = bridge::channel(None);
    let core = Core::new(store, worker.sink(), dir.join("cache"));
    assert!(core.settings_load_error().is_some());
    core.set_settings(AppSettings {
        notification_sound: false,
        ..AppSettings::default()
    });
    let conn = rusqlite::Connection::open(&app_db).unwrap();
    let raw: String = conn
        .query_row(
            "SELECT json FROM settings WHERE id = 1",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(raw, "{corrupt");
    drop(conn);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn comments_migrate_to_sqlite_and_survive_cache_deletion() {
    use crate::domain::CommentItem;
    use crate::storage::CommentCatalog;

    let dir = std::env::temp_dir().join(format!(
        "wr-comments-sqlite-{}-{}",
        std::process::id(),
        super::now()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    let cache = dir.join("cache");
    std::fs::create_dir_all(&cache).unwrap();
    let chat = ChatId::new(GROUP);
    let parent = MessageId::new("POST-1");
    let legacy = CommentItem {
        id: MessageId::new("C-LEGACY"),
        chat_id: chat.clone(),
        parent_message_id: parent.clone(),
        sender_id: UserId::new(ANA),
        sender_name: "Ana".into(),
        outgoing: false,
        timestamp: 50,
        text: "legacy".into(),
    };
    let mut catalog = CommentCatalog::default();
    catalog.upsert_comment(legacy.clone());
    catalog.save(&cache).unwrap();

    let app_db = dir.join("app.db");
    let store = Arc::new(SqliteChatStore::open(&app_db).unwrap());
    let (_app, worker) = bridge::channel(None);
    let core = Core::new(store.clone(), worker.sink(), cache.clone());
    assert!(!CommentCatalog::file_path(&cache).exists());
    assert_eq!(core.comments(&chat, &parent), vec![legacy.clone()]);

    let added = CommentItem {
        id: MessageId::new("C-NEW"),
        chat_id: chat.clone(),
        parent_message_id: parent.clone(),
        sender_id: UserId::new(BOB),
        sender_name: "Bob".into(),
        outgoing: false,
        timestamp: 60,
        text: "new".into(),
    };
    assert!(core.upsert_comment(added.clone()));
    std::fs::remove_dir_all(&cache).unwrap();
    let (_app2, worker2) = bridge::channel(None);
    let reopened = Core::new(store, worker2.sink(), cache);
    assert_eq!(reopened.comments(&chat, &parent), vec![legacy, added]);
    assert_eq!(reopened.comment_counts(&chat), vec![(parent.clone(), 2)]);

    let conn = rusqlite::Connection::open(&app_db).unwrap();
    conn.execute(
        "CREATE TRIGGER fail_comment_insert BEFORE INSERT ON community_comments
         BEGIN SELECT RAISE(ABORT, 'disk full'); END",
        [],
    )
    .unwrap();
    drop(conn);
    let before = reopened.storage_failures();
    assert!(!reopened.upsert_comment(CommentItem {
        id: MessageId::new("C-FAIL"),
        chat_id: chat,
        parent_message_id: parent,
        sender_id: UserId::new(BOB),
        sender_name: "Bob".into(),
        outgoing: false,
        timestamp: 70,
        text: "fail".into(),
    }));
    assert_eq!(reopened.storage_failures(), before + 1);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn committed_live_migrates_chat_and_blank_chat_peeks_deferred_and_ephemeral() {
    let rig = Rig::new();
    let lid = ChatId::new("777001@lid");
    let pn = ChatId::new(ANA);
    let mid = MessageId::new("LIVE-1");
    rig.core.record_committed_message(lid.clone(), mid.clone());
    rig.core
        .record_committed_reaction(lid.clone(), mid.clone(), "Ana".into(), "👍".into());
    rig.core.merge_chats(&lid, &pn);
    assert!(!rig.core.take_committed_message(&lid, &mid));
    assert!(rig.core.take_committed_message(&pn, &mid));
    assert_eq!(
        rig.core.take_committed_reactions(&pn, &mid),
        vec![("Ana".into(), "👍".into())]
    );

    let bob = ChatId::new(BOB);
    rig.store
        .set_contact_disappearing_default(&UserId::new(BOB), 604_800, 100)
        .unwrap();
    rig.core.set_flags(&bob, ChatFlags::pinned(true));
    let peeked = rig.core.blank_chat(&bob);
    assert!(peeked.pinned);
    assert_eq!(peeked.ephemeral_expiration, 604_800);
    assert!(rig.store.get_deferred_chat_flags(&bob).unwrap().is_some());
    assert!(rig.core.add_joined_group(&bob, Some("Bob".into()), 10));
    assert_eq!(rig.store.get_deferred_chat_flags(&bob).unwrap(), None);
}

#[test]
fn merge_chats_invalidates_group_readers_across_all_chats() {
    let rig = Rig::new();
    let group = ChatId::new(GROUP);
    let lid_str = "888002@lid";
    let lid = ChatId::new(lid_str);
    let pn = ChatId::new(ANA);
    let msg_id = MessageId::new("GRP-R-1");
    let member = |id: &str| GroupParticipant {
        id: UserId::new(id),
        name: None,
        is_admin: false,
        is_super_admin: false,
        wire: None,
        label: None,
    };
    rig.store
        .upsert_group(&GroupInfo {
            id: group.clone(),
            subject: "Team".into(),
            description: None,
            owner: None,
            created_at: None,
            participants: vec![member("me"), member(ANA), member(BOB)],
            admins_only: false,
            ephemeral_expiration: 0,
            locked: false,
            membership_approval: false,
            member_add_mode_all: false,
            invite_link: None,
            is_community: false,
            is_announcement_group: false,
            linked_parent_id: None,
            member_link_mode_all: false,
            member_share_history_all: false,
            allow_admin_reports: false,
            limit_sharing: false,
            has_group_history: false,
            participant_label_enabled: false,
            join_request_pending: false,
        })
        .unwrap();
    let _ = rig
        .core
        .group_reads(&group, std::slice::from_ref(&msg_id), &UserId::new(lid_str));
    let (ready, _) =
        rig.core
            .group_reads(&group, std::slice::from_ref(&msg_id), &UserId::new(ANA));
    assert_eq!(ready, vec![msg_id.clone()]);
    rig.core.merge_chats(&lid, &pn);
    let (ready_after, _) =
        rig.core
            .group_reads(&group, std::slice::from_ref(&msg_id), &UserId::new(ANA));
    assert!(ready_after.is_empty());
}