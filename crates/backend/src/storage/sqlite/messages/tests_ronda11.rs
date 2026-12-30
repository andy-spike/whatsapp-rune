use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::Connection;

use crate::domain::*;
use crate::storage::sqlite::backup;
use crate::storage::sqlite::migrations::steps_v48::migrate_v47_to_v48;
use crate::storage::sqlite::test_support::*;
use crate::storage::sqlite::SqliteChatStore;
use crate::storage::{
    ChatStore, IncomingScheduledEnvelope, PendingMutation, PendingMutationKind,
    PendingScheduledReveal, StagedHistoryKey, StagedHistoryMeta,
};

fn temp_dir(prefix: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "{prefix}-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn bad_location(id: &str, ts: i64, lat: f64, lon: f64) -> MessageItem {
    message(
        id,
        ts,
        MessageKind::Location {
            latitude: lat,
            longitude: lon,
            name: Some("Bad".into()),
            address: None,
            live: false,
            live_ended: false,
            live_updated_at: None,
            live_expires_at: None,
        },
    )
}

fn make_group(id: &str, owner: Option<&str>, members: Vec<(&str, bool, bool, Option<&str>)>) -> GroupInfo {
    GroupInfo {
        id: ChatId::new(id),
        subject: format!("Group {id}"),
        description: None,
        owner: owner.map(UserId::new),
        created_at: None,
        participants: members
            .into_iter()
            .map(|(uid, is_admin, is_super_admin, name)| GroupParticipant {
                id: UserId::new(uid),
                name: name.map(str::to_owned),
                is_admin,
                is_super_admin,
                wire: None,
                label: None,
            })
            .collect(),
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
    }
}

fn make_draft(text: &str, target: &str, preview: &str, remote: Option<&str>, thumb: Option<&str>) -> ChatDraft {
    ChatDraft {
        text: text.into(),
        reply: Some(QuotedMessage {
            message_id: m(target),
            sender_name: "Ana".into(),
            preview: preview.into(),
            thumbnail_path: thumb.map(PathBuf::from),
            remote_jid: remote.map(ChatId::new),
            from_me: false,
        }),
        mentions: Vec::new(),
        updated_at: 50,
    }
}

fn comment(chat_id: &str, parent: &str, id: &str, ts: i64, text: &str) -> CommentItem {
    CommentItem {
        id: MessageId::new(id),
        chat_id: ChatId::new(chat_id),
        parent_message_id: MessageId::new(parent),
        sender_id: UserId::new("u1"),
        sender_name: "Ana".into(),
        outgoing: false,
        timestamp: ts,
        text: text.into(),
        ephemeral_expiration: 0,
        ephemeral_start: 0,
    }
}

