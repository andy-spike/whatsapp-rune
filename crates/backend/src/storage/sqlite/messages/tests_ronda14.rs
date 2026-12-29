use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::{Connection, params};
use whatsapp_rust::prelude::wa;
use whatsapp_rust::waproto::protobuf::{Message as ProtoMessage, MessageField};

use super::wipe_cutoffs::strip_quoted_message_from_raw_proto;
use crate::domain::*;
use crate::storage::sqlite::SqliteChatStore;
use crate::storage::sqlite::migrations::steps_v51::migrate_v50_to_v51;
use crate::storage::sqlite::test_support::*;
use crate::storage::{ChatStore, ChatStoreExtras};
use crate::whatsapp::test_support::MemStore;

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

fn expiring_msg(chat_id: &str, id: &str, ts: i64, exp: u32, start: i64) -> MessageItem {
    let mut item = text(id, ts, id);
    item.chat_id = ChatId::new(chat_id);
    item.ephemeral_expiration = exp;
    item.ephemeral_start = start;
    item
}

fn expiring_comment(
    chat_id: &str,
    parent: &str,
    id: &str,
    ts: i64,
    exp: u32,
    start: i64,
    body: &str,
) -> CommentItem {
    CommentItem {
        id: MessageId::new(id),
        chat_id: ChatId::new(chat_id),
        parent_message_id: MessageId::new(parent),
        sender_id: UserId::new("u1"),
        sender_name: "Ana".into(),
        outgoing: false,
        timestamp: ts,
        text: body.into(),
        ephemeral_expiration: exp,
        ephemeral_start: start,
    }
}

fn quote(target: &str, preview: &str, remote: Option<&str>, thumb: Option<&str>, from_me: bool) -> QuotedMessage {
    QuotedMessage {
        message_id: m(target),
        sender_name: if from_me { "You".into() } else { "Ana".into() },
        preview: preview.into(),
        thumbnail_path: thumb.map(PathBuf::from),
        remote_jid: remote.map(ChatId::new),
        from_me,
    }
}

