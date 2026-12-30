use std::fs;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::Connection;
use whatsapp_rust::prelude::wa;
use whatsapp_rust::waproto::protobuf::{Message as ProtoMessage, MessageField};

use crate::domain::*;
use crate::storage::sqlite::migrations::steps_v52::migrate_v51_to_v52;
use crate::storage::sqlite::test_support::*;
use crate::storage::sqlite::{SqliteChatStore, backup};
use crate::storage::{ChatStore, DatabaseBackupKind, IncomingScheduledEnvelope};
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
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn msg(chat_id: &str, id: &str, ts: i64, body: &str) -> MessageItem {
    let mut item = text(id, ts, body);
    item.chat_id = ChatId::new(chat_id);
    item
}

fn make_quote(target: &str, preview: &str, remote: Option<&str>, thumb: Option<&str>) -> QuotedMessage {
    QuotedMessage {
        message_id: m(target),
        sender_name: "Ana".into(),
        preview: preview.into(),
        thumbnail_path: thumb.map(PathBuf::from),
        remote_jid: remote.map(ChatId::new),
        from_me: false,
    }
}

fn make_draft(body: &str, reply: Option<QuotedMessage>, updated_at: i64) -> ChatDraft {
    ChatDraft {
        text: body.into(),
        reply,
        mentions: Vec::new(),
        updated_at,
    }
}

fn reply_proto(body: &str, quoted_text: &str) -> wa::Message {
    let mut quoted = wa::Message::default();
    quoted.conversation = Some(quoted_text.into());
    let mut ctx = wa::ContextInfo::default();
    ctx.quoted_message = MessageField::some(quoted);
    let mut ext = wa::message::ExtendedTextMessage::default();
    ext.text = Some(body.into());
    ext.context_info = MessageField::some(ctx);
    let mut msg = wa::Message::default();
    msg.extended_text_message = MessageField::some(ext);
    msg
}

fn decode_reply_text_and_quote(bytes: &[u8]) -> (String, bool) {
    let decoded = <wa::Message as ProtoMessage>::decode_from_slice(bytes).unwrap();
    let ext = decoded.extended_text_message.as_option().unwrap();
    let has_quote = ext
        .context_info
        .as_option()
        .is_some_and(|ctx| ctx.quoted_message.is_set());
    (ext.text.clone().unwrap_or_default(), has_quote)
}

