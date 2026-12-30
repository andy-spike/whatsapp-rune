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
        from_me: false,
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
        .commit_history_conversation(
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

    assert!(!store.update_body(&cid, &m("vo1"), "updated confidential", None, 0).unwrap());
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

    assert!(store.mark_view_once_opened(&cid, &m("vo1")).unwrap().0);
    let opened = store.get_message(&cid, &m("vo1")).unwrap().unwrap();
    assert!(opened.view_once_opened);
    let MessageKind::Image { caption, media } = opened.kind else {
        panic!("expected image");
    };
    assert!(caption.is_none());
    assert_eq!(media.local_path.as_deref(), Some(Path::new("/m/vo1.jpg")));
    assert!(media.thumbnail_path.is_none());
    assert_eq!(media.status, MediaStatus::Ready);
    assert!(store.get_raw_message(&cid, &m("vo1")).unwrap().is_none());
    let queued_after_open: Vec<String> = store
        .pending_file_deletes()
        .unwrap()
        .into_iter()
        .map(|p| p.path.to_string_lossy().into_owned())
        .collect();
    assert!(!queued_after_open.contains(&"/m/vo1.jpg".to_owned()));
    assert!(queued_after_open.contains(&"/m/vo1.thumb.jpg".to_owned()));

    assert!(store.scrub_view_once_media(&cid, &m("vo1")).unwrap().0);
    let scrubbed = store.get_message(&cid, &m("vo1")).unwrap().unwrap();
    let MessageKind::Image { media, .. } = scrubbed.kind else {
        panic!("expected image");
    };
    assert!(media.local_path.is_none());
    assert!(media.thumbnail_path.is_none());
    assert_eq!(media.status, MediaStatus::DeletedPermanently);
    let queued_after_scrub: Vec<String> = store
        .pending_file_deletes()
        .unwrap()
        .into_iter()
        .map(|p| p.path.to_string_lossy().into_owned())
        .collect();
    assert!(queued_after_scrub.contains(&"/m/vo1.jpg".to_owned()));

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
        from_me: false,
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
    assert!(store.scrub_deleted_message(&cid, &m("m-del")).unwrap().0);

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
    assert!(store.mark_view_once_opened(&cid, &m("m-vo")).unwrap().0);
    store.upsert_message(&vo).unwrap();
    assert!(!store.set_raw_message(&cid, &m("m-vo"), b"vo-raw").unwrap());
    let vo_after = store.get_message(&cid, &m("m-vo")).unwrap().unwrap();
    assert!(vo_after.view_once_opened);
    let MessageKind::Image { caption, media } = vo_after.kind else {
        panic!("expected image");
    };
    assert!(caption.is_none());
    assert_eq!(media.local_path.as_deref(), Some(Path::new("/m/vo.jpg")));
    assert_eq!(media.status, MediaStatus::Ready);
    assert!(vo_after.link_preview.is_none());
    assert!(store.get_raw_message(&cid, &m("m-vo")).unwrap().is_none());
    assert!(store.scrub_view_once_media(&cid, &m("m-vo")).unwrap().0);
    let vo_scrubbed = store.get_message(&cid, &m("m-vo")).unwrap().unwrap();
    let MessageKind::Image { media, .. } = vo_scrubbed.kind else {
        panic!("expected image");
    };
    assert!(media.local_path.is_none());
    assert_eq!(media.status, MediaStatus::DeletedPermanently);
}

#[test]
fn stores_chat_and_message_meta_and_preserves_opened_and_kept() {
    let store = store();
    let mut summary = chat("c", 10);
    summary.ephemeral_expiration = 86_400;
    summary.pinned_message_id = Some(m("pin"));
    summary.pinned_until = Some(900);
    store.upsert_chat(&summary).unwrap();
    assert_eq!(store.get_chat(&c()).unwrap(), Some(summary));

    let mut item = text("m1", 10, "secret");
    item.view_once = true;
    item.ephemeral_expiration = 604_800;
    item.kept = true;
    item.link_preview = Some(LinkPreview {
        url: "https://example.com".into(),
        title: Some("Example".into()),
        description: Some("Desc".into()),
        canonical_url: Some("https://example.com".into()),
        thumbnail_path: Some("/tmp/link.jpg".into()),
    });
    store.upsert_message(&item).unwrap();
    let loaded = store.get_message(&c(), &m("m1")).unwrap().unwrap();
    assert!(loaded.view_once);
    assert_eq!(loaded.ephemeral_expiration, 604_800);
    assert!(loaded.kept);
    assert_eq!(loaded.link_preview, item.link_preview);
    assert!(store.mark_view_once_opened(&c(), &m("m1")).unwrap().0);

    let mut resent = item.clone();
    resent.kept = false;
    resent.ephemeral_expiration = 0;
    resent.link_preview = None;
    store.upsert_message(&resent).unwrap();
    let merged = store.get_message(&c(), &m("m1")).unwrap().unwrap();
    assert!(merged.view_once_opened);
    assert!(merged.kept);
    assert_eq!(merged.ephemeral_expiration, 604_800);
    assert!(merged.link_preview.is_none());

    let mut plain = text("m2", 11, "plain link");
    plain.link_preview = item.link_preview.clone();
    store.upsert_message(&plain).unwrap();
    let mut plain_resent = plain;
    plain_resent.link_preview = None;
    store.upsert_message(&plain_resent).unwrap();
    assert!(
        store
            .get_message(&c(), &m("m2"))
            .unwrap()
            .unwrap()
            .link_preview
            .is_some()
    );
}

