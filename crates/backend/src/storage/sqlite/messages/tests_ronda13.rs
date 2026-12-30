use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::{Connection, params};
use whatsapp_rust::prelude::wa;
use whatsapp_rust::waproto::protobuf::{Message as ProtoMessage, MessageField};

use super::wipe_cutoffs::strip_quoted_message_from_raw_proto;
use crate::diagnostics::redact;
use crate::domain::*;
use crate::storage::sqlite::SqliteChatStore;
use crate::storage::sqlite::migrations::steps_v50::migrate_v49_to_v50;
use crate::storage::sqlite::test_support::*;
use crate::storage::{ChatStore, IncomingScheduledEnvelope, PendingScheduledReveal};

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

fn reply_msg(body: &str, stanza_id: &str, quoted_text: &str) -> wa::Message {
    let mut quoted = wa::Message::default();
    quoted.conversation = Some(quoted_text.to_owned());
    let mut ctx = wa::ContextInfo::default();
    ctx.stanza_id = Some(stanza_id.to_owned());
    ctx.quoted_message = MessageField::some(quoted);
    let mut ext = wa::message::ExtendedTextMessage::default();
    ext.text = Some(body.to_owned());
    ext.context_info = MessageField::some(ctx);
    let mut msg = wa::Message::default();
    msg.extended_text_message = MessageField::some(ext);
    msg
}

fn env(chat_id: &str, rk: &str, msg_id: &str, sender: &str, raw: u8, created_at: i64) -> IncomingScheduledEnvelope {
    IncomingScheduledEnvelope {
        reveal_key_id: rk.into(),
        chat_id: ChatId::new(chat_id),
        message_id: MessageId::new(msg_id),
        sender_id: UserId::new(sender),
        sender_name: sender.into(),
        wire_sender: None,
        outgoing: false,
        timestamp: 100,
        scheduled_at: 200,
        raw_proto: vec![raw],
        created_at,
        ephemeral_expiration: 0,
    }
}

fn reveal(chat_id: Option<&str>, rk: &str, key_byte: u8, created_at: i64) -> PendingScheduledReveal {
    PendingScheduledReveal {
        reveal_key_id: rk.into(),
        chat_id: chat_id.map(ChatId::new),
        reveal_key: vec![key_byte; 32],
        scheduled_at: Some(300),
        created_at,
    }
}