#[test]
fn v51_to_v52_migrates_idempotently_and_round_trips_scheduled_ephemeral_expiration() {
    let dir = temp_dir("wr-r16-v52");
    let db = dir.join("app.db");
    let lid = ChatId::new("1001@lid");
    let pn = ChatId::new("15550001001@s.whatsapp.net");
    {
        let s = SqliteChatStore::open(&db).unwrap();
        let conn = s.conn();
        conn.execute_batch(
            "ALTER TABLE scheduled_messages DROP COLUMN ephemeral_expiration;
             ALTER TABLE incoming_scheduled_envelopes DROP COLUMN ephemeral_expiration;
             INSERT INTO scheduled_messages
                 (id, chat_id, preview, send_at, reveal_key_id, reveal_key, created_at, state)
             VALUES ('old-s', 'c1', 'legacy', 500, 'old-rk', X'0102', 100, 'scheduled');
             INSERT INTO incoming_scheduled_envelopes
                 (reveal_key_id, chat_id, message_id, sender_id, sender_name, wire_sender,
                  outgoing, timestamp, scheduled_at, raw_proto, created_at)
             VALUES ('old-erk', 'c1', 'old-em', 'u1', 'Ana', NULL, 0, 100, 500, X'0304', 101);
             PRAGMA user_version = 51;",
        )
        .unwrap();
    }

    let reopened = SqliteChatStore::open(&db).unwrap();
    let version: u32 = reopened
        .conn()
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .unwrap();
    assert_eq!(version, SCHEMA_VERSION);
    assert_eq!(SCHEMA_VERSION, 52);
    assert_eq!(
        reopened
            .get_scheduled_message(&m("old-s"))
            .unwrap()
            .unwrap()
            .ephemeral_expiration,
        0
    );
    assert_eq!(
        reopened
            .get_incoming_scheduled_envelope_for_chat(&ChatId::new("c1"), "old-erk")
            .unwrap()
            .unwrap()
            .ephemeral_expiration,
        0
    );

    {
        let mut conn = reopened.conn();
        let tx = conn.transaction().unwrap();
        migrate_v51_to_v52(&tx).unwrap();
        tx.commit().unwrap();
    }

    let sched = ScheduledMessageItem {
        id: m("eph-s"),
        chat_id: lid.clone(),
        preview: "later".into(),
        send_at: 999,
        reveal_key_id: "rk-eph".into(),
        reveal_key: vec![7; 32],
        created_at: 100,
        state: ScheduledState::Scheduled,
        ephemeral_expiration: 86_400,
    };
    let env = IncomingScheduledEnvelope {
        reveal_key_id: "erk-eph".into(),
        chat_id: lid.clone(),
        message_id: m("em-eph"),
        sender_id: UserId::new(lid.as_str()),
        sender_name: "Ana".into(),
        wire_sender: None,
        outgoing: false,
        timestamp: 100,
        scheduled_at: 999,
        raw_proto: vec![9, 8],
        created_at: 101,
        ephemeral_expiration: 604_800,
    };

    reopened.upsert_chat(&chat(&lid.0, 10)).unwrap();
    reopened.upsert_chat(&chat(&pn.0, 20)).unwrap();
    reopened.save_scheduled_message(&sched).unwrap();
    reopened.save_incoming_scheduled_envelope(&env).unwrap();
    assert_eq!(reopened.get_scheduled_message(&m("eph-s")).unwrap(), Some(sched.clone()));
    assert_eq!(
        reopened
            .get_incoming_scheduled_envelope_for_chat(&lid, "erk-eph")
            .unwrap(),
        Some(env.clone())
    );
    assert!(reopened.merge_chat_atomic(&lid, &pn).unwrap().is_some());
    assert_eq!(
        reopened
            .get_scheduled_message(&m("eph-s"))
            .unwrap()
            .unwrap()
            .ephemeral_expiration,
        86_400
    );
    assert_eq!(
        reopened
            .get_incoming_scheduled_envelope_for_chat(&pn, "erk-eph")
            .unwrap()
            .unwrap()
            .ephemeral_expiration,
        604_800
    );

    let mem = MemStore::from_default();
    mem.save_scheduled_message(&sched).unwrap();
    mem.save_incoming_scheduled_envelope(&env).unwrap();
    assert_eq!(mem.get_scheduled_message(&m("eph-s")).unwrap(), Some(sched));
    let mut updated_env = env;
    updated_env.ephemeral_expiration = 7_776_000;
    mem.save_incoming_scheduled_envelope(&updated_env).unwrap();
    assert_eq!(
        mem.get_incoming_scheduled_envelope_for_chat(&lid, "erk-eph")
            .unwrap()
            .unwrap()
            .ephemeral_expiration,
        7_776_000
    );
    let _ = fs::remove_dir_all(&dir);
}