#[test]
fn scrub_opened_view_once_sweeps_sent_outgoing_and_preserves_pending_or_failed() {
    let store = store();
    let cid = c();
    store.upsert_chat(&chat("c", 100)).unwrap();

    let mut sent = image("vo-sent", "sent secret");
    sent.view_once = true;
    sent.outgoing = true;
    sent.receipt = ReceiptState::Sent;
    sent.kind.media_mut().unwrap().local_path = Some("/m/vo-sent.jpg".into());
    sent.kind.media_mut().unwrap().thumbnail_path = Some("/m/vo-sent.thumb.jpg".into());
    sent.kind.media_mut().unwrap().status = MediaStatus::Ready;

    let mut pending = image("vo-pending", "pending secret");
    pending.view_once = true;
    pending.outgoing = true;
    pending.receipt = ReceiptState::Pending;
    pending.kind.media_mut().unwrap().local_path = Some("/m/vo-pending.jpg".into());
    pending.kind.media_mut().unwrap().status = MediaStatus::Ready;

    let mut failed = image("vo-failed", "failed secret");
    failed.view_once = true;
    failed.outgoing = true;
    failed.receipt = ReceiptState::Failed;
    failed.kind.media_mut().unwrap().local_path = Some("/m/vo-failed.jpg".into());
    failed.kind.media_mut().unwrap().status = MediaStatus::Ready;

    store.upsert_messages(&[sent, pending, failed]).unwrap();
    store.set_raw_message(&cid, &m("vo-sent"), b"raw").unwrap();
    store.set_media_sha256(&cid, &m("vo-sent"), &[1u8; 32]).unwrap();

    assert_eq!(store.scrub_opened_view_once_messages().unwrap(), 1);
    assert_eq!(store.scrub_opened_view_once_messages().unwrap(), 0);
    let sent_after = store.get_message(&cid, &m("vo-sent")).unwrap().unwrap();
    assert!(sent_after.view_once_opened);
    let MessageKind::Image { caption, media } = sent_after.kind else {
        panic!("expected image");
    };
    assert!(caption.is_none());
    assert!(media.local_path.is_none());
    assert_eq!(media.status, MediaStatus::DeletedPermanently);
    assert!(store.get_raw_message(&cid, &m("vo-sent")).unwrap().is_none());

    for kept_id in ["vo-pending", "vo-failed"] {
        let kept = store.get_message(&cid, &m(kept_id)).unwrap().unwrap();
        assert!(!kept.view_once_opened);
        assert!(kept.kind.media().unwrap().local_path.is_some());
    }
    let queued: Vec<String> = store
        .pending_file_deletes()
        .unwrap()
        .into_iter()
        .map(|p| p.path.to_string_lossy().into_owned())
        .collect();
    assert!(queued.contains(&"/m/vo-sent.jpg".to_owned()));
    assert!(queued.contains(&"/m/vo-sent.thumb.jpg".to_owned()));
    assert!(!queued.contains(&"/m/vo-pending.jpg".to_owned()));
    assert!(!queued.contains(&"/m/vo-failed.jpg".to_owned()));
}