#[test]
fn opus_c1_write_paths_sanitize_non_finite_and_out_of_range_locations() {
    let store = store();
    let cid = c();
    store.upsert_chat(&chat("c", 10)).unwrap();

    store.upsert_message(&bad_location("nan", 1, f64::NAN, 0.0)).unwrap();
    store
        .upsert_messages(&[bad_location("inf", 2, f64::INFINITY, 1.0)])
        .unwrap();
    store
        .replace_message(&bad_location("ninf", 3, 1.0, f64::NEG_INFINITY))
        .unwrap();
    store
        .save_message_with_chat(&bad_location("oor", 4, 95.0, 0.0), None, &chat("c", 10))
        .unwrap();
    store
        .upsert_messages_with_raw(&[bad_location("raw", 5, 0.0, 190.0)], &[])
        .unwrap();
    store
        .commit_history_conversation_with_secrets(
            &cid,
            &[],
            &[bad_location("hist", 6, f64::NAN, f64::NAN)],
            &[],
            &[],
            &[],
        )
        .unwrap();

    let mut valid = text("upd", 7, "ok");
    valid.chat_id = cid.clone();
    store.upsert_message(&valid).unwrap();
    assert!(
        store
            .update_message_kind(
                &cid,
                &m("upd"),
                &bad_location("upd", 7, f64::NAN, 2.0).kind,
            )
            .unwrap()
    );

    let lid = ChatId::new("100@lid");
    let pn = ChatId::new("1555@s.whatsapp.net");
    store.upsert_chat(&chat(&lid.0, 10)).unwrap();
    store.upsert_chat(&chat(&pn.0, 10)).unwrap();
    let mut unavail = message("merge-loc", 8, MessageKind::Unavailable);
    unavail.chat_id = pn.clone();
    store.upsert_message(&unavail).unwrap();
    let mut from_loc = bad_location("merge-loc", 8, f64::NAN, 0.0);
    from_loc.chat_id = lid.clone();
    from_loc.kind = MessageKind::Text("seed".into());
    store.upsert_message(&from_loc).unwrap();
    store
        .conn()
        .execute(
            "UPDATE messages SET kind_json = '{\"Location\":{\"latitude\":null,\"longitude\":0.0}}' WHERE chat_id = ?1 AND id = 'merge-loc'",
            [&lid.0],
        )
        .unwrap();
    assert!(store.merge_chat_atomic(&lid, &pn).unwrap().is_some());

    for id in ["nan", "inf", "ninf", "oor", "raw", "hist", "upd"] {
        assert_eq!(
            store.get_message(&cid, &m(id)).unwrap().unwrap().kind,
            MessageKind::Unsupported,
            "id={id}"
        );
    }
    assert_eq!(
        store.get_message(&pn, &m("merge-loc")).unwrap().unwrap().kind,
        MessageKind::Unsupported
    );

    let good = bad_location("good", 9, 4.711, -74.0721);
    store.upsert_message(&good).unwrap();
    assert!(matches!(
        store.get_message(&cid, &m("good")).unwrap().unwrap().kind,
        MessageKind::Location { .. }
    ));
}

#[test]
fn opus_c1_tolerant_decode_handles_corrupt_location_without_failing_reads() {
    let store = store();
    let cid = c();
    let mut expiring = text("bad-exp", 10, "temp");
    expiring.ephemeral_expiration = 10;
    store.upsert_chat(&chat("c", 10)).unwrap();
    store.upsert_message(&expiring).unwrap();
    store
        .conn()
        .execute(
            "UPDATE messages SET kind_json = '{\"Location\":{\"latitude\":null,\"longitude\":null}}' WHERE chat_id = 'c' AND id = 'bad-exp'",
            [],
        )
        .unwrap();

    store.set_test_now(15);
    let msgs = store.list_messages(&cid, None, 10).unwrap();
    assert_eq!(msgs.len(), 1);
    assert_eq!(msgs[0].kind, MessageKind::Unsupported);

    store.set_test_now(50);
    assert!(store.get_chat(&cid).unwrap().is_some());
    assert!(store.list_chats(ChatFilter::All).unwrap().len() == 1);
    let expired = store.expired_messages(50, 10).unwrap();
    assert_eq!(expired.len(), 1);
    assert_eq!(expired[0].message.kind, MessageKind::Unsupported);

    store
        .conn()
        .execute(
            "UPDATE messages SET kind_json = '{not-json' WHERE chat_id = 'c' AND id = 'bad-exp'",
            [],
        )
        .unwrap();
    let expired = store.expired_messages(50, 10).unwrap();
    assert_eq!(expired[0].message.kind, MessageKind::Unsupported);
}