fn assert_h1_local_deletes_on(store: &dyn ChatStore) {
    let c1 = ChatId::new("h1-c1@s.whatsapp.net");
    let c2 = ChatId::new("h1-c2@s.whatsapp.net");
    let c3 = ChatId::new("h1-c3@s.whatsapp.net");
    for cid in [&c1, &c2, &c3] {
        store.upsert_chat(&chat(&cid.0, 50)).unwrap();
    }

    let v1 = msg(&c1.0, "v1", 10, "secret-del-one");
    let mut q_same = msg(&c1.0, "q-same", 20, "reply same");
    q_same.reply_to = Some(make_quote("v1", "secret-del-one", None, Some("/t/1.jpg")));
    let mut q_cross = msg(&c2.0, "q-cross", 21, "reply cross");
    q_cross.reply_to = Some(make_quote("v1", "secret-del-one", Some(&c1.0), Some("/t/2.jpg")));
    let mut q_unrelated = msg(&c2.0, "q-unrel", 22, "keep quote");
    q_unrelated.reply_to = Some(make_quote("c3-m", "safe-quote", Some(&c3.0), None));

    let v_clear = msg(&c1.0, "v-clear", 30, "secret-clear-victim");
    let mut v_clear_child = msg(&c1.0, "v-clear-child", 35, "also deleted");
    v_clear_child.reply_to = Some(make_quote("v-clear", "secret-clear-victim", None, None));
    let mut q_starred = msg(&c1.0, "q-star", 40, "starred survivor");
    q_starred.starred = true;
    q_starred.reply_to = Some(make_quote("v-clear", "secret-clear-victim", None, Some("/t/3.jpg")));
    let mut q_cross_clear = msg(&c2.0, "q-cross-clear", 41, "cross clear");
    q_cross_clear.reply_to = Some(make_quote("v-clear", "secret-clear-victim", Some(&c1.0), None));

    let c1_chat_del = msg(&c1.0, "c1-del", 200, "secret-chat-del");
    let mut q_cross_chat = msg(&c2.0, "q-cross-chat", 210, "cross chat quote");
    q_cross_chat.reply_to = Some(make_quote("c1-del", "secret-chat-del", Some(&c1.0), Some("/t/4.jpg")));

    store
        .upsert_messages(&[
            v1,
            q_same,
            q_cross,
            q_unrelated,
            v_clear,
            v_clear_child,
            q_starred,
            q_cross_clear,
            c1_chat_del,
            q_cross_chat,
        ])
        .unwrap();
    store
        .set_raw_message(&c1, &m("q-same"), &reply_proto("reply same", "secret-del-one").encode_to_vec())
        .unwrap();
    store
        .set_raw_message(&c2, &m("q-cross"), &reply_proto("reply cross", "secret-del-one").encode_to_vec())
        .unwrap();
    store
        .set_raw_message(&c1, &m("q-star"), &reply_proto("starred survivor", "secret-clear-victim").encode_to_vec())
        .unwrap();
    store
        .set_raw_message(&c2, &m("q-cross-chat"), &reply_proto("cross chat quote", "secret-chat-del").encode_to_vec())
        .unwrap();
    store
        .save_draft(&c1, &make_draft("d1", Some(make_quote("v1", "secret-del-one", None, Some("/t/d1.jpg"))), 1))
        .unwrap();
    store
        .save_draft(&c2, &make_draft("d2", Some(make_quote("v1", "secret-del-one", Some(&c1.0), None)), 2))
        .unwrap();

    let (deleted, mut redacted) = store.delete_message_collecting_quotes(&c1, &m("v1")).unwrap();
    assert!(deleted);
    redacted.sort();
    assert_eq!(redacted, vec![(c1.clone(), m("q-same")), (c2.clone(), m("q-cross"))]);
    for (cid, mid, body) in [
        (&c1, "q-same", "reply same"),
        (&c2, "q-cross", "reply cross"),
    ] {
        let q = store.get_message(cid, &m(mid)).unwrap().unwrap().reply_to.unwrap();
        assert_eq!(q.preview, "This message was deleted");
        assert_eq!(q.thumbnail_path, None);
        let raw = store.get_raw_message(cid, &m(mid)).unwrap().unwrap();
        let (text_body, has_quote) = decode_reply_text_and_quote(&raw);
        assert_eq!(text_body, body);
        assert!(!has_quote);
    }
    assert_eq!(store.get_draft(&c1).unwrap().unwrap().reply.unwrap().preview, "This message was deleted");
    assert_eq!(store.get_draft(&c1).unwrap().unwrap().reply.unwrap().thumbnail_path, None);
    assert_eq!(store.get_draft(&c2).unwrap().unwrap().reply.unwrap().preview, "This message was deleted");

    store
        .save_draft(&c1, &make_draft("d-clear", Some(make_quote("v-clear", "secret-clear-victim", None, Some("/t/dc.jpg"))), 3))
        .unwrap();
    let (cleared, mut clear_redacted) = store
        .clear_messages_before_collecting_quotes(&c1, 100, false)
        .unwrap();
    assert_eq!(cleared, 3);
    clear_redacted.sort();
    assert_eq!(clear_redacted, vec![(c1.clone(), m("q-star")), (c2.clone(), m("q-cross-clear"))]);
    let star_q = store.get_message(&c1, &m("q-star")).unwrap().unwrap().reply_to.unwrap();
    assert_eq!(star_q.preview, "This message was deleted");
    assert_eq!(star_q.thumbnail_path, None);
    let (_, star_has_quote) = decode_reply_text_and_quote(&store.get_raw_message(&c1, &m("q-star")).unwrap().unwrap());
    assert!(!star_has_quote);
    assert_eq!(store.get_draft(&c1).unwrap().unwrap().reply.unwrap().preview, "This message was deleted");

    store
        .save_draft(&c2, &make_draft("d-chat", Some(make_quote("c1-del", "secret-chat-del", Some(&c1.0), Some("/t/dcc.jpg"))), 4))
        .unwrap();
    let (chat_deleted, chat_redacted) = store.delete_chat_collecting_quotes(&c1).unwrap();
    assert!(chat_deleted);
    assert_eq!(chat_redacted, vec![(c2.clone(), m("q-cross-chat"))]);
    let cross_chat_q = store.get_message(&c2, &m("q-cross-chat")).unwrap().unwrap().reply_to.unwrap();
    assert_eq!(cross_chat_q.preview, "This message was deleted");
    assert_eq!(cross_chat_q.thumbnail_path, None);
    let (cc_body, cc_has_quote) =
        decode_reply_text_and_quote(&store.get_raw_message(&c2, &m("q-cross-chat")).unwrap().unwrap());
    assert_eq!(cc_body, "cross chat quote");
    assert!(!cc_has_quote);
    assert_eq!(store.get_draft(&c2).unwrap().unwrap().reply.unwrap().preview, "This message was deleted");
    assert_eq!(store.get_draft(&c2).unwrap().unwrap().reply.unwrap().thumbnail_path, None);
    assert_eq!(store.get_message(&c2, &m("q-unrel")).unwrap().unwrap().reply_to.unwrap().preview, "safe-quote");
}