#[test]
fn migrate_v50_to_v51_adds_tombstones_and_comment_expiry_idempotently() {
    let dir = temp_dir("wr-mig-v51");
    let fresh_path = dir.join("fresh.db");
    let old_path = dir.join("old.db");
    let _ = SqliteChatStore::open(&fresh_path).unwrap();
    {
        let old = SqliteChatStore::open(&old_path).unwrap();
        old.conn()
            .execute_batch(
                "DROP TABLE expired_message_tombstones;
                 DROP INDEX community_comments_expiry;
                 CREATE TABLE community_comments_v50 (
                     chat_id           TEXT NOT NULL,
                     parent_message_id TEXT NOT NULL,
                     id                TEXT NOT NULL,
                     sender_id         TEXT NOT NULL,
                     sender_name       TEXT NOT NULL,
                     outgoing          INTEGER NOT NULL DEFAULT 0,
                     timestamp         INTEGER NOT NULL,
                     text              TEXT NOT NULL,
                     PRIMARY KEY (chat_id, parent_message_id, id)
                 );
                 DROP TABLE community_comments;
                 ALTER TABLE community_comments_v50 RENAME TO community_comments;
                 CREATE INDEX community_comments_thread
                     ON community_comments (chat_id, parent_message_id, timestamp, id);
                 PRAGMA user_version = 50;",
            )
            .unwrap();
    }
    let reopened = SqliteChatStore::open(&old_path).unwrap();
    {
        let mut conn = reopened.conn();
        let version: u32 = conn
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .unwrap();
        assert_eq!(version, SCHEMA_VERSION);
        let tx = conn.transaction().unwrap();
        migrate_v50_to_v51(&tx).unwrap();
        tx.commit().unwrap();
    }
    drop(reopened);

    let snapshot = |path: &std::path::Path| -> (Vec<String>, Vec<String>, Vec<String>) {
        let conn = Connection::open(path).unwrap();
        let cols = |table: &str| -> Vec<String> {
            let mut stmt = conn.prepare(&format!("PRAGMA table_info({table})")).unwrap();
            stmt.query_map([], |r| {
                Ok(format!(
                    "{}|{}|{}|{:?}|{}",
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, i64>(3)?,
                    r.get::<_, Option<String>>(4)?,
                    r.get::<_, i64>(5)?
                ))
            })
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap()
        };
        let indexes: Vec<String> = conn
            .prepare(
                "SELECT name FROM sqlite_master
                 WHERE type = 'index' AND name IN ('expired_message_tombstones_at', 'community_comments_expiry')
                 ORDER BY name",
            )
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        (cols("expired_message_tombstones"), cols("community_comments"), indexes)
    };
    let (f_tomb, f_comm, f_idx) = snapshot(&fresh_path);
    let (m_tomb, m_comm, m_idx) = snapshot(&old_path);
    assert_eq!(f_tomb, m_tomb);
    assert_eq!(f_comm, m_comm);
    assert_eq!(f_idx, m_idx);
    assert_eq!(m_idx, vec!["community_comments_expiry", "expired_message_tombstones_at"]);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn expired_message_tombstones_lifecycle_merge_delete_wipe_and_backup() {
    let dir = temp_dir("wr-exp-tomb");
    let db = dir.join("app.db");
    let store = SqliteChatStore::open(&db).unwrap();
    let cid = ChatId::new("c1@s.whatsapp.net");
    store.upsert_chat(&chat(&cid.0, 100)).unwrap();

    let eph = expiring_msg(&cid.0, "e1", 100, 50, 0);
    store.upsert_message(&eph).unwrap();
    assert!(!store.is_message_expired(&cid, &m("e1"), 149).unwrap());
    assert!(store.is_message_expired(&cid, &m("e1"), 150).unwrap());

    assert!(store.delete_expired_message(&cid, &m("e1"), &[], 150).unwrap());
    assert!(store.get_message(&cid, &m("e1")).unwrap().is_none());
    assert!(store.is_message_expired(&cid, &m("e1"), 10).unwrap());

    store
        .conn()
        .execute(
            "INSERT INTO expired_message_tombstones (chat_id, message_id, expired_at)
             VALUES (?1, 'stale', ?2)",
            params![cid.as_str(), 1_000i64],
        )
        .unwrap();
    let eph2 = expiring_msg(&cid.0, "e2", 1_000_000, 10, 0);
    store.upsert_message(&eph2).unwrap();
    let later_now = 1_000 + 180 * 86_400 + 10;
    assert!(store.delete_expired_message(&cid, &m("e2"), &[], later_now).unwrap());
    assert!(!store.is_message_expired(&cid, &m("stale"), later_now).unwrap());
    assert!(store.is_message_expired(&cid, &m("e2"), later_now).unwrap());

    let backup = store
        .create_backup(DatabaseBackupKind::Manual, later_now)
        .unwrap()
        .unwrap();
    let copy = Connection::open(&backup.path).unwrap();
    let backup_count: i64 = copy
        .query_row("SELECT COUNT(*) FROM expired_message_tombstones", [], |r| r.get(0))
        .unwrap();
    assert_eq!(backup_count, 0);
    drop(copy);

    let lid = ChatId::new("200@lid");
    let pn = ChatId::new("15550000200@s.whatsapp.net");
    store.upsert_chat(&chat(&lid.0, 10)).unwrap();
    store.upsert_chat(&chat(&pn.0, 10)).unwrap();
    store.upsert_lid_pn(&lid.0, &pn.0).unwrap();
    let e_lid = expiring_msg(&lid.0, "shared", 100, 10, 0);
    let e_pn = expiring_msg(&pn.0, "shared", 100, 10, 0);
    store.upsert_messages(&[e_lid, e_pn]).unwrap();
    assert!(store.delete_expired_message(&lid, &m("shared"), &[], 300).unwrap());
    assert!(store.delete_expired_message(&pn, &m("shared"), &[], 200).unwrap());
    assert!(store.list_unmerged_lid_pairs().unwrap().contains(&(lid.0.clone(), pn.0.clone())));
    let _ = store.merge_chat_atomic(&lid, &pn).unwrap();
    assert!(!store.is_message_expired(&lid, &m("shared"), 300).unwrap());
    assert!(store.is_message_expired(&pn, &m("shared"), 300).unwrap());
    let merged_at: i64 = store
        .conn()
        .query_row(
            "SELECT expired_at FROM expired_message_tombstones WHERE chat_id = ?1 AND message_id = 'shared'",
            [pn.as_str()],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(merged_at, 300);

    assert!(store.delete_chat(&pn).unwrap());
    assert!(!store.is_message_expired(&pn, &m("shared"), 300).unwrap());

    assert!(store.is_message_expired(&cid, &m("e2"), later_now).unwrap());
    store.clear_account_data().unwrap();
    assert_eq!(store.test_count("expired_message_tombstones"), 0);
    assert!(!store.is_message_expired(&cid, &m("e2"), later_now).unwrap());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn has_deleted_message_tombstone_sqlite_and_memstore() {
    let sqlite = store();
    let mem = MemStore::from_default();
    for s in [&sqlite as &dyn ChatStore, &mem as &dyn ChatStore] {
        let cid = ChatId::new("c1@s.whatsapp.net");
        s.upsert_chat(&chat(&cid.0, 10)).unwrap();
        let mut msg = text("d1", 10, "delete me");
        msg.chat_id = cid.clone();
        s.upsert_message(&msg).unwrap();
        assert!(!s.has_deleted_message_tombstone(&cid, &m("d1")).unwrap());
        assert!(s.delete_message(&cid, &m("d1")).unwrap());
        assert!(s.has_deleted_message_tombstone(&cid, &m("d1")).unwrap());
        assert!(!s.has_deleted_message_tombstone(&cid, &m("missing")).unwrap());
    }
}

#[test]
fn expiring_community_comments_filter_next_expiry_delete_and_backup_scrub() {
    let dir = temp_dir("wr-exp-comm");
    let db = dir.join("app.db");
    let store = SqliteChatStore::open(&db).unwrap();
    let gid = ChatId::new("g@g.us");
    store.upsert_chat(&chat(&gid.0, 10)).unwrap();
    let mut p1 = text("p1", 10, "parent 1");
    p1.chat_id = gid.clone();
    let mut p2 = text("p2", 10, "parent 2");
    p2.chat_id = gid.clone();
    store.upsert_messages(&[p1, p2]).unwrap();

    let keep = expiring_comment(&gid.0, "p1", "c-keep", 100, 0, 0, "forever");
    let soon = expiring_comment(&gid.0, "p1", "c-soon", 100, 50, 0, "soon");
    let delayed = expiring_comment(&gid.0, "p2", "c-delayed", 100, 40, 200, "delayed");
    assert!(store.upsert_community_comment(&keep).unwrap());
    assert!(store.upsert_community_comment(&soon).unwrap());
    assert!(store.upsert_community_comment(&delayed).unwrap());

    let mut downgrade = soon.clone();
    downgrade.ephemeral_expiration = 0;
    downgrade.ephemeral_start = 999;
    assert!(!store.upsert_community_comment(&downgrade).unwrap());

    store.set_test_now(149);
    assert_eq!(store.next_expiration(149).unwrap(), Some(150));
    assert_eq!(store.list_community_comments(&gid, &m("p1")).unwrap().len(), 2);
    assert!(store.get_community_comment(&gid, &m("c-soon")).unwrap().is_some());
    assert_eq!(store.count_community_comments(&gid).unwrap(), vec![(m("p1"), 2), (m("p2"), 1)]);

    store.set_test_now(150);
    assert_eq!(store.next_expiration(150).unwrap(), Some(240));
    assert_eq!(store.list_community_comments(&gid, &m("p1")).unwrap(), vec![keep.clone()]);
    assert!(store.get_community_comment(&gid, &m("c-soon")).unwrap().is_none());
    assert_eq!(store.count_community_comments(&gid).unwrap(), vec![(m("p1"), 1), (m("p2"), 1)]);

    let backup = store.create_backup(DatabaseBackupKind::Manual, 150).unwrap().unwrap();
    let copy = Connection::open(&backup.path).unwrap();
    let remaining_ids: Vec<String> = copy
        .prepare("SELECT id FROM community_comments ORDER BY id")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    assert_eq!(remaining_ids, vec!["c-keep".to_owned()]);
    drop(copy);

    let mut soon2 = expiring_comment(&gid.0, "p1", "c-soon-2", 100, 50, 0, "soon 2");
    soon2.sender_id = UserId::new("u2");
    assert!(store.upsert_community_comment(&soon2).unwrap());
    let parents = store.delete_expired_community_comments(150).unwrap();
    assert_eq!(parents, vec![(gid.clone(), m("p1"))]);
    assert!(store.delete_expired_community_comments(150).unwrap().is_empty());
    assert_eq!(store.next_expiration(150).unwrap(), Some(240));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn view_once_open_and_scrub_collect_quoting_pairs_sqlite_and_memstore() {
    let sqlite = store();
    let mem = MemStore::from_default();
    for s in [&sqlite as &dyn ChatStore, &mem as &dyn ChatStore] {
        let c1 = ChatId::new("c1@s.whatsapp.net");
        let c2 = ChatId::new("c2@s.whatsapp.net");
        s.upsert_chat(&chat(&c1.0, 10)).unwrap();
        s.upsert_chat(&chat(&c2.0, 10)).unwrap();

        let mut vo_open = image("vo-open", "secret 1");
        vo_open.chat_id = c1.clone();
        vo_open.view_once = true;
        let mut vo_scrub = image("vo-scrub", "secret 2");
        vo_scrub.chat_id = c1.clone();
        vo_scrub.view_once = true;

        let mut q_open_same = text("q-open-same", 10, "r1");
        q_open_same.chat_id = c1.clone();
        q_open_same.reply_to = Some(quote("vo-open", "secret 1", None, Some("/t/1.jpg"), false));
        let mut q_open_cross = text("q-open-cross", 11, "r2");
        q_open_cross.chat_id = c2.clone();
        q_open_cross.reply_to = Some(quote("vo-open", "secret 1", Some(&c1.0), Some("/t/2.jpg"), false));
        let mut q_scrub_same = text("q-scrub-same", 12, "r3");
        q_scrub_same.chat_id = c1.clone();
        q_scrub_same.reply_to = Some(quote("vo-scrub", "secret 2", None, Some("/t/3.jpg"), true));

        s.upsert_messages(&[vo_open, vo_scrub, q_open_same, q_open_cross, q_scrub_same]).unwrap();

        let (opened, mut open_quotes) = s.mark_view_once_opened_collecting_quotes(&c1, &m("vo-open")).unwrap();
        assert!(opened);
        open_quotes.sort();
        let mut expected_open = vec![(c1.clone(), m("q-open-same")), (c2.clone(), m("q-open-cross"))];
        expected_open.sort();
        assert_eq!(open_quotes, expected_open);

        let (scrubbed, scrub_quotes) = s.scrub_view_once_media_collecting_quotes(&c1, &m("vo-scrub")).unwrap();
        assert!(scrubbed);
        assert_eq!(scrub_quotes, vec![(c1.clone(), m("q-scrub-same"))]);

        let same_reply = s.get_message(&c1, &m("q-open-same")).unwrap().unwrap().reply_to.unwrap();
        assert_eq!(same_reply.preview, "Photo");
        assert!(same_reply.thumbnail_path.is_none());
        let scrub_reply = s.get_message(&c1, &m("q-scrub-same")).unwrap().unwrap().reply_to.unwrap();
        assert_eq!(scrub_reply.preview, "Photo");
        assert!(scrub_reply.thumbnail_path.is_none());
        assert!(scrub_reply.from_me);
    }
}

#[test]
fn clear_quoted_message_strips_newsletter_admin_profile_message_v2() {
    let mut quoted = wa::Message::default();
    quoted.conversation = Some("secret quote".to_owned());
    let mut ctx = wa::ContextInfo::default();
    ctx.stanza_id = Some("q1".to_owned());
    ctx.quoted_message = MessageField::some(quoted);
    let mut ext = wa::message::ExtendedTextMessage::default();
    ext.text = Some("reply".to_owned());
    ext.context_info = MessageField::some(ctx);
    let mut inner = wa::Message::default();
    inner.extended_text_message = MessageField::some(ext);
    let mut fp = wa::message::FutureProofMessage::default();
    fp.message = MessageField::some(inner);
    let mut wrapped = wa::Message::default();
    wrapped.newsletter_admin_profile_message_v2 = MessageField::some(fp);

    let scrubbed = strip_quoted_message_from_raw_proto(&wrapped.encode_to_vec()).unwrap();
    let decoded = <wa::Message as ProtoMessage>::decode_from_slice(&scrubbed).unwrap();
    let inner = decoded
        .newsletter_admin_profile_message_v2
        .as_option()
        .unwrap()
        .message
        .as_option()
        .unwrap();
    let ctx = inner
        .extended_text_message
        .as_option()
        .unwrap()
        .context_info
        .as_option()
        .unwrap();
    assert!(!ctx.quoted_message.is_set());
}

#[test]
fn memstore_expiry_tombstones_and_expiring_comments_work() {
    let mem = MemStore::from_default();
    let cid = ChatId::new("g@g.us");
    mem.upsert_chat(&chat(&cid.0, 10)).unwrap();
    let now = mem.effective_now();
    let eph = expiring_msg(&cid.0, "e1", now - 200, 100, 0);
    mem.upsert_message(&eph).unwrap();
    assert!(mem.is_message_expired(&cid, &m("e1"), now).unwrap());
    assert!(mem.delete_expired_message(&cid, &m("e1"), &[], now).unwrap());
    assert!(mem.is_message_expired(&cid, &m("e1"), now).unwrap());

    let c_exp = expiring_comment(&cid.0, "p1", "c1", now - 100, 50, 0, "bye");
    let c_future = expiring_comment(&cid.0, "p1", "c2", now, 600, 0, "later");
    mem.upsert_community_comment(&c_exp).unwrap();
    mem.upsert_community_comment(&c_future).unwrap();
    assert_eq!(mem.next_expiration(now).unwrap(), Some(now + 600));
    assert_eq!(mem.list_community_comments(&cid, &m("p1")).unwrap(), vec![c_future]);
    assert_eq!(mem.delete_expired_community_comments(now).unwrap(), vec![(cid.clone(), m("p1"))]);
    assert!(mem.delete_chat(&cid).unwrap());
    assert!(!mem.is_message_expired(&cid, &m("e1"), now).unwrap());
}

#[test]
fn quoted_message_from_me_and_comment_expiry_serde_defaults() {
    let mut out = text("m1", 10, "hi");
    out.outgoing = true;
    assert!(QuotedMessage::from_message(&out, "You").from_me);
    out.outgoing = false;
    assert!(!QuotedMessage::from_message(&out, "Ana").from_me);

    let legacy_quote: QuotedMessage =
        serde_json::from_str(r#"{"message_id":"m1","sender_name":"Ana","preview":"hi"}"#).unwrap();
    assert!(!legacy_quote.from_me);

    let legacy_comment: CommentItem = serde_json::from_str(
        r#"{"id":"c1","chat_id":"g","parent_message_id":"p1","sender_id":"u1","sender_name":"Ana","outgoing":false,"timestamp":10,"text":"hi"}"#,
    )
    .unwrap();
    assert_eq!(legacy_comment.ephemeral_expiration, 0);
    assert_eq!(legacy_comment.ephemeral_start, 0);
}