fn assert_scheduled_key_isolation(store: &dyn ChatStore) {
    let c1 = ChatId::new("c1@s.whatsapp.net");
    let c2 = ChatId::new("c2@s.whatsapp.net");
    let e1 = env(&c1.0, "shared-rk", "m1", "ana@s.whatsapp.net", 1, 10);
    let e2 = env(&c2.0, "shared-rk", "m2", "bob@s.whatsapp.net", 2, 20);
    store.save_incoming_scheduled_envelope(&e1).unwrap();
    store.save_incoming_scheduled_envelope(&e2).unwrap();

    assert_eq!(store.get_incoming_scheduled_envelope_for_chat(&c1, "shared-rk").unwrap(), Some(e1.clone()));
    assert_eq!(store.get_incoming_scheduled_envelope_for_chat(&c2, "shared-rk").unwrap(), Some(e2.clone()));
    assert_eq!(store.list_incoming_scheduled_envelopes_by_key("shared-rk").unwrap(), vec![e1.clone(), e2.clone()]);
    assert_eq!(store.get_incoming_scheduled_envelope("shared-rk").unwrap(), None);
    assert!(!store.delete_incoming_scheduled_envelope("shared-rk").unwrap());
    assert_eq!(store.take_incoming_scheduled_envelope("shared-rk").unwrap(), None);

    assert!(store.delete_incoming_scheduled_envelope_for_chat(&c1, "shared-rk").unwrap());
    assert_eq!(store.get_incoming_scheduled_envelope_for_chat(&c1, "shared-rk").unwrap(), None);
    assert_eq!(store.get_incoming_scheduled_envelope("shared-rk").unwrap(), Some(e2.clone()));
    assert!(store.delete_incoming_scheduled_envelope_for_chat(&c2, "shared-rk").unwrap());
    assert!(!store.delete_incoming_scheduled_envelope_for_chat(&c2, "shared-rk").unwrap());

    let r_legacy = reveal(None, "rk-rev", 7, 10);
    let r_c1 = reveal(Some(&c1.0), "rk-rev", 8, 20);
    let r_c2 = reveal(Some(&c2.0), "rk-rev", 9, 30);
    store.save_pending_scheduled_reveal(&r_legacy).unwrap();
    assert_eq!(store.get_pending_scheduled_reveal_for_chat(&c1, "rk-rev").unwrap(), Some(r_legacy.clone()));
    store.save_pending_scheduled_reveal(&r_c1).unwrap();
    store.save_pending_scheduled_reveal(&r_c2).unwrap();

    assert_eq!(store.get_pending_scheduled_reveal_for_chat(&c1, "rk-rev").unwrap(), Some(r_c1.clone()));
    assert_eq!(store.get_pending_scheduled_reveal_for_chat(&c2, "rk-rev").unwrap(), Some(r_c2.clone()));
    assert_eq!(store.get_pending_scheduled_reveal_for_chat(&ChatId::new("c3@s.whatsapp.net"), "rk-rev").unwrap(), Some(r_legacy.clone()));
    assert_eq!(store.get_pending_scheduled_reveal("rk-rev").unwrap(), None);
    assert!(!store.delete_pending_scheduled_reveal("rk-rev").unwrap());
    assert_eq!(store.take_pending_scheduled_reveal("rk-rev").unwrap(), None);

    assert!(store.delete_pending_scheduled_reveal_for_chat(Some(&c1), "rk-rev").unwrap());
    assert_eq!(store.get_pending_scheduled_reveal_for_chat(&c1, "rk-rev").unwrap(), Some(r_legacy.clone()));
    assert_eq!(store.get_pending_scheduled_reveal_for_chat(&c2, "rk-rev").unwrap(), Some(r_c2));
    assert!(store.delete_pending_scheduled_reveal_for_chat(None, "rk-rev").unwrap());
    assert_eq!(store.get_pending_scheduled_reveal_for_chat(&c1, "rk-rev").unwrap(), None);
    assert!(store.delete_pending_scheduled_reveal_for_chat(Some(&c2), "rk-rev").unwrap());
}

#[test]
fn scheduled_keys_are_isolated_per_chat_in_sqlite_and_memstore() {
    let sqlite = store();
    assert_scheduled_key_isolation(&sqlite);
    let mem = crate::whatsapp::test_support::MemStore::from_default();
    assert_scheduled_key_isolation(&mem);
}

#[test]
fn lid_merge_preserves_target_scheduled_envelope_and_reveal_without_pk_collision() {
    let store = store();
    let lid = ChatId::new("900@lid");
    let pn = ChatId::new("15550000900@s.whatsapp.net");
    store.upsert_chat(&chat(&lid.0, 100)).unwrap();
    store.upsert_chat(&chat(&pn.0, 100)).unwrap();

    let lid_dup = env(&lid.0, "dup-rk", "m-lid", &lid.0, 1, 10);
    let pn_dup = env(&pn.0, "dup-rk", "m-pn", &pn.0, 2, 20);
    let lid_only = env(&lid.0, "only-lid", "m-only", &lid.0, 3, 30);
    store.save_incoming_scheduled_envelope(&lid_dup).unwrap();
    store.save_incoming_scheduled_envelope(&pn_dup).unwrap();
    store.save_incoming_scheduled_envelope(&lid_only).unwrap();

    let lid_rev_dup = reveal(Some(&lid.0), "rev-dup", 1, 10);
    let pn_rev_dup = reveal(Some(&pn.0), "rev-dup", 2, 20);
    let lid_rev_only = reveal(Some(&lid.0), "rev-only", 3, 30);
    store.save_pending_scheduled_reveal(&lid_rev_dup).unwrap();
    store.save_pending_scheduled_reveal(&pn_rev_dup).unwrap();
    store.save_pending_scheduled_reveal(&lid_rev_only).unwrap();

    assert!(store.merge_chat_atomic(&lid, &pn).unwrap().is_some());
    assert_eq!(store.get_incoming_scheduled_envelope_for_chat(&pn, "dup-rk").unwrap(), Some(pn_dup));
    assert_eq!(store.get_incoming_scheduled_envelope_for_chat(&lid, "dup-rk").unwrap(), None);
    let moved_env = store.get_incoming_scheduled_envelope_for_chat(&pn, "only-lid").unwrap().unwrap();
    assert_eq!(moved_env.chat_id, pn);
    assert_eq!(moved_env.sender_id.0, pn.0);
    assert_eq!(moved_env.raw_proto, vec![3]);

    assert_eq!(store.get_pending_scheduled_reveal_for_chat(&pn, "rev-dup").unwrap(), Some(pn_rev_dup));
    assert_eq!(store.get_pending_scheduled_reveal_for_chat(&lid, "rev-dup").unwrap(), None);
    let moved_rev = store.get_pending_scheduled_reveal_for_chat(&pn, "rev-only").unwrap().unwrap();
    assert_eq!(moved_rev.chat_id, Some(pn));
    assert_eq!(moved_rev.reveal_key, vec![3; 32]);
}