#[test]
fn h1_local_deletions_redact_quotes_drafts_raw_proto_and_backup_is_clean() {
    let dir = temp_dir("wr-r16-h1");
    let db = dir.join("app.db");
    let sqlite = SqliteChatStore::open(&db).unwrap();
    assert_h1_local_deletes_on(&sqlite);

    let info = sqlite
        .create_backup(DatabaseBackupKind::Manual, 5_000)
        .unwrap()
        .unwrap();
    let raw_bytes = fs::read(&info.path).unwrap();
    let raw_lossy = String::from_utf8_lossy(&raw_bytes);
    for secret in ["secret-del-one", "secret-clear-victim", "secret-chat-del"] {
        assert!(!raw_lossy.contains(secret), "backup leaked {secret}");
    }
    assert!(raw_lossy.contains("safe-quote"));

    let mem = MemStore::from_default();
    assert_h1_local_deletes_on(&mem);
    let _ = fs::remove_dir_all(&dir);
}

fn assert_h2_strip_raw_quote_on(store: &dyn ChatStore) {
    let cid = ChatId::new("h2@s.whatsapp.net");
    store.upsert_chat(&chat(&cid.0, 10)).unwrap();
    store.upsert_message(&msg(&cid.0, "m1", 10, "keep body")).unwrap();
    store.upsert_message(&msg(&cid.0, "m-no-raw", 11, "no raw")).unwrap();
    store.upsert_message(&msg(&cid.0, "m-bad", 12, "bad raw")).unwrap();
    store
        .set_raw_message(&cid, &m("m1"), &reply_proto("keep body", "quoted secret").encode_to_vec())
        .unwrap();
    store.set_raw_message(&cid, &m("m-bad"), &[0xff, 0xff, 0xff]).unwrap();

    assert!(store.strip_raw_message_quote(&cid, &m("m1")).unwrap());
    let (body, has_quote) =
        decode_reply_text_and_quote(&store.get_raw_message(&cid, &m("m1")).unwrap().unwrap());
    assert_eq!(body, "keep body");
    assert!(!has_quote);
    assert!(!store.strip_raw_message_quote(&cid, &m("m1")).unwrap());
    assert!(!store.strip_raw_message_quote(&cid, &m("m-no-raw")).unwrap());
    assert!(!store.strip_raw_message_quote(&cid, &m("missing")).unwrap());
    assert!(store.strip_raw_message_quote(&cid, &m("m-bad")).unwrap());
    assert_eq!(store.get_raw_message(&cid, &m("m-bad")).unwrap(), None);
}