#[test]
fn view_once_preview_never_leaks_captions_or_filenames() {
    let mut img = image("p1", "secret photo caption");
    img.view_once = true;
    assert_eq!(img.preview(), "Photo");

    let mut vid = message(
        "v1",
        1,
        MessageKind::Video {
            media: MediaMeta::default(),
            caption: Some("secret video caption".into()),
            duration_secs: Some(3),
            gif_playback: false,
            ptv: false,
        },
    );
    vid.view_once = true;
    assert_eq!(vid.preview(), "Video");

    let mut aud = message(
        "a1",
        1,
        MessageKind::Audio {
            media: MediaMeta::default(),
            duration_secs: Some(5),
            ptt: false,
            waveform: Vec::new(),
        },
    );
    aud.view_once = true;
    assert_eq!(aud.preview(), "Voice message");

    let mut doc = message(
        "d1",
        1,
        MessageKind::Document {
            media: MediaMeta::default(),
            file_name: "confidential.pdf".into(),
            caption: Some("secret doc".into()),
        },
    );
    doc.view_once = true;
    assert_eq!(doc.preview(), "View once message");

    let mut placeholder_in = message("ph1", 1, MessageKind::Unavailable);
    placeholder_in.view_once = true;
    placeholder_in.outgoing = false;
    assert_eq!(placeholder_in.preview(), VIEW_ONCE_RECEIVED_TEXT);
    let mut placeholder_out = placeholder_in;
    placeholder_out.outgoing = true;
    assert_eq!(placeholder_out.preview(), VIEW_ONCE_SENT_TEXT);
}

