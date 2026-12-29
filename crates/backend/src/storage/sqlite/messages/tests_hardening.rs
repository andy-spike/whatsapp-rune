use std::path::Path;

use crate::domain::*;
use crate::storage::HistoryExistingUpdate;
use crate::storage::sqlite::test_support::*;

#[test]
fn history_sync_revoke_immediately_scrubs_row_fts_and_queues_files() {
    let store = store();
    let cid = c();
    store.upsert_chat(&chat("c", 100)).unwrap();
    let mut victim = image("v1", "revoked secret caption");
    victim.kind.media_mut().unwrap().local_path = Some("/m/v1.jpg".into());
    victim.kind.media_mut().unwrap().thumbnail_path = Some("/m/v1.thumb.jpg".into());
    victim.kind.media_mut().unwrap().status = MediaStatus::Ready;
    victim.reply_to = Some(QuotedMessage {
        message_id: m("q1"),
        sender_name: "Ana".into(),
        preview: "quoted".into(),
        thumbnail_path: None,
        remote_jid: None,
    });
    victim.mentions = vec![Mention {
        token: "15550001111".into(),
        user: Some(UserId::new("15550001111@s.whatsapp.net")),
        wire: None,
    }];
    victim.link_preview = Some(LinkPreview {
        url: "https://example.com".into(),
        title: Some("Title".into()),
        description: None,
        canonical_url: None,
        thumbnail_path: Some("/m/v1.link.jpg".into()),
    });
    store.upsert_message(&victim).unwrap();
    store.set_raw_message(&cid, &m("v1"), b"raw-secret").unwrap();
    store.set_media_sha256(&cid, &m("v1"), &[0x77; 32]).unwrap();
    assert_eq!(hits(&store, "revoked"), ["v1"]);

    let changed = store
        .commit_history_conversation_with_secrets(
            &cid,
            &[HistoryExistingUpdate {
                id: m("v1"),
                timestamp: None,
                mark_deleted: true,
                mark_starred: false,
                receipt: None,
            }],
            &[],
            &[(m("v1"), b"must-not-restore".to_vec())],
            &[],
            &[],
        )
        .unwrap();
    assert_eq!(changed, vec![m("v1")]);
    let saved = store.get_message(&cid, &m("v1")).unwrap().unwrap();
    assert!(saved.deleted);
    assert_eq!(saved.kind, MessageKind::Text(String::new()));
    assert!(saved.reply_to.is_none());
    assert!(saved.mentions.is_empty());
    assert!(saved.link_preview.is_none());
    assert!(store.get_raw_message(&cid, &m("v1")).unwrap().is_none());
    assert!(hits(&store, "revoked").is_empty());
    let queued: Vec<String> = store
        .pending_file_deletes()
        .unwrap()
        .into_iter()
        .map(|p| p.path.to_string_lossy().into_owned())
        .collect();
    for expected in ["/m/v1.jpg", "/m/v1.thumb.jpg", "/m/v1.link.jpg"] {
        assert!(queued.contains(&expected.to_owned()), "missing {expected}");
    }
}