#[test]
fn h2_strip_raw_message_quote_works_on_sqlite_and_memstore() {
    let sqlite = store();
    assert_h2_strip_raw_quote_on(&sqlite);
    let mem = MemStore::from_default();
    assert_h2_strip_raw_quote_on(&mem);
}

fn assert_h4_merge_on(store: &dyn ChatStore, now: i64) {
    let from = ChatId::new("h4-from@lid");
    let into = ChatId::new("h4-into@s.whatsapp.net");
    store.upsert_chat(&chat(&from.0, 200)).unwrap();
    let mut target = chat(&into.0, 999);
    target.last_message_preview = "stale preview".into();
    target.last_mentions = vec![Mention {
        token: "ana".into(),
        user: Some(UserId::new("ana")),
        wire: None,
    }];
    target.last_sender = Some("Ana".into());
    target.last_media = Some(MediaPreview::Photo);
    target.last_message_outgoing = true;
    target.last_receipt = Some(ReceiptState::Read);
    store.upsert_chat(&target).unwrap();

    let mut tomb_target = msg(&into.0, "exp-tomb", 100, "to expire");
    tomb_target.ephemeral_expiration = 10;
    tomb_target.ephemeral_start = 100;
    store.upsert_message(&tomb_target).unwrap();
    let (removed, _) = store
        .delete_expired_message_collecting_quotes(&into, &m("exp-tomb"), &[], now)
        .unwrap();
    assert!(removed);

    let from_tomb_dup = msg(&from.0, "exp-tomb", now - 5, "should skip tomb");
    let mut from_already_exp = msg(&from.0, "already-exp", 100, "should skip expired");
    from_already_exp.ephemeral_expiration = 20;
    from_already_exp.ephemeral_start = 100;
    store.upsert_messages(&[from_tomb_dup, from_already_exp]).unwrap();

    let (merged, moved_any) = store.merge_chat_atomic(&from, &into).unwrap().unwrap();
    assert!(!moved_any);
    assert!(store.list_messages(&into, None, 10).unwrap().is_empty());
    assert!(merged.last_message_preview.is_empty());
    assert_eq!(merged.last_message_ts, 0);
    assert!(merged.last_mentions.is_empty());
    assert_eq!(merged.last_sender, None);
    assert_eq!(merged.last_media, None);
    assert!(!merged.last_message_outgoing);
    assert_eq!(merged.last_receipt, None);
}