#[test]
fn wipe_pending_survives_reopen_and_keeps_account_owner_none() {
    let dir = std::env::temp_dir().join(format!("wr-wipe-pending-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let path = dir.join("app.db");
    {
        let store = SqliteChatStore::open(&path).unwrap();
        assert!(!store.get_wipe_flags().unwrap().wipe_media);
        store
            .set_account_owner(&crate::storage::AccountOwner {
                pn: Some("1555@s.whatsapp.net".into()),
                lid: Some("100@lid".into()),
            })
            .unwrap();
        store.clear_account_data().unwrap();
        assert!(store.get_wipe_flags().unwrap().wipe_media);
        assert_eq!(store.get_account_owner().unwrap(), None);
    }
    let reopened = SqliteChatStore::open(&path).unwrap();
    assert!(reopened.get_wipe_flags().unwrap().wipe_media);
    assert_eq!(reopened.get_account_owner().unwrap(), None);
    reopened.set_wipe_flags(crate::storage::WipeFlags::default()).unwrap();
    assert!(!reopened.get_wipe_flags().unwrap().wipe_media);
    drop(reopened);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn opening_and_scrubbing_view_once_redacts_existing_reply_quotes() {
    let store = store();
    let cid = c();
    store.upsert_chat(&chat("c", 100)).unwrap();
    let mut vo_open = image("vo-open", "secret open");
    vo_open.view_once = true;
    vo_open.kind.media_mut().unwrap().thumbnail_path = Some("/m/vo-open.thumb.jpg".into());
    let mut vo_scrub = message(
        "vo-scrub",
        2,
        MessageKind::Audio {
            media: MediaMeta::default(),
            duration_secs: Some(3),
            ptt: true,
            waveform: Vec::new(),
        },
    );
    vo_scrub.view_once = true;
    let mut r_open = text("r-open", 10, "reply");
    r_open.reply_to = Some(QuotedMessage {
        message_id: m("vo-open"),
        sender_name: "Ana".into(),
        preview: "secret open".into(),
        thumbnail_path: Some("/m/vo-open.thumb.jpg".into()),
        remote_jid: None,
        from_me: false,
    });
    let mut r_scrub = text("r-scrub", 11, "reply");
    r_scrub.reply_to = Some(QuotedMessage {
        message_id: m("vo-scrub"),
        sender_name: "Ana".into(),
        preview: "leaked".into(),
        thumbnail_path: Some("/m/vo-scrub.thumb.jpg".into()),
        remote_jid: None,
        from_me: false,
    });
    store
        .upsert_messages(&[vo_open, vo_scrub, r_open, r_scrub])
        .unwrap();

    assert!(store.mark_view_once_opened(&cid, &m("vo-open")).unwrap().0);
    let quote_open = store.get_message(&cid, &m("r-open")).unwrap().unwrap().reply_to.unwrap();
    assert_eq!(quote_open.preview, "Photo");
    assert!(quote_open.thumbnail_path.is_none());

    assert!(store.scrub_view_once_media(&cid, &m("vo-scrub")).unwrap().0);
    let quote_scrub = store.get_message(&cid, &m("r-scrub")).unwrap().unwrap().reply_to.unwrap();
    assert_eq!(quote_scrub.preview, "Voice message");
    assert!(quote_scrub.thumbnail_path.is_none());
}

#[test]
fn sha256_dedupe_isolates_view_once_deleted_expired_and_locked_chats() {
    let store = store();
    let open = ChatId::new("open");
    let locked = ChatId::new("locked");
    store.upsert_chat(&chat("open", 100)).unwrap();
    let mut locked_chat = chat("locked", 100);
    locked_chat.locked = true;
    store.upsert_chat(&locked_chat).unwrap();
    let digest = vec![0xCC; 32];

    let mut vo = image("vo", "secret");
    vo.chat_id = open.clone();
    vo.view_once = true;
    vo.kind.media_mut().unwrap().local_path = Some("/m/vo.jpg".into());
    let mut del = image("del", "deleted");
    del.chat_id = open.clone();
    del.deleted = true;
    del.kind.media_mut().unwrap().local_path = Some("/m/del.jpg".into());
    let mut exp = image("exp", "expired");
    exp.chat_id = open.clone();
    exp.timestamp = 10;
    exp.ephemeral_expiration = 50;
    exp.kind.media_mut().unwrap().local_path = Some("/m/exp.jpg".into());
    let mut lck = image("lck", "locked");
    lck.chat_id = locked.clone();
    lck.kind.media_mut().unwrap().local_path = Some("/m/lck.jpg".into());
    let mut target = image("target", "target");
    target.chat_id = open.clone();
    let mut lck_target = image("lck-target", "lck-target");
    lck_target.chat_id = locked.clone();
    store
        .upsert_messages(&[vo, del, exp, lck, target, lck_target])
        .unwrap();
    store.set_raw_message(&open, &m("vo"), b"vo-raw").unwrap();
    assert!(!store.set_media_sha256(&open, &m("vo"), &digest).unwrap());
    assert_eq!(
        store
            .set_media_sha256_batch(&[
                (open.clone(), m("vo"), digest.clone()),
                (open.clone(), m("del"), digest.clone()),
                (open.clone(), m("exp"), digest.clone()),
                (locked.clone(), m("lck"), digest.clone()),
            ])
            .unwrap(),
        3
    );
    assert!(store.list_unindexed_media_raw(10).unwrap().is_empty());
    assert!(store.list_unindexed_media_raw_after(0, 10).unwrap().is_empty());

    store.set_test_now(100);
    assert!(
        store
            .find_media_by_sha256(&digest, &open, &m("target"), 10)
            .unwrap()
            .is_empty()
    );
    let same_locked = store
        .find_media_by_sha256(&digest, &locked, &m("lck-target"), 10)
        .unwrap();
    assert_eq!(same_locked.len(), 1);
    assert_eq!(same_locked[0].message_id, m("lck"));
}

#[test]
fn delete_chat_removes_group_and_message_deletes_prune_community_comments() {
    let store = store();
    let gid = ChatId::new("g@g.us");
    store.upsert_chat(&chat("g@g.us", 100)).unwrap();
    store
        .upsert_group(&GroupInfo {
            id: gid.clone(),
            subject: "Team".into(),
            description: None,
            owner: None,
            created_at: None,
            participants: Vec::new(),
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
    let comment = |parent: &str, id: &str| CommentItem {
        id: m(id),
        chat_id: gid.clone(),
        parent_message_id: m(parent),
        sender_id: UserId::new("u"),
        sender_name: "Ana".into(),
        outgoing: false,
        timestamp: 50,
        text: "note".into(),
        ephemeral_expiration: 0,
        ephemeral_start: 0,
    };
    let mk = |id: &str, ts: i64| {
        let mut msg = text(id, ts, id);
        msg.chat_id = gid.clone();
        msg
    };
    let mut exp = mk("p-exp", 50);
    exp.ephemeral_expiration = 50;
    store
        .upsert_messages(&[mk("p-del", 10), mk("p-mark", 20), mk("p-clear", 30), exp, mk("p-keep", 100)])
        .unwrap();
    for p in ["p-del", "p-mark", "p-clear", "p-exp", "p-keep"] {
        store.upsert_community_comment(&comment(p, &format!("c-{p}"))).unwrap();
    }
    assert!(store.delete_message(&gid, &m("p-del")).unwrap().0);
    assert!(store.list_community_comments(&gid, &m("p-del")).unwrap().is_empty());
    assert!(store.mark_deleted(&gid, &m("p-mark")).unwrap());
    assert!(store.list_community_comments(&gid, &m("p-mark")).unwrap().is_empty());
    assert_eq!(store.clear_messages_before(&gid, 35, true).unwrap().0, 2);
    assert!(store.list_community_comments(&gid, &m("p-clear")).unwrap().is_empty());
    assert!(store.delete_expired_message(&gid, &m("p-exp"), &[], 100).unwrap().0);
    assert!(store.list_community_comments(&gid, &m("p-exp")).unwrap().is_empty());
    assert_eq!(store.list_community_comments(&gid, &m("p-keep")).unwrap().len(), 1);
    assert!(store.delete_chat(&gid).unwrap().0);
    assert!(store.get_group(&gid).unwrap().is_none());
}