#[test]
fn clear_quoted_message_strips_comment_payment_and_newsletter_wrappers() {
    let inner = reply_msg("note-body", "q1", "secret-quoted");

    let mut comment = wa::message::CommentMessage::default();
    comment.message = MessageField::some(inner.clone());
    let mut comment_msg = wa::Message::default();
    comment_msg.comment_message = MessageField::some(comment);

    let mut send_pay = wa::message::SendPaymentMessage::default();
    send_pay.note_message = MessageField::some(inner.clone());
    let mut send_pay_msg = wa::Message::default();
    send_pay_msg.send_payment_message = MessageField::some(send_pay);

    let mut req_pay = wa::message::RequestPaymentMessage::default();
    req_pay.note_message = MessageField::some(inner.clone());
    let mut req_pay_msg = wa::Message::default();
    req_pay_msg.request_payment_message = MessageField::some(req_pay);

    let mut nl_profile = wa::message::FutureProofMessage::default();
    nl_profile.message = MessageField::some(inner.clone());
    let mut nl_profile_msg = wa::Message::default();
    nl_profile_msg.newsletter_admin_profile_message = MessageField::some(nl_profile);

    let mut nl_status = wa::message::FutureProofMessage::default();
    nl_status.message = MessageField::some(inner);
    let mut nl_status_msg = wa::Message::default();
    nl_status_msg.newsletter_admin_profile_status_message = MessageField::some(nl_status);

    let mut nl_invite_ctx = wa::ContextInfo::default();
    nl_invite_ctx.stanza_id = Some("q2".into());
    nl_invite_ctx.quoted_message = MessageField::some(reply_msg("q", "q3", "secret-nl"));
    let mut nl_invite = wa::message::NewsletterAdminInviteMessage::default();
    nl_invite.newsletter_name = Some("News".into());
    nl_invite.context_info = MessageField::some(nl_invite_ctx);
    let mut nl_invite_msg = wa::Message::default();
    nl_invite_msg.newsletter_admin_invite_message = MessageField::some(nl_invite);

    let check = |encoded: Vec<u8>| -> wa::Message {
        let stripped = strip_quoted_message_from_raw_proto(&encoded).expect("must strip");
        assert!(strip_quoted_message_from_raw_proto(&stripped).is_none());
        <wa::Message as ProtoMessage>::decode_from_slice(&stripped).unwrap()
    };

    let d_comment = check(comment_msg.encode_to_vec());
    let ext = d_comment.comment_message.as_option().unwrap().message.as_option().unwrap().extended_text_message.as_option().unwrap();
    assert_eq!(ext.text.as_deref(), Some("note-body"));
    assert!(!ext.context_info.as_option().unwrap().quoted_message.is_set());

    let d_send = check(send_pay_msg.encode_to_vec());
    let ext = d_send.send_payment_message.as_option().unwrap().note_message.as_option().unwrap().extended_text_message.as_option().unwrap();
    assert!(!ext.context_info.as_option().unwrap().quoted_message.is_set());

    let d_req = check(req_pay_msg.encode_to_vec());
    let ext = d_req.request_payment_message.as_option().unwrap().note_message.as_option().unwrap().extended_text_message.as_option().unwrap();
    assert!(!ext.context_info.as_option().unwrap().quoted_message.is_set());

    let d_prof = check(nl_profile_msg.encode_to_vec());
    let ext = d_prof.newsletter_admin_profile_message.as_option().unwrap().message.as_option().unwrap().extended_text_message.as_option().unwrap();
    assert!(!ext.context_info.as_option().unwrap().quoted_message.is_set());

    let d_stat = check(nl_status_msg.encode_to_vec());
    let ext = d_stat.newsletter_admin_profile_status_message.as_option().unwrap().message.as_option().unwrap().extended_text_message.as_option().unwrap();
    assert!(!ext.context_info.as_option().unwrap().quoted_message.is_set());

    let d_inv = check(nl_invite_msg.encode_to_vec());
    let inv = d_inv.newsletter_admin_invite_message.as_option().unwrap();
    assert_eq!(inv.newsletter_name.as_deref(), Some("News"));
    assert!(!inv.context_info.as_option().unwrap().quoted_message.is_set());
}