#[test]
fn h4_merge_skips_expired_tombstones_expired_rows_and_clears_stale_preview() {
    let sqlite = store();
    sqlite.set_test_now(2_000);
    assert_h4_merge_on(&sqlite, 2_000);

    let orphan_from = ChatId::new("orphan@lid");
    let orphan_into = ChatId::new("orphan-into@s.whatsapp.net");
    let mut into_chat = chat(&orphan_into.0, 500);
    into_chat.last_message_preview = "orphan stale".into();
    sqlite.upsert_chat(&into_chat).unwrap();
    let mut expired_orphan = msg(&orphan_from.0, "oe", 100, "expired orphan");
    expired_orphan.ephemeral_expiration = 10;
    expired_orphan.ephemeral_start = 100;
    sqlite.upsert_message(&expired_orphan).unwrap();
    let (merged, moved) = sqlite.merge_chat_atomic(&orphan_from, &orphan_into).unwrap().unwrap();
    assert!(!moved);
    assert!(merged.last_message_preview.is_empty());
    assert_eq!(merged.last_message_ts, 0);

    let mem = MemStore::from_default();
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64;
    assert_h4_merge_on(&mem, now);
}

fn assert_m1_comment_tombstones_on(store: &dyn ChatStore, now: i64) {
    let cid = ChatId::new("m1@g.us");
    let mk = |id: &str, parent: &str, exp: u32, start: i64| CommentItem {
        id: m(id),
        chat_id: cid.clone(),
        parent_message_id: m(parent),
        sender_id: UserId::new("u1"),
        sender_name: "Ana".into(),
        outgoing: false,
        timestamp: start,
        text: id.into(),
        ephemeral_expiration: exp,
        ephemeral_start: start,
    };
    let e1 = mk("ce1", "p1", 60, now - 100);
    let e2 = mk("ce2", "p1", 60, now - 100);
    let e3 = mk("ce3", "p2", 60, now - 100);
    let live = mk("clive", "p1", 60, now - 10);
    for cm in [&e1, &e2, &e3, &live] {
        assert!(store.upsert_community_comment(cm).unwrap());
    }

    let mut parents = store.delete_expired_community_comments(now).unwrap();
    parents.sort();
    assert_eq!(parents, vec![(cid.clone(), m("p1")), (cid.clone(), m("p2"))]);
    assert!(store.delete_expired_community_comments(now).unwrap().is_empty());

    for id in ["ce1", "ce2", "ce3"] {
        assert!(store.has_expired_message_tombstone(&cid, &m(id)).unwrap());
    }
    assert!(!store.has_expired_message_tombstone(&cid, &m("clive")).unwrap());
    assert!(!store.upsert_community_comment(&e1).unwrap());
    assert!(!store.upsert_community_comment(&e3).unwrap());
    assert_eq!(store.list_community_comments(&cid, &m("p1")).unwrap(), vec![live]);
    assert!(store.list_community_comments(&cid, &m("p2")).unwrap().is_empty());
}

#[test]
fn m1_expired_community_comments_write_tombstones_and_reject_reupsert() {
    let sqlite = store();
    sqlite.set_test_now(5_000);
    assert_m1_comment_tombstones_on(&sqlite, 5_000);

    let mem = MemStore::from_default();
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64;
    assert_m1_comment_tombstones_on(&mem, now);
}