#[test]
fn opus_c1_migrate_v47_to_v48_repairs_bad_kinds_and_redacts_draft_replies() {
    let dir = temp_dir("wr-r11-v48");
    let db = dir.join("app.db");
    let c1 = ChatId::new("c1");
    let c2 = ChatId::new("c2");
    let c3 = ChatId::new("c3");
    {
        let store = SqliteChatStore::open(&db).unwrap();
        store.upsert_chat(&chat("c1", 20)).unwrap();
        store.upsert_chat(&chat("c2", 20)).unwrap();
        store.upsert_chat(&chat("c3", 20)).unwrap();
        let mut loc_null = text("loc-null", 20, "badloc");
        loc_null.chat_id = c1.clone();
        let mut loc_oor = text("loc-oor", 15, "badloc2");
        loc_oor.chat_id = c1.clone();
        let mut loc_ok = bad_location("loc-ok", 10, 4.711, -74.0721);
        loc_ok.chat_id = c1.clone();
        let mut bad_json = text("bad-json", 12, "corrupt");
        bad_json.chat_id = c1.clone();
        let mut del_target = text("del-t", 5, "deleted-secret");
        del_target.chat_id = c2.clone();
        del_target.deleted = true;
        let mut vo_target = image("vo-t", "vo-secret");
        vo_target.chat_id = c2.clone();
        vo_target.view_once = true;
        let mut ok_target = text("ok-t", 6, "keep-preview");
        ok_target.chat_id = c2.clone();
        store
            .upsert_messages(&[loc_null, loc_oor, loc_ok, bad_json, del_target, vo_target, ok_target])
            .unwrap();
        store
            .save_draft(&c2, &make_draft("d1", "del-t", "deleted-secret", None, Some("/t/1.jpg")))
            .unwrap();
        store
            .save_draft(&c3, &make_draft("d2", "vo-t", "vo-secret", Some("c2"), Some("/t/2.jpg")))
            .unwrap();
        store
            .save_draft(&c1, &make_draft("d3", "ok-t", "keep-preview", Some("c2"), Some("/t/3.jpg")))
            .unwrap();
        let conn = store.conn();
        conn.execute(
            "UPDATE messages SET kind_json = '{\"Location\":{\"latitude\":null,\"longitude\":0}}',
                 media_local_path = '/m/bad.jpg', media_thumbnail_path = '/m/bad.thumb', media_status_json = '\"Ready\"'
             WHERE chat_id = 'c1' AND id = 'loc-null'",
            [],
        )
        .unwrap();
        conn.execute(
            "UPDATE messages SET kind_json = '{\"Location\":{\"latitude\":120.0,\"longitude\":0.0}}'
             WHERE chat_id = 'c1' AND id = 'loc-oor'",
            [],
        )
        .unwrap();
        conn.execute(
            "UPDATE messages SET kind_json = '{broken'
             WHERE chat_id = 'c1' AND id = 'bad-json'",
            [],
        )
        .unwrap();
        conn.pragma_update(None, "user_version", 47u32).unwrap();
    }

    let reopened = SqliteChatStore::open(&db).unwrap();
    let version: u32 = reopened
        .conn()
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .unwrap();
    assert_eq!(version, SCHEMA_VERSION);
    for id in ["loc-null", "loc-oor", "bad-json"] {
        let row: (String, Option<String>, Option<String>, Option<String>) = reopened
            .read_conn()
            .query_row(
                "SELECT kind_json, media_local_path, media_thumbnail_path, media_status_json
                 FROM messages WHERE chat_id = 'c1' AND id = ?1",
                [id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .unwrap();
        assert_eq!(row, ("\"Unsupported\"".into(), None, None, None), "id={id}");
    }
    assert!(matches!(
        reopened.get_message(&c1, &m("loc-ok")).unwrap().unwrap().kind,
        MessageKind::Location { .. }
    ));
    let c1_chat = reopened.get_chat(&c1).unwrap().unwrap();
    assert_eq!(c1_chat.last_message_preview, UNSUPPORTED_TEXT);

    let d1 = reopened.get_draft(&c2).unwrap().unwrap().reply.unwrap();
    assert_eq!(d1.preview, "This message was deleted");
    assert_eq!(d1.thumbnail_path, None);
    let d2 = reopened.get_draft(&c3).unwrap().unwrap().reply.unwrap();
    assert_eq!(d2.preview, "Photo");
    assert_eq!(d2.thumbnail_path, None);
    let d3 = reopened.get_draft(&c1).unwrap().unwrap().reply.unwrap();
    assert_eq!(d3.preview, "keep-preview");
    assert_eq!(d3.thumbnail_path, Some(PathBuf::from("/t/3.jpg")));

    {
        let mut conn = reopened.conn();
        let tx = conn.transaction().unwrap();
        migrate_v47_to_v48(&tx).unwrap();
        tx.commit().unwrap();
    }
    assert_eq!(
        reopened.get_draft(&c2).unwrap().unwrap().reply.unwrap().preview,
        "This message was deleted"
    );

    let mut minimal = Connection::open_in_memory().unwrap();
    minimal
        .execute_batch(
            "CREATE TABLE messages (chat_id TEXT NOT NULL, id TEXT NOT NULL, kind_json TEXT NOT NULL);
             INSERT INTO messages VALUES ('c', 'm1', '{\"Location\":{\"latitude\":null,\"longitude\":null}}');",
        )
        .unwrap();
    let tx = minimal.transaction().unwrap();
    migrate_v47_to_v48(&tx).unwrap();
    tx.commit().unwrap();
    let fixed: String = minimal
        .query_row("SELECT kind_json FROM messages WHERE id = 'm1'", [], |r| r.get(0))
        .unwrap();
    assert_eq!(fixed, "\"Unsupported\"");

    drop(reopened);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn neon_h1_expiry_delete_view_once_and_backup_redact_messages_and_drafts() {
    let dir = temp_dir("wr-r11-h1");
    let db = dir.join("app.db");
    let store = SqliteChatStore::open(&db).unwrap();
    let c1 = ChatId::new("c1");
    let c2 = ChatId::new("c2");
    let c3 = ChatId::new("c3");
    for id in ["c1", "c2", "c3"] {
        store.upsert_chat(&chat(id, 30)).unwrap();
    }

    let mut eph = text("e1", 10, "secret-eph");
    eph.chat_id = c1.clone();
    eph.ephemeral_expiration = 50;
    let mut r_same = text("r-same", 20, "reply same");
    r_same.chat_id = c1.clone();
    r_same.reply_to = make_draft("", "e1", "secret-eph", None, Some("/t/e1.jpg")).reply;
    let mut r_cross = text("r-cross", 21, "reply cross");
    r_cross.chat_id = c2.clone();
    r_cross.reply_to = make_draft("", "e1", "secret-eph", Some("c1"), Some("/t/e2.jpg")).reply;
    let mut r_other = text("r-other", 22, "reply other");
    r_other.chat_id = c2.clone();
    r_other.reply_to = make_draft("", "keep", "untouched", None, Some("/t/keep.jpg")).reply;
    store.upsert_messages(&[eph, r_same, r_cross, r_other]).unwrap();
    store
        .save_draft(&c1, &make_draft("d1", "e1", "secret-eph", None, Some("/t/de1.jpg")))
        .unwrap();
    store
        .save_draft(&c2, &make_draft("d2", "e1", "secret-eph", Some("c1"), Some("/t/de2.jpg")))
        .unwrap();

    let (not_exp, none_redacted) = store
        .delete_expired_message_collecting_quotes(&c1, &m("e1"), &[], 59)
        .unwrap();
    assert!(!not_exp);
    assert!(none_redacted.is_empty());

    let (deleted, mut redacted) = store
        .delete_expired_message_collecting_quotes(&c1, &m("e1"), &[], 60)
        .unwrap();
    assert!(deleted);
    redacted.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    assert_eq!(redacted, vec![(c1.clone(), m("r-same")), (c2.clone(), m("r-cross"))]);
    for (cid, mid) in [(c1.clone(), "r-same"), (c2.clone(), "r-cross")] {
        let q = store.get_message(&cid, &m(mid)).unwrap().unwrap().reply_to.unwrap();
        assert_eq!(q.preview, "Disappearing message");
        assert_eq!(q.thumbnail_path, None);
    }
    assert_eq!(
        store.get_message(&c2, &m("r-other")).unwrap().unwrap().reply_to.unwrap().preview,
        "untouched"
    );
    for cid in [&c1, &c2] {
        let q = store.get_draft(cid).unwrap().unwrap().reply.unwrap();
        assert_eq!(q.preview, "Disappearing message");
        assert_eq!(q.thumbnail_path, None);
    }

    let mut del_msg = text("del1", 30, "secret-del");
    del_msg.chat_id = c1.clone();
    let mut del_reply = text("r-del", 31, "reply del");
    del_reply.chat_id = c3.clone();
    del_reply.reply_to = make_draft("", "del1", "secret-del", Some("c1"), Some("/t/del.jpg")).reply;
    store.upsert_messages(&[del_msg, del_reply]).unwrap();
    store
        .save_draft(&c3, &make_draft("d3", "del1", "secret-del", Some("c1"), Some("/t/ddel.jpg")))
        .unwrap();
    assert!(store.mark_deleted(&c1, &m("del1")).unwrap());
    assert!(store.scrub_deleted_message(&c1, &m("del1")).unwrap());
    let rq = store.get_message(&c3, &m("r-del")).unwrap().unwrap().reply_to.unwrap();
    assert_eq!(rq.preview, "This message was deleted");
    assert_eq!(rq.thumbnail_path, None);
    let dq = store.get_draft(&c3).unwrap().unwrap().reply.unwrap();
    assert_eq!(dq.preview, "This message was deleted");
    assert_eq!(dq.thumbnail_path, None);

    let mut vo = image("vo1", "secret-vo");
    vo.chat_id = c1.clone();
    vo.view_once = true;
    store.upsert_message(&vo).unwrap();
    store
        .save_draft(&c1, &make_draft("dvo", "vo1", "secret-vo", None, Some("/t/dvo.jpg")))
        .unwrap();
    assert!(store.scrub_view_once_media(&c1, &m("vo1")).unwrap());
    let dvo = store.get_draft(&c1).unwrap().unwrap().reply.unwrap();
    assert_eq!(dvo.preview, "Photo");
    assert_eq!(dvo.thumbnail_path, None);

    let mut b_del = text("b-del", 40, "backup-deleted-secret");
    b_del.chat_id = c2.clone();
    b_del.deleted = true;
    let mut b_reply = text("b-rep", 41, "rep");
    b_reply.chat_id = c2.clone();
    b_reply.reply_to = make_draft("", "b-del", "backup-deleted-secret", None, Some("/t/bd.jpg")).reply;
    store.upsert_messages(&[b_del, b_reply]).unwrap();
    store
        .conn()
        .execute(
            "UPDATE messages SET kind_json = '{\"Text\":\"\"}' WHERE chat_id = 'c2' AND id = 'b-del'",
            [],
        )
        .unwrap();
    store
        .save_draft(&c2, &make_draft("dbd", "b-del", "backup-deleted-secret", None, Some("/t/dbd.jpg")))
        .unwrap();
    let backup_info = store.create_backup(DatabaseBackupKind::Manual, 500).unwrap().unwrap();
    let copy = Connection::open(&backup_info.path).unwrap();
    let msg_q: QuotedMessage = serde_json::from_str(
        &copy
            .query_row("SELECT reply_json FROM messages WHERE chat_id = 'c2' AND id = 'b-rep'", [], |r| {
                r.get::<_, String>(0)
            })
            .unwrap(),
    )
    .unwrap();
    assert_eq!(msg_q.preview, "This message was deleted");
    assert_eq!(msg_q.thumbnail_path, None);
    let draft_q: QuotedMessage = serde_json::from_str(
        &copy
            .query_row("SELECT reply_json FROM drafts WHERE chat_id = 'c2'", [], |r| {
                r.get::<_, String>(0)
            })
            .unwrap(),
    )
    .unwrap();
    assert_eq!(draft_q.preview, "This message was deleted");
    assert_eq!(draft_q.thumbnail_path, None);
    drop(copy);
    let raw = String::from_utf8_lossy(&std::fs::read(&backup_info.path).unwrap()).into_owned();
    assert!(!raw.contains("backup-deleted-secret"));
    assert!(!raw.contains("/t/bd.jpg"));
    assert!(!raw.contains("/t/dbd.jpg"));
    drop(store);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn neon_h2_migration_backup_clears_all_transient_tables() {
    let dir = temp_dir("wr-r11-h2");
    let db = dir.join("app.db");
    let c1 = ChatId::new("c1");
    {
        let store = SqliteChatStore::open(&db).unwrap();
        store.upsert_chat(&chat("c1", 10)).unwrap();
        store.upsert_message(&text("m1", 10, "hi")).unwrap();
        let mut st = status_item(
            "st1",
            "u@s.whatsapp.net",
            10,
            StatusContent::Text {
                text: "st".into(),
                background_argb: 1,
                font: 0,
            },
        );
        st.outgoing = true;
        store.upsert_status(&st, Some(b"raw")).unwrap();
        store.set_status_muted(&UserId::new("u2@s.whatsapp.net"), true).unwrap();
        store.record_status_viewer(&m("st1"), &UserId::new("u3@s.whatsapp.net"), 12).unwrap();
        store
            .stage_history_chunk(
                &StagedHistoryKey {
                    chat: "c1".into(),
                    sender: "u".into(),
                    id: "ch1".into(),
                },
                &StagedHistoryMeta::default(),
                b"x",
                10,
            )
            .unwrap();
        store
            .save_incoming_scheduled_envelope(&IncomingScheduledEnvelope {
                reveal_key_id: "rk1".into(),
                chat_id: c1.clone(),
                message_id: m("sm1"),
                sender_id: UserId::new("u"),
                sender_name: "Ana".into(),
                wire_sender: None,
                outgoing: false,
                timestamp: 10,
                scheduled_at: 20,
                raw_proto: vec![1],
                created_at: 10,
                ephemeral_expiration: 0,
            })
            .unwrap();
        store
            .save_pending_scheduled_reveal(&PendingScheduledReveal {
                reveal_key_id: "rk2".into(),
                chat_id: Some(c1.clone()),
                reveal_key: vec![2],
                scheduled_at: Some(25),
                created_at: 10,
            })
            .unwrap();
        store
            .save_pending_mutation(&PendingMutation {
                chat_id: c1.clone(),
                target_id: m("m1"),
                author_id: UserId::new("u"),
                from_me: false,
                timestamp: 10,
                kind: PendingMutationKind::ReadSelf,
            })
            .unwrap();
        store.conn().pragma_update(None, "user_version", SCHEMA_VERSION - 1).unwrap();
    }
    let reopened = SqliteChatStore::open(&db).unwrap();
    let mig_path = db.with_file_name(format!("app.db.backup-v{}", SCHEMA_VERSION - 1));
    let copy = Connection::open(&mig_path).unwrap();
    for table in [
        "status_items",
        "status_mutes",
        "status_viewers",
        "history_sync_staging",
        "incoming_scheduled_envelopes",
        "pending_scheduled_reveals",
        "pending_mutations",
    ] {
        let count: i64 = copy
            .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get(0))
            .unwrap();
        assert_eq!(count, 0, "migration backup kept rows in {table}");
    }
    drop(copy);
    drop(reopened);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn opus_m1_community_comment_get_delete_tombstone_and_memstore_parity() {
    let store = store();
    let cid = ChatId::new("comm@g.us");
    let c1 = comment("comm@g.us", "p1", "cm1", 100, "hello");
    assert!(store.upsert_community_comment(&c1).unwrap());
    assert_eq!(store.get_community_comment(&cid, &m("cm1")).unwrap(), Some(c1.clone()));
    assert_eq!(store.get_community_comment(&cid, &m("missing")).unwrap(), None);

    assert_eq!(store.delete_community_comment(&cid, &m("cm1"), 200).unwrap(), Some(m("p1")));
    assert_eq!(store.get_community_comment(&cid, &m("cm1")).unwrap(), None);
    assert!(store.is_message_deleted_tombstone(&cid, &m("cm1")).unwrap());
    assert!(!store.upsert_community_comment(&c1).unwrap());

    assert_eq!(store.delete_community_comment(&cid, &m("early"), 210).unwrap(), None);
    assert!(store.is_message_deleted_tombstone(&cid, &m("early")).unwrap());
    let late = comment("comm@g.us", "p1", "early", 205, "late");
    assert!(!store.upsert_community_comment(&late).unwrap());

    let mem = crate::whatsapp::test_support::MemStore::from_default();
    assert!(mem.upsert_community_comment(&c1).unwrap());
    assert_eq!(mem.get_community_comment(&cid, &m("cm1")).unwrap(), Some(c1.clone()));
    assert_eq!(mem.delete_community_comment(&cid, &m("cm1"), 200).unwrap(), Some(m("p1")));
    assert!(!mem.upsert_community_comment(&c1).unwrap());
}

#[test]
fn opus_l1_list_statuses_unpruned_filters_without_deleting() {
    let store = store();
    let expired = status_item(
        "old",
        "a@s.whatsapp.net",
        100,
        StatusContent::Text {
            text: "old".into(),
            background_argb: 1,
            font: 0,
        },
    );
    let fresh = status_item(
        "new",
        "b@s.whatsapp.net",
        500,
        StatusContent::Text {
            text: "new".into(),
            background_argb: 1,
            font: 0,
        },
    );
    store.upsert_status(&expired, None).unwrap();
    store.upsert_status(&fresh, None).unwrap();

    let listed = store.list_statuses_unpruned(300).unwrap();
    assert_eq!(listed.iter().map(|s| s.id.as_str()).collect::<Vec<_>>(), vec!["new"]);
    assert!(store.get_status(&m("old")).unwrap().is_some());
    assert_eq!(store.test_count("status_items"), 2);

    let mem = crate::whatsapp::test_support::MemStore::from_default();
    mem.upsert_status(&expired, None).unwrap();
    mem.upsert_status(&fresh, None).unwrap();
    assert_eq!(
        mem.list_statuses_unpruned(300)
            .unwrap()
            .iter()
            .map(|s| s.id.as_str())
            .collect::<Vec<_>>(),
        vec!["new"]
    );
    assert_eq!(mem.list_statuses_unpruned(0).unwrap().len(), 2);
}

#[test]
fn opus_l3_merge_respects_target_tombstones_and_cutoffs_and_queues_files() {
    let store = store();
    let lid = ChatId::new("111@lid");
    let pn = ChatId::new("15550000111@s.whatsapp.net");
    store.upsert_chat(&chat(&lid.0, 100)).unwrap();
    store.upsert_chat(&chat(&pn.0, 100)).unwrap();

    let mut tomb_target = text("tomb", 90, "delete me");
    tomb_target.chat_id = pn.clone();
    store.upsert_message(&tomb_target).unwrap();
    assert!(store.delete_message(&pn, &m("tomb")).unwrap());
    store.set_chat_cleared_before(&pn, 50).unwrap();

    let mut src_tomb = image("tomb", "replayed");
    src_tomb.chat_id = lid.clone();
    src_tomb.timestamp = 90;
    src_tomb.kind.media_mut().unwrap().local_path = Some("/cache/tomb.jpg".into());
    src_tomb.reactions = vec![reaction("u1", "👍")];

    let mut src_cut = image("old", "before cutoff");
    src_cut.chat_id = lid.clone();
    src_cut.timestamp = 50;
    src_cut.kind.media_mut().unwrap().local_path = Some("/cache/old.jpg".into());
    src_cut.reactions = vec![reaction("u2", "🔥")];

    let mut src_keep = image("keep", "after cutoff");
    src_keep.chat_id = lid.clone();
    src_keep.timestamp = 51;
    src_keep.kind.media_mut().unwrap().local_path = Some("/cache/keep.jpg".into());

    let mut src_zero = text("zero", 0, "no timestamp");
    src_zero.chat_id = lid.clone();

    store
        .upsert_messages(&[src_tomb, src_cut, src_keep, src_zero])
        .unwrap();
    store.set_message_label(&lid, &m("old"), "work", true).unwrap();
    store
        .record_message_receipt(&lid, &m("tomb"), &UserId::new("u1"), ReceiptState::Read, false, 91)
        .unwrap();

    assert!(store.merge_chat_atomic(&lid, &pn).unwrap().is_some());
    assert!(store.get_message(&pn, &m("tomb")).unwrap().is_none());
    assert!(store.get_message(&pn, &m("old")).unwrap().is_none());
    assert!(store.get_message(&pn, &m("keep")).unwrap().is_some());
    assert!(store.get_message(&pn, &m("zero")).unwrap().is_some());
    assert!(store.is_message_deleted_tombstone(&pn, &m("tomb")).unwrap());

    let queued: Vec<PathBuf> = store
        .pending_file_deletes()
        .unwrap()
        .into_iter()
        .map(|entry| entry.path)
        .collect();
    assert!(queued.contains(&PathBuf::from("/cache/tomb.jpg")));
    assert!(queued.contains(&PathBuf::from("/cache/old.jpg")));
    assert!(!queued.contains(&PathBuf::from("/cache/keep.jpg")));
}

#[test]
fn neon_l1_merge_remaps_group_lid_and_common_groups_match_aliases() {
    let store = store();
    let lid = ChatId::new("222@lid");
    let pn = ChatId::new("15550000222@s.whatsapp.net");
    store.upsert_chat(&chat(&lid.0, 10)).unwrap();
    store.upsert_chat(&chat(&pn.0, 10)).unwrap();
    store.upsert_lid_pn(&lid.0, &pn.0).unwrap();

    store
        .upsert_group(&make_group(
            "g-dedup@g.us",
            Some(&lid.0),
            vec![
                (&pn.0, false, false, None),
                (&lid.0, true, true, Some("Ana")),
                ("other@s.whatsapp.net", false, false, None),
            ],
        ))
        .unwrap();
    store
        .upsert_group(&make_group(
            "g-lid-only@g.us",
            None,
            vec![(&lid.0, false, false, None)],
        ))
        .unwrap();

    assert_eq!(store.list_common_groups(&UserId::new(&pn.0)).unwrap().len(), 2);
    assert_eq!(store.list_common_groups(&UserId::new(&lid.0)).unwrap().len(), 2);

    assert!(store.merge_chat_atomic(&lid, &pn).unwrap().is_some());
    let dedup = store.get_group(&ChatId::new("g-dedup@g.us")).unwrap().unwrap();
    assert_eq!(dedup.owner, Some(UserId::new(&pn.0)));
    assert_eq!(dedup.participants.len(), 2);
    let ana = dedup.participants.iter().find(|p| p.id.0 == pn.0).unwrap();
    assert!(ana.is_admin);
    assert!(ana.is_super_admin);
    assert_eq!(ana.name.as_deref(), Some("Ana"));

    let only = store.get_group(&ChatId::new("g-lid-only@g.us")).unwrap().unwrap();
    assert_eq!(only.participants.len(), 1);
    assert_eq!(only.participants[0].id.0, pn.0);
}

#[test]
fn neon_l4_open_and_restore_create_private_parent_directories() {
    let dir = temp_dir("wr-r11-l4");
    let nested_open = dir.join("open-parent");
    let open_db = nested_open.join("app.db");
    let store = SqliteChatStore::open(&open_db).unwrap();
    store.upsert_chat(&chat("c1", 10)).unwrap();
    let info = store.create_backup(DatabaseBackupKind::Manual, 100).unwrap().unwrap();
    assert_eq!(std::fs::metadata(&nested_open).unwrap().permissions().mode() & 0o777, 0o700);
    drop(store);

    let nested_restore = dir.join("restore-parent");
    let restore_db = nested_restore.join("app.db");
    backup::restore_backup(&restore_db, &info.path, 200).unwrap();
    assert_eq!(std::fs::metadata(&nested_restore).unwrap().permissions().mode() & 0o777, 0o700);
    let _ = std::fs::remove_dir_all(&dir);
}