#[test]
fn backup_unconditionally_scrubs_raw_proto_quotes_without_deleted_targets() {
    let dir = temp_dir("wr-r13-backup");
    let db = dir.join("app.db");
    let store = SqliteChatStore::open(&db).unwrap();
    let c1 = ChatId::new("c1");
    store.upsert_chat(&chat("c1", 20)).unwrap();
    let mut normal = text("m1", 10, "ordinary reply");
    normal.chat_id = c1.clone();
    store.upsert_message(&normal).unwrap();
    let raw = reply_msg("ordinary reply", "q1", "backup-unconditional-secret").encode_to_vec();
    store.set_raw_message(&c1, &m("m1"), &raw).unwrap();

    let mut bad = text("m2", 11, "corrupt raw");
    bad.chat_id = c1.clone();
    store.upsert_message(&bad).unwrap();
    store.set_raw_message(&c1, &m("m2"), &[0xff, 0xff, 0xff]).unwrap();

    let info = store.create_backup(DatabaseBackupKind::Manual, 500).unwrap().unwrap();
    let copy = Connection::open(&info.path).unwrap();
    let backed_raw: Vec<u8> = copy
        .query_row("SELECT raw_proto FROM messages WHERE chat_id = 'c1' AND id = 'm1'", [], |r| r.get(0))
        .unwrap();
    let decoded = <wa::Message as ProtoMessage>::decode_from_slice(&backed_raw).unwrap();
    let ext = decoded.extended_text_message.as_option().unwrap();
    assert_eq!(ext.text.as_deref(), Some("ordinary reply"));
    assert!(!ext.context_info.as_option().unwrap().quoted_message.is_set());
    let backed_bad: Option<Vec<u8>> = copy
        .query_row("SELECT raw_proto FROM messages WHERE chat_id = 'c1' AND id = 'm2'", [], |r| r.get(0))
        .unwrap();
    assert!(backed_bad.is_none());
    drop(copy);
    assert!(!String::from_utf8_lossy(&std::fs::read(&info.path).unwrap()).contains("backup-unconditional-secret"));
    drop(store);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn migrate_v49_to_v50_rebuilds_scheduled_tables_and_scrubs_non_pending_raw_quotes() {
    let dir = temp_dir("wr-r13-v50");
    let db = dir.join("app.db");
    let c1 = ChatId::new("c1@s.whatsapp.net");
    let c2 = ChatId::new("c2@s.whatsapp.net");
    let incoming_raw = reply_msg("in", "q-in", "secret-in").encode_to_vec();
    let sent_raw = reply_msg("sent", "q-sent", "secret-sent").encode_to_vec();
    let pending_raw = reply_msg("pend", "q-pend", "keep-pending").encode_to_vec();
    {
        let store = SqliteChatStore::open(&db).unwrap();
        let conn = store.conn();
        conn.execute_batch(
            "DROP TABLE incoming_scheduled_envelopes;
             DROP TABLE pending_scheduled_reveals;
             CREATE TABLE incoming_scheduled_envelopes (
                 reveal_key_id TEXT PRIMARY KEY NOT NULL,
                 chat_id       TEXT NOT NULL,
                 message_id    TEXT NOT NULL,
                 sender_id     TEXT NOT NULL,
                 sender_name   TEXT NOT NULL,
                 wire_sender   TEXT,
                 outgoing      INTEGER NOT NULL DEFAULT 0,
                 timestamp     INTEGER NOT NULL,
                 scheduled_at  INTEGER NOT NULL DEFAULT 0,
                 raw_proto     BLOB NOT NULL,
                 created_at    INTEGER NOT NULL
             );
             CREATE INDEX incoming_scheduled_envelopes_chat
                 ON incoming_scheduled_envelopes (chat_id);
             CREATE TABLE pending_scheduled_reveals (
                 reveal_key_id TEXT PRIMARY KEY NOT NULL,
                 chat_id       TEXT,
                 reveal_key    BLOB NOT NULL,
                 scheduled_at  INTEGER,
                 created_at    INTEGER NOT NULL
             );",
        )
        .unwrap();
        conn.execute(
            "INSERT INTO incoming_scheduled_envelopes (
                 reveal_key_id, chat_id, message_id, sender_id, sender_name,
                 wire_sender, outgoing, timestamp, scheduled_at, raw_proto, created_at
             ) VALUES ('rk-e', ?1, 'm-e', 'u1', 'Ana', NULL, 0, 10, 20, X'0102', 11)",
            [&c1.0],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO pending_scheduled_reveals (reveal_key_id, chat_id, reveal_key, scheduled_at, created_at)
             VALUES ('rk-null', NULL, X'03', 30, 12)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO pending_scheduled_reveals (reveal_key_id, chat_id, reveal_key, scheduled_at, created_at)
             VALUES ('rk-chat', ?1, X'04', 40, 13)",
            [&c1.0],
        )
        .unwrap();
        drop(conn);

        let mut in_msg = text("m-in", 1, "in");
        in_msg.chat_id = c1.clone();
        in_msg.outgoing = false;
        let mut sent_msg = text("m-sent", 2, "sent");
        sent_msg.chat_id = c1.clone();
        sent_msg.outgoing = true;
        sent_msg.receipt = ReceiptState::Sent;
        let mut pend_msg = text("m-pend", 3, "pend");
        pend_msg.chat_id = c1.clone();
        pend_msg.outgoing = true;
        pend_msg.receipt = ReceiptState::Pending;
        store.upsert_messages(&[in_msg, sent_msg, pend_msg]).unwrap();
        store.set_raw_message(&c1, &m("m-in"), &incoming_raw).unwrap();
        store.set_raw_message(&c1, &m("m-sent"), &sent_raw).unwrap();
        store.set_raw_message(&c1, &m("m-pend"), &pending_raw).unwrap();
        store.conn().pragma_update(None, "user_version", 49u32).unwrap();
    }

    let reopened = SqliteChatStore::open(&db).unwrap();
    let version: u32 = reopened.conn().query_row("PRAGMA user_version", [], |r| r.get(0)).unwrap();
    assert_eq!(version, SCHEMA_VERSION);

    let preserved_env = reopened.get_incoming_scheduled_envelope_for_chat(&c1, "rk-e").unwrap().unwrap();
    assert_eq!(preserved_env.raw_proto, vec![1, 2]);
    let same_key_other_chat = env(&c2.0, "rk-e", "m-e2", "u2", 9, 14);
    reopened.save_incoming_scheduled_envelope(&same_key_other_chat).unwrap();
    assert_eq!(reopened.get_incoming_scheduled_envelope_for_chat(&c2, "rk-e").unwrap(), Some(same_key_other_chat));
    let null_rev = reopened.get_pending_scheduled_reveal_for_chat(&c2, "rk-null").unwrap().unwrap();
    assert_eq!(null_rev.chat_id, None);
    assert_eq!(null_rev.reveal_key, vec![3]);
    let chat_rev = reopened.get_pending_scheduled_reveal_for_chat(&c1, "rk-chat").unwrap().unwrap();
    assert_eq!(chat_rev.chat_id, Some(c1.clone()));
    assert_eq!(chat_rev.reveal_key, vec![4]);

    let has_quote = |cid: &ChatId, mid: &str| {
        let bytes = reopened.get_raw_message(cid, &m(mid)).unwrap().unwrap();
        let msg = <wa::Message as ProtoMessage>::decode_from_slice(&bytes).unwrap();
        msg.extended_text_message.as_option().unwrap().context_info.as_option().unwrap().quoted_message.is_set()
    };
    assert!(!has_quote(&c1, "m-in"));
    assert!(!has_quote(&c1, "m-sent"));
    assert!(has_quote(&c1, "m-pend"));

    {
        let mut conn = reopened.conn();
        let tx = conn.transaction().unwrap();
        migrate_v49_to_v50(&tx).unwrap();
        tx.commit().unwrap();
    }
    let mut minimal = Connection::open_in_memory().unwrap();
    minimal.execute_batch("CREATE TABLE messages (chat_id TEXT, id TEXT, raw_proto BLOB);").unwrap();
    minimal.execute("INSERT INTO messages VALUES ('c1', 'm1', ?1)", params![incoming_raw]).unwrap();
    let tx = minimal.transaction().unwrap();
    migrate_v49_to_v50(&tx).unwrap();
    tx.commit().unwrap();
    let min_raw: Vec<u8> = minimal.query_row("SELECT raw_proto FROM messages WHERE id = 'm1'", [], |r| r.get(0)).unwrap();
    let min_msg = <wa::Message as ProtoMessage>::decode_from_slice(&min_raw).unwrap();
    assert!(!min_msg.extended_text_message.as_option().unwrap().context_info.as_option().unwrap().quoted_message.is_set());

    drop(reopened);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn merge_view_once_upgrade_purges_fts_sha256_and_queues_thumbnail() {
    let store = store();
    let lid = ChatId::new("777@lid");
    let pn = ChatId::new("15550000777@s.whatsapp.net");
    store.upsert_chat(&chat(&lid.0, 100)).unwrap();
    store.upsert_chat(&chat(&pn.0, 100)).unwrap();

    let mut target = image("vo-upg", "secret view once caption");
    target.chat_id = pn.clone();
    target.view_once = false;
    store.upsert_message(&target).unwrap();
    store
        .update_media(
            &pn,
            &m("vo-upg"),
            &MediaStatus::Ready,
            Some(Path::new("/tmp/vo-local.jpg")),
            Some(Path::new("/tmp/vo-thumb.jpg")),
        )
        .unwrap();
    store.set_media_sha256(&pn, &m("vo-upg"), &[0xab; 32]).unwrap();
    assert_eq!(store.search_messages("secret", Some(&pn), 10).unwrap().len(), 1);

    let mut source = image("vo-upg", "secret view once caption");
    source.chat_id = lid.clone();
    source.view_once = true;
    store.upsert_message(&source).unwrap();
    store
        .update_media(
            &lid,
            &m("vo-upg"),
            &MediaStatus::Ready,
            Some(Path::new("/tmp/vo-lid-local.jpg")),
            Some(Path::new("/tmp/vo-lid-thumb.jpg")),
        )
        .unwrap();
    store
        .conn()
        .execute(
            "UPDATE messages SET media_sha256 = ?3 WHERE chat_id = ?1 AND id = ?2",
            params![&lid.0, "vo-upg", vec![0xcdu8; 32]],
        )
        .unwrap();

    assert!(store.merge_chat_atomic(&lid, &pn).unwrap().is_some());
    let merged = store.get_message(&pn, &m("vo-upg")).unwrap().unwrap();
    assert!(merged.view_once);
    assert!(store.search_messages("secret", Some(&pn), 10).unwrap().is_empty());

    let (sha, thumb): (Option<Vec<u8>>, Option<String>) = store
        .conn()
        .query_row(
            "SELECT media_sha256, media_thumbnail_path FROM messages WHERE chat_id = ?1 AND id = ?2",
            params![&pn.0, "vo-upg"],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert!(sha.is_none());
    assert!(thumb.is_none());

    let queued: Vec<PathBuf> = store
        .pending_file_deletes()
        .unwrap()
        .into_iter()
        .map(|entry| entry.path)
        .collect();
    assert!(queued.contains(&PathBuf::from("/tmp/vo-thumb.jpg")));
}

#[test]
fn diagnostics_redact_scrubs_pairing_codes_in_ronda13() {
    assert_eq!(redact("pair code=AB12-CD34 failed"), "pair code=<code> failed");
    assert_eq!(redact("read-only cache ok"), "read-only cache ok");
}