#[test]
fn m2_backups_clear_scheduled_messages_and_prune_dangling_pins() {
    let dir = temp_dir("wr-r16-m2");
    let db = dir.join("app.db");
    let s = SqliteChatStore::open(&db).unwrap();
    let c1 = ChatId::new("pin-mixed");
    let c2 = ChatId::new("pin-vo");
    let c3 = ChatId::new("pin-legacy");
    for cid in [&c1, &c2, &c3] {
        s.upsert_chat(&chat(&cid.0, 50)).unwrap();
    }

    let keep = msg(&c1.0, "keep-pin", 10, "kept pin body");
    let mut eph = msg(&c1.0, "eph-pin", 20, "secret-eph-pin");
    eph.ephemeral_expiration = 3600;
    let mut vo = msg(&c2.0, "vo-pin", 30, "secret-vo-pin");
    vo.view_once = true;
    s.upsert_messages(&[keep, eph, vo]).unwrap();

    s.set_chat_pinned_messages(
        &c1,
        &[
            ChatPin {
                message_id: m("keep-pin"),
                pinned_at: 100,
                pinned_until: Some(9_000),
            },
            ChatPin {
                message_id: m("eph-pin"),
                pinned_at: 200,
                pinned_until: Some(9_500),
            },
        ],
    )
    .unwrap();
    s.set_chat_pinned_messages(
        &c2,
        &[ChatPin {
            message_id: m("vo-pin"),
            pinned_at: 300,
            pinned_until: Some(9_900),
        }],
    )
    .unwrap();
    s.conn()
        .execute(
            "UPDATE chats SET pinned_message_id = 'gone-pin', pinned_until = 9999, pinned_messages_json = NULL WHERE id = ?1",
            [&c3.0],
        )
        .unwrap();

    s.save_scheduled_message(&ScheduledMessageItem {
        id: m("sched-secret"),
        chat_id: c1.clone(),
        preview: "top-secret-scheduled-preview".into(),
        send_at: 9_999_999_999,
        reveal_key_id: "rk-secret".into(),
        reveal_key: vec![0xAB; 32],
        created_at: 100,
        state: ScheduledState::Scheduled,
        ephemeral_expiration: 86_400,
    })
    .unwrap();

    let auto = s.create_backup(DatabaseBackupKind::Automatic, 1_000).unwrap().unwrap();
    let manual = s.create_backup(DatabaseBackupKind::Manual, 2_000).unwrap().unwrap();
    drop(s);
    Connection::open(&db)
        .unwrap()
        .pragma_update(None, "user_version", SCHEMA_VERSION - 1)
        .unwrap();
    drop(SqliteChatStore::open(&db).unwrap());
    let mig_path = backup::backup_path(&db, SCHEMA_VERSION - 1);

    for path in [&auto.path, &manual.path, &mig_path] {
        let copy = Connection::open(path).unwrap();
        let sched_count: i64 = copy
            .query_row("SELECT COUNT(*) FROM scheduled_messages", [], |r| r.get(0))
            .unwrap();
        assert_eq!(sched_count, 0, "backup kept scheduled_messages: {path:?}");

        let (p1_id, p1_until, p1_json): (Option<String>, Option<i64>, Option<String>) = copy
            .query_row(
                "SELECT pinned_message_id, pinned_until, pinned_messages_json FROM chats WHERE id = 'pin-mixed'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap();
        assert_eq!(p1_id.as_deref(), Some("keep-pin"));
        assert_eq!(p1_until, Some(9_000));
        let kept_pins: Vec<ChatPin> = serde_json::from_str(p1_json.as_deref().unwrap()).unwrap();
        assert_eq!(kept_pins.len(), 1);
        assert_eq!(kept_pins[0].message_id, m("keep-pin"));

        for cid in ["pin-vo", "pin-legacy"] {
            let (pid, puntil, pjson): (Option<String>, Option<i64>, Option<String>) = copy
                .query_row(
                    "SELECT pinned_message_id, pinned_until, pinned_messages_json FROM chats WHERE id = ?1",
                    [cid],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )
                .unwrap();
            assert_eq!((pid, puntil, pjson), (None, None, None), "chat {cid}");
        }
        drop(copy);

        let raw = fs::read(path).unwrap();
        let raw_lossy = String::from_utf8_lossy(&raw);
        assert!(!raw_lossy.contains("top-secret-scheduled-preview"));
        assert!(!raw.windows(32).any(|w| w == [0xAB; 32].as_slice()));
    }
    let _ = fs::remove_dir_all(&dir);
}