#[test]
fn view_once_caption_fts_search_and_update_media_guards() {
    let store = store();
    let cid = c();
    store.upsert_chat(&chat("c", 100)).unwrap();

    let mut vo = image("vo1", "ephemeral confidential caption");
    vo.view_once = true;
    vo.kind.media_mut().unwrap().local_path = Some("/m/vo1.jpg".into());
    vo.kind.media_mut().unwrap().thumbnail_path = Some("/m/vo1.thumb.jpg".into());
    vo.kind.media_mut().unwrap().status = MediaStatus::Ready;
    store.upsert_message(&vo).unwrap();
    store.set_raw_message(&cid, &m("vo1"), b"vo-raw").unwrap();

    assert!(hits(&store, "confidential").is_empty());
    assert!(
        store
            .search_messages_filtered("", Some(&cid), Some(SearchMediaFilter::Photos), 10)
            .unwrap()
            .is_empty()
    );
    assert!(
        store
            .search_messages_filtered(
                "confidential",
                Some(&cid),
                Some(SearchMediaFilter::Photos),
                10
            )
            .unwrap()
            .is_empty()
    );
    let vo_fts: i64 = store
        .conn()
        .query_row(
            "SELECT COUNT(*) FROM messages_fts
             WHERE rowid = (SELECT row_id FROM messages WHERE chat_id = ?1 AND id = 'vo1')",
            [&cid.0],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(vo_fts, 0);

    assert!(store.update_body(&cid, &m("vo1"), "updated confidential").unwrap());
    let vo_fts_after_edit: i64 = store
        .conn()
        .query_row(
            "SELECT COUNT(*) FROM messages_fts
             WHERE rowid = (SELECT row_id FROM messages WHERE chat_id = ?1 AND id = 'vo1')",
            [&cid.0],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(vo_fts_after_edit, 0);

    assert!(store.mark_view_once_opened(&cid, &m("vo1")).unwrap());
    let opened = store.get_message(&cid, &m("vo1")).unwrap().unwrap();
    assert!(opened.view_once_opened);
    let MessageKind::Image { caption, media } = opened.kind else {
        panic!("expected image");
    };
    assert!(caption.is_none());
    assert!(media.local_path.is_none());
    assert!(media.thumbnail_path.is_none());
    assert_eq!(media.status, MediaStatus::DeletedPermanently);
    assert!(store.get_raw_message(&cid, &m("vo1")).unwrap().is_none());

    assert!(
        !store
            .update_media(
                &cid,
                &m("vo1"),
                &MediaStatus::Ready,
                Some(Path::new("/m/late.jpg")),
                Some(Path::new("/m/late.thumb.jpg")),
            )
            .unwrap()
    );

    let mut deleted = image("del1", "deleted pic");
    store.upsert_message(&deleted).unwrap();
    assert!(store.mark_deleted(&cid, &m("del1")).unwrap());
    assert!(
        !store
            .update_media(
                &cid,
                &m("del1"),
                &MediaStatus::Ready,
                Some(Path::new("/m/late-del.jpg")),
                None,
            )
            .unwrap()
    );
    deleted.kind.media_mut().unwrap().local_path = Some("/m/reupsert.jpg".into());
    deleted.kind.media_mut().unwrap().status = MediaStatus::Ready;
    deleted.deleted = false;
    store.upsert_message(&deleted).unwrap();
    let after = store.get_message(&cid, &m("del1")).unwrap().unwrap();
    assert!(after.deleted);
    assert!(after.kind.media().unwrap().local_path.is_none());
}

#[test]
fn merge_upsert_and_set_raw_message_never_repopulate_scrubbed_rows() {
    let store = store();
    let cid = c();
    store.upsert_chat(&chat("c", 100)).unwrap();

    let mut item = image("m-del", "secret");
    item.kind.media_mut().unwrap().local_path = Some("/m/del.jpg".into());
    item.kind.media_mut().unwrap().thumbnail_path = Some("/m/del.thumb.jpg".into());
    item.kind.media_mut().unwrap().status = MediaStatus::Ready;
    item.reply_to = Some(QuotedMessage {
        message_id: m("q"),
        sender_name: "Ana".into(),
        preview: "quote".into(),
        thumbnail_path: None,
        remote_jid: None,
    });
    item.mentions = vec![Mention {
        token: "ana".into(),
        user: Some(UserId::new("u")),
        wire: None,
    }];
    item.link_preview = Some(LinkPreview {
        url: "https://example.com".into(),
        title: Some("Link".into()),
        description: None,
        canonical_url: None,
        thumbnail_path: None,
    });
    store.upsert_message(&item).unwrap();
    assert!(store.mark_deleted(&cid, &m("m-del")).unwrap());
    assert!(store.scrub_deleted_message(&cid, &m("m-del")).unwrap());

    let mut resent = item.clone();
    resent.deleted = false;
    store.upsert_message(&resent).unwrap();
    assert!(!store.set_raw_message(&cid, &m("m-del"), b"raw").unwrap());
    store
        .upsert_messages_with_raw(&[resent.clone()], &[(m("m-del"), b"raw2".to_vec())])
        .unwrap();
    store
        .save_message_with_chat(&resent, Some(b"raw3"), &chat("c", 101))
        .unwrap();
    let loaded = store.get_message(&cid, &m("m-del")).unwrap().unwrap();
    assert!(loaded.deleted);
    assert_eq!(loaded.kind, MessageKind::Text(String::new()));
    assert!(loaded.reply_to.is_none());
    assert!(loaded.mentions.is_empty());
    assert!(loaded.link_preview.is_none());
    assert!(store.get_raw_message(&cid, &m("m-del")).unwrap().is_none());

    let mut vo = image("m-vo", "secret vo");
    vo.view_once = true;
    vo.kind.media_mut().unwrap().local_path = Some("/m/vo.jpg".into());
    vo.kind.media_mut().unwrap().status = MediaStatus::Ready;
    vo.reply_to = item.reply_to.clone();
    vo.mentions = item.mentions.clone();
    vo.link_preview = item.link_preview.clone();
    store.upsert_message(&vo).unwrap();
    assert!(store.mark_view_once_opened(&cid, &m("m-vo")).unwrap());
    store.upsert_message(&vo).unwrap();
    assert!(!store.set_raw_message(&cid, &m("m-vo"), b"vo-raw").unwrap());
    let vo_after = store.get_message(&cid, &m("m-vo")).unwrap().unwrap();
    assert!(vo_after.view_once_opened);
    let MessageKind::Image { caption, media } = vo_after.kind else {
        panic!("expected image");
    };
    assert!(caption.is_none());
    assert!(media.local_path.is_none());
    assert_eq!(media.status, MediaStatus::DeletedPermanently);
    assert!(vo_after.link_preview.is_none());
    assert!(store.get_raw_message(&cid, &m("m-vo")).unwrap().is_none());
}

#[test]
fn wipe_pending_survives_reopen_and_keeps_account_owner_none() {
    let dir = std::env::temp_dir().join(format!("wr-wipe-pending-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let path = dir.join("app.db");
    {
        let store = SqliteChatStore::open(&path).unwrap();
        assert!(!store.get_wipe_pending().unwrap());
        store
            .set_account_owner(&crate::storage::AccountOwner {
                pn: Some("1555@s.whatsapp.net".into()),
                lid: Some("100@lid".into()),
            })
            .unwrap();
        store.clear_account_data().unwrap();
        assert!(store.get_wipe_pending().unwrap());
        assert_eq!(store.get_account_owner().unwrap(), None);
    }
    let reopened = SqliteChatStore::open(&path).unwrap();
    assert!(reopened.get_wipe_pending().unwrap());
    assert_eq!(reopened.get_account_owner().unwrap(), None);
    reopened.set_wipe_pending(false).unwrap();
    assert!(!reopened.get_wipe_pending().unwrap());
    drop(reopened);
    std::fs::remove_dir_all(&dir).unwrap();
}
