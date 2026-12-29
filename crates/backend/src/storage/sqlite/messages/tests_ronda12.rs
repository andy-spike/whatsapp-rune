use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::Connection;
use whatsapp_rust::prelude::wa;
use whatsapp_rust::waproto::protobuf::{Message as ProtoMessage, MessageField};

use super::wipe_cutoffs::{RawQuoteScrub, scrub_quoted_message_from_raw_proto, strip_quoted_message_from_raw_proto};
use crate::domain::*;
use crate::storage::sqlite::SqliteChatStore;
use crate::storage::sqlite::migrations::steps_v49::migrate_v48_to_v49;
use crate::storage::sqlite::test_support::*;
use crate::storage::ChatStore;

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

fn reply_raw(body: &str, stanza_id: &str, quoted_text: &str) -> Vec<u8> {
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
    msg.encode_to_vec()
}

fn wrap_ephemeral(inner: wa::Message) -> wa::Message {
    let mut fp = wa::message::FutureProofMessage::default();
    fp.message = MessageField::some(inner);
    let mut msg = wa::Message::default();
    msg.ephemeral_message = MessageField::some(fp);
    msg
}

fn wrap_device_sent(inner: wa::Message) -> wa::Message {
    let mut ds = wa::message::DeviceSentMessage::default();
    ds.destination_jid = Some("c1@s.whatsapp.net".to_owned());
    ds.message = MessageField::some(inner);
    let mut msg = wa::Message::default();
    msg.device_sent_message = MessageField::some(ds);
    msg
}

fn wrap_future_proof<F>(inner: wa::Message, set: F) -> wa::Message
where
    F: FnOnce(&mut wa::Message, MessageField<wa::message::FutureProofMessage>),
{
    let mut fp = wa::message::FutureProofMessage::default();
    fp.message = MessageField::some(inner);
    let mut msg = wa::Message::default();
    set(&mut msg, MessageField::some(fp));
    msg
}

fn decode_ext_from_any(raw: &[u8]) -> wa::message::ExtendedTextMessage {
    let mut msg = <wa::Message as ProtoMessage>::decode_from_slice(raw).unwrap();
    loop {
        if let Some(ext) = msg.extended_text_message.as_option() {
            return ext.clone();
        }
        if let Some(inner) = msg.ephemeral_message.as_option_mut().and_then(|w| w.message.take()) {
            msg = inner;
            continue;
        }
        if let Some(inner) = msg.device_sent_message.as_option_mut().and_then(|w| w.message.take()) {
            msg = inner;
            continue;
        }
        if let Some(inner) = msg.view_once_message.as_option_mut().and_then(|w| w.message.take()) {
            msg = inner;
            continue;
        }
        if let Some(inner) = msg.view_once_message_v2.as_option_mut().and_then(|w| w.message.take()) {
            msg = inner;
            continue;
        }
        if let Some(inner) = msg.view_once_message_v2_extension.as_option_mut().and_then(|w| w.message.take()) {
            msg = inner;
            continue;
        }
        if let Some(inner) = msg.document_with_caption_message.as_option_mut().and_then(|w| w.message.take()) {
            msg = inner;
            continue;
        }
        if let Some(inner) = msg.edited_message.as_option_mut().and_then(|w| w.message.take()) {
            msg = inner;
            continue;
        }
        if let Some(inner) = msg.group_mentioned_message.as_option_mut().and_then(|w| w.message.take()) {
            msg = inner;
            continue;
        }
        if let Some(inner) = msg.associated_child_message.as_option_mut().and_then(|w| w.message.take()) {
            msg = inner;
            continue;
        }
        if let Some(inner) = msg.lottie_sticker_message.as_option_mut().and_then(|w| w.message.take()) {
            msg = inner;
            continue;
        }
        if let Some(inner) = msg.protocol_message.as_option_mut().and_then(|w| w.edited_message.take()) {
            msg = inner;
            continue;
        }
        panic!("expected extended_text_message inside decoded proto");
    }
}

fn quote(target: &str, preview: &str, remote: Option<&str>, thumb: Option<&str>) -> QuotedMessage {
    QuotedMessage {
        message_id: m(target),
        sender_name: "Ana".into(),
        preview: preview.into(),
        thumbnail_path: thumb.map(PathBuf::from),
        remote_jid: remote.map(ChatId::new),
        from_me: false,
    }
}

#[test]
fn strip_quoted_message_handles_all_wrappers_and_undecodable_bytes() {
    let base_raw = reply_raw("my reply body", "q1", "secret quoted text");
    let base = <wa::Message as ProtoMessage>::decode_from_slice(&base_raw).unwrap();
    let wrapped_cases = vec![
        base.clone(),
        wrap_ephemeral(base.clone()),
        wrap_device_sent(wrap_ephemeral(base.clone())),
        wrap_future_proof(base.clone(), |m, fp| m.view_once_message = fp),
        wrap_future_proof(base.clone(), |m, fp| m.view_once_message_v2 = fp),
        wrap_future_proof(base.clone(), |m, fp| m.view_once_message_v2_extension = fp),
        wrap_future_proof(base.clone(), |m, fp| m.document_with_caption_message = fp),
        wrap_future_proof(base.clone(), |m, fp| m.edited_message = fp),
        wrap_future_proof(base.clone(), |m, fp| m.group_mentioned_message = fp),
        wrap_future_proof(base.clone(), |m, fp| m.associated_child_message = fp),
        wrap_future_proof(base.clone(), |m, fp| m.lottie_sticker_message = fp),
        {
            let mut proto = wa::message::ProtocolMessage::default();
            proto.edited_message = MessageField::some(base.clone());
            let mut msg = wa::Message::default();
            msg.protocol_message = MessageField::some(proto);
            msg
        },
    ];
    for case in wrapped_cases {
        let encoded = case.encode_to_vec();
        let scrubbed = strip_quoted_message_from_raw_proto(&encoded).expect("should strip");
        let ext = decode_ext_from_any(&scrubbed);
        assert_eq!(ext.text.as_deref(), Some("my reply body"));
        let ctx = ext.context_info.as_option().unwrap();
        assert_eq!(ctx.stanza_id.as_deref(), Some("q1"));
        assert!(!ctx.quoted_message.is_set());
        assert!(strip_quoted_message_from_raw_proto(&scrubbed).is_none());
    }
    assert!(matches!(
        scrub_quoted_message_from_raw_proto(&[0xff, 0xff, 0xff]),
        RawQuoteScrub::Undecodable
    ));
}

#[test]
fn expiry_delete_view_once_and_backup_strip_raw_proto_quoted_messages() {
    let dir = temp_dir("wr-r12-raw-proto");
    let db = dir.join("app.db");
    let store = SqliteChatStore::open(&db).unwrap();
    let c1 = ChatId::new("c1");
    let c2 = ChatId::new("c2");
    store.upsert_chat(&chat("c1", 40)).unwrap();
    store.upsert_chat(&chat("c2", 40)).unwrap();

    let mut eph = text("eph1", 10, "secret-eph");
    eph.chat_id = c1.clone();
    eph.ephemeral_expiration = 30;
    let mut r_eph = text("r-eph", 15, "eph-reply-body");
    r_eph.chat_id = c1.clone();
    r_eph.reply_to = Some(quote("eph1", "secret-eph", None, Some("/t/e.jpg")));
    let mut r_eph_cross = text("r-eph-x", 16, "eph-cross-body");
    r_eph_cross.chat_id = c2.clone();
    r_eph_cross.reply_to = Some(quote("eph1", "secret-eph", Some("c1"), None));
    store.upsert_messages(&[eph, r_eph, r_eph_cross]).unwrap();
    store.set_raw_message(&c1, &m("r-eph"), &reply_raw("eph-reply-body", "eph1", "secret-eph")).unwrap();
    store.set_raw_message(&c2, &m("r-eph-x"), &[0xff, 0xff, 0xff]).unwrap();

    let (expired, mut quotes) = store
        .delete_expired_message_collecting_quotes(&c1, &m("eph1"), &[], 40)
        .unwrap();
    assert!(expired);
    quotes.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    assert_eq!(quotes, vec![(c1.clone(), m("r-eph")), (c2.clone(), m("r-eph-x"))]);
    let r_eph_raw = store.get_raw_message(&c1, &m("r-eph")).unwrap().unwrap();
    let ext = decode_ext_from_any(&r_eph_raw);
    assert_eq!(ext.text.as_deref(), Some("eph-reply-body"));
    assert!(!ext.context_info.as_option().unwrap().quoted_message.is_set());
    assert!(store.get_raw_message(&c2, &m("r-eph-x")).unwrap().is_none());

    let mut del = text("del1", 20, "secret-del");
    del.chat_id = c1.clone();
    let mut r_del = text("r-del", 21, "del-reply-body");
    r_del.chat_id = c1.clone();
    r_del.reply_to = Some(quote("del1", "This message was deleted", None, None));
    let mut r_del_new = text("r-del-new", 22, "del-reply-new");
    r_del_new.chat_id = c2.clone();
    r_del_new.reply_to = Some(quote("del1", "secret-del", Some("c1"), None));
    store.upsert_messages(&[del, r_del, r_del_new]).unwrap();
    store.set_raw_message(&c1, &m("r-del"), &reply_raw("del-reply-body", "del1", "secret-del-stale")).unwrap();
    store.set_raw_message(&c2, &m("r-del-new"), &reply_raw("del-reply-new", "del1", "secret-del-new")).unwrap();
    assert_eq!(
        store.scrub_deleted_message_collecting_quotes(&c1, &m("del1")).unwrap(),
        (false, Vec::new())
    );
    assert!(store.mark_deleted(&c1, &m("del1")).unwrap());
    let (scrubbed, del_quotes) = store
        .scrub_deleted_message_collecting_quotes(&c1, &m("del1"))
        .unwrap();
    assert!(scrubbed);
    assert_eq!(del_quotes, vec![(c2.clone(), m("r-del-new"))]);
    for (cid, mid, expected_body) in [(&c1, "r-del", "del-reply-body"), (&c2, "r-del-new", "del-reply-new")] {
        let raw = store.get_raw_message(cid, &m(mid)).unwrap().unwrap();
        let ext = decode_ext_from_any(&raw);
        assert_eq!(ext.text.as_deref(), Some(expected_body));
        assert!(!ext.context_info.as_option().unwrap().quoted_message.is_set());
    }

    let mut vo = image("vo1", "secret-vo");
    vo.chat_id = c1.clone();
    vo.view_once = true;
    let mut r_vo = text("r-vo", 25, "vo-reply-body");
    r_vo.chat_id = c1.clone();
    r_vo.reply_to = Some(quote("vo1", "secret-vo", None, Some("/t/vo.jpg")));
    store.upsert_messages(&[vo, r_vo]).unwrap();
    store.set_raw_message(&c1, &m("r-vo"), &reply_raw("vo-reply-body", "vo1", "secret-vo")).unwrap();
    assert!(store.scrub_view_once_media(&c1, &m("vo1")).unwrap());
    let r_vo_ext = decode_ext_from_any(&store.get_raw_message(&c1, &m("r-vo")).unwrap().unwrap());
    assert_eq!(r_vo_ext.text.as_deref(), Some("vo-reply-body"));
    assert!(!r_vo_ext.context_info.as_option().unwrap().quoted_message.is_set());

    let mut b_eph = text("b-eph", 30, "backup-eph-body");
    b_eph.chat_id = c1.clone();
    b_eph.ephemeral_expiration = 60;
    let mut b_rep = text("b-rep", 31, "backup-reply-keep");
    b_rep.chat_id = c1.clone();
    b_rep.reply_to = Some(quote("b-eph", "backup-eph-body", None, None));
    let mut b_rep_bad = text("b-rep-bad", 32, "backup-reply-bad");
    b_rep_bad.chat_id = c2.clone();
    b_rep_bad.reply_to = Some(quote("b-eph", "Disappearing message", Some("c1"), None));
    store.upsert_messages(&[b_eph, b_rep, b_rep_bad]).unwrap();
    let wrapped_raw = wrap_device_sent(wrap_ephemeral(
        <wa::Message as ProtoMessage>::decode_from_slice(&reply_raw(
            "backup-reply-keep",
            "b-eph",
            "backup-quoted-secret-proto",
        ))
        .unwrap(),
    ))
    .encode_to_vec();
    store.set_raw_message(&c1, &m("b-rep"), &wrapped_raw).unwrap();
    store.set_raw_message(&c2, &m("b-rep-bad"), &[0xff, 0xee, 0xdd]).unwrap();

    let backup_info = store.create_backup(DatabaseBackupKind::Manual, 500).unwrap().unwrap();
    let copy = Connection::open(&backup_info.path).unwrap();
    let backed_raw: Vec<u8> = copy
        .query_row("SELECT raw_proto FROM messages WHERE chat_id = 'c1' AND id = 'b-rep'", [], |r| {
            r.get(0)
        })
        .unwrap();
    let backed_ext = decode_ext_from_any(&backed_raw);
    assert_eq!(backed_ext.text.as_deref(), Some("backup-reply-keep"));
    assert!(!backed_ext.context_info.as_option().unwrap().quoted_message.is_set());
    let backed_bad: Option<Vec<u8>> = copy
        .query_row("SELECT raw_proto FROM messages WHERE chat_id = 'c2' AND id = 'b-rep-bad'", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert!(backed_bad.is_none());
    drop(copy);
    let file_bytes = std::fs::read(&backup_info.path).unwrap();
    assert!(!String::from_utf8_lossy(&file_bytes).contains("backup-quoted-secret-proto"));
    drop(store);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn migrate_v48_to_v49_backfills_raw_proto_quotes_and_is_idempotent() {
    let dir = temp_dir("wr-r12-v49");
    let db = dir.join("app.db");
    let c1 = ChatId::new("c1");
    let c2 = ChatId::new("c2");
    {
        let store = SqliteChatStore::open(&db).unwrap();
        store.upsert_chat(&chat("c1", 20)).unwrap();
        store.upsert_chat(&chat("c2", 20)).unwrap();
        let mut del_target = text("del-t", 1, "secret-del");
        del_target.chat_id = c1.clone();
        del_target.deleted = true;
        let mut vo_target = image("vo-t", "secret-vo");
        vo_target.chat_id = c1.clone();
        vo_target.view_once = true;
        let mut ok_target = text("ok-t", 2, "normal-target");
        ok_target.chat_id = c1.clone();

        let mut r_del = text("r-del", 3, "body-del");
        r_del.chat_id = c1.clone();
        r_del.reply_to = Some(quote("del-t", "secret-del", None, Some("/t/1.jpg")));
        let mut r_vo = text("r-vo", 4, "body-vo");
        r_vo.chat_id = c2.clone();
        r_vo.reply_to = Some(quote("vo-t", "secret-vo", Some("c1"), Some("/t/2.jpg")));
        let mut r_miss_eph = text("r-miss-eph", 5, "body-miss-eph");
        r_miss_eph.chat_id = c1.clone();
        r_miss_eph.reply_to = Some(quote("gone-eph", "Disappearing message", None, Some("/t/3.jpg")));
        let mut r_miss_vo = text("r-miss-vo", 6, "body-miss-vo");
        r_miss_vo.chat_id = c1.clone();
        r_miss_vo.reply_to = Some(quote("gone-vo", VIEW_ONCE_RECEIVED_TEXT, None, None));
        let mut r_miss_ok = text("r-miss-ok", 7, "body-miss-ok");
        r_miss_ok.chat_id = c1.clone();
        r_miss_ok.reply_to = Some(quote("gone-ok", "older history text", None, None));
        let mut r_ok = text("r-ok", 8, "body-ok");
        r_ok.chat_id = c1.clone();
        r_ok.reply_to = Some(quote("ok-t", "normal-target", None, None));
        let mut r_bad = text("r-bad", 9, "body-bad");
        r_bad.chat_id = c1.clone();
        r_bad.reply_to = Some(quote("del-t", "This message was deleted", None, None));

        store
            .upsert_messages(&[del_target, vo_target, ok_target, r_del, r_vo, r_miss_eph, r_miss_vo, r_miss_ok, r_ok, r_bad])
            .unwrap();
        store.set_raw_message(&c1, &m("r-del"), &reply_raw("body-del", "del-t", "secret-del-raw")).unwrap();
        store.set_raw_message(&c2, &m("r-vo"), &reply_raw("body-vo", "vo-t", "secret-vo-raw")).unwrap();
        store.set_raw_message(&c1, &m("r-miss-eph"), &reply_raw("body-miss-eph", "gone-eph", "secret-eph-raw")).unwrap();
        store.set_raw_message(&c1, &m("r-miss-vo"), &reply_raw("body-miss-vo", "gone-vo", "secret-vo2-raw")).unwrap();
        store.set_raw_message(&c1, &m("r-miss-ok"), &reply_raw("body-miss-ok", "gone-ok", "keep-miss-raw")).unwrap();
        store.set_raw_message(&c1, &m("r-ok"), &reply_raw("body-ok", "ok-t", "keep-ok-raw")).unwrap();
        store.set_raw_message(&c1, &m("r-bad"), &[0xff, 0xff, 0xff]).unwrap();
        store.conn().pragma_update(None, "user_version", 48u32).unwrap();
    }

    {
        let mut conn = Connection::open(&db).unwrap();
        let tx = conn.transaction().unwrap();
        migrate_v48_to_v49(&tx).unwrap();
        tx.commit().unwrap();
        conn.pragma_update(None, "user_version", 49u32).unwrap();
    }
    {
        let conn = Connection::open(&db).unwrap();
        let raw_ok: Vec<u8> = conn
            .query_row(
                "SELECT raw_proto FROM messages WHERE chat_id = ?1 AND id = ?2",
                [&c1.0, "r-ok"],
                |r| r.get(0),
            )
            .unwrap();
        assert!(decode_ext_from_any(&raw_ok).context_info.as_option().unwrap().quoted_message.is_set());
        let raw_miss_ok: Vec<u8> = conn
            .query_row(
                "SELECT raw_proto FROM messages WHERE chat_id = ?1 AND id = ?2",
                [&c1.0, "r-miss-ok"],
                |r| r.get(0),
            )
            .unwrap();
        assert!(decode_ext_from_any(&raw_miss_ok).context_info.as_option().unwrap().quoted_message.is_set());
    }

    let reopened = SqliteChatStore::open(&db).unwrap();
    let version: u32 = reopened
        .conn()
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .unwrap();
    assert_eq!(version, crate::storage::sqlite::test_support::SCHEMA_VERSION);
    for (cid, mid, body) in [
        (&c1, "r-del", "body-del"),
        (&c2, "r-vo", "body-vo"),
        (&c1, "r-miss-eph", "body-miss-eph"),
        (&c1, "r-miss-vo", "body-miss-vo"),
    ] {
        let raw = reopened.get_raw_message(cid, &m(mid)).unwrap().unwrap();
        let ext = decode_ext_from_any(&raw);
        assert_eq!(ext.text.as_deref(), Some(body));
        assert!(!ext.context_info.as_option().unwrap().quoted_message.is_set());
    }
    assert_eq!(reopened.get_message(&c1, &m("r-del")).unwrap().unwrap().reply_to.unwrap().preview, "This message was deleted");
    assert_eq!(reopened.get_message(&c2, &m("r-vo")).unwrap().unwrap().reply_to.unwrap().preview, "Photo");
    assert!(reopened.get_message(&c1, &m("r-miss-eph")).unwrap().unwrap().reply_to.unwrap().thumbnail_path.is_none());
    assert!(reopened.get_raw_message(&c1, &m("r-bad")).unwrap().is_none());
    assert!(decode_ext_from_any(&reopened.get_raw_message(&c1, &m("r-ok")).unwrap().unwrap()).context_info.as_option().unwrap().quoted_message.is_set());
    assert!(decode_ext_from_any(&reopened.get_raw_message(&c1, &m("r-miss-ok")).unwrap().unwrap()).context_info.as_option().unwrap().quoted_message.is_set());

    {
        let mut conn = reopened.conn();
        let tx = conn.transaction().unwrap();
        migrate_v48_to_v49(&tx).unwrap();
        tx.commit().unwrap();
    }
    let mut minimal = Connection::open_in_memory().unwrap();
    minimal.execute_batch("CREATE TABLE messages (chat_id TEXT, id TEXT, reply_json TEXT);").unwrap();
    let tx = minimal.transaction().unwrap();
    migrate_v48_to_v49(&tx).unwrap();
    tx.commit().unwrap();
    drop(reopened);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn merge_preserves_starred_across_cleared_before_and_preserves_source_archived() {
    let store = store();
    let lid = ChatId::new("501@lid");
    let pn = ChatId::new("15550000501@s.whatsapp.net");
    let mut lid_chat = chat(&lid.0, 100);
    lid_chat.archived = true;
    let mut pn_chat = chat(&pn.0, 300);
    pn_chat.archived = false;
    store.upsert_chat(&lid_chat).unwrap();
    store.upsert_chat(&pn_chat).unwrap();
    store.set_chat_cleared_before(&lid, 100).unwrap();

    let mut starred_old = text("star-old", 50, "keep starred");
    starred_old.chat_id = lid.clone();
    starred_old.starred = true;
    let mut plain_old = text("plain-old", 50, "drop cleared");
    plain_old.chat_id = lid.clone();
    let mut fresh = text("fresh", 150, "keep fresh");
    fresh.chat_id = lid.clone();
    store.upsert_messages(&[starred_old, plain_old, fresh]).unwrap();

    let (merged, moved) = store.merge_chat_atomic(&lid, &pn).unwrap().unwrap();
    assert!(moved);
    assert!(merged.archived);
    assert!(store.get_message(&pn, &m("star-old")).unwrap().is_some());
    assert!(store.get_message(&pn, &m("plain-old")).unwrap().is_none());
    assert!(store.get_message(&pn, &m("fresh")).unwrap().is_some());

    let lid2 = ChatId::new("502@lid");
    let pn2 = ChatId::new("15550000502@s.whatsapp.net");
    store.upsert_chat(&chat(&lid2.0, 100)).unwrap();
    store.upsert_chat(&chat(&pn2.0, 100)).unwrap();
    store.set_chat_deleted_at(&pn2, 100).unwrap();
    let mut starred_deleted = text("star-del", 50, "drop deleted");
    starred_deleted.chat_id = lid2.clone();
    starred_deleted.starred = true;
    store.upsert_message(&starred_deleted).unwrap();
    assert!(store.merge_chat_atomic(&lid2, &pn2).unwrap().is_some());
    assert!(store.get_message(&pn2, &m("star-del")).unwrap().is_none());
}

#[test]
fn update_community_comment_text_updates_and_returns_parent() {
    let store = store();
    let cid = ChatId::new("comm@g.us");
    let item = CommentItem {
        id: m("cm1"),
        chat_id: cid.clone(),
        parent_message_id: m("p1"),
        sender_id: UserId::new("u1"),
        sender_name: "Ana".into(),
        outgoing: false,
        timestamp: 100,
        text: "original".into(),
        ephemeral_expiration: 0,
        ephemeral_start: 0,
    };
    assert!(store.upsert_community_comment(&item).unwrap());
    assert_eq!(
        store.update_community_comment_text(&cid, &m("cm1"), "original").unwrap(),
        None
    );
    assert_eq!(
        store.update_community_comment_text(&cid, &m("missing"), "edited").unwrap(),
        None
    );
    assert_eq!(
        store.update_community_comment_text(&cid, &m("cm1"), "edited").unwrap(),
        Some(m("p1"))
    );
    assert_eq!(
        store.get_community_comment(&cid, &m("cm1")).unwrap().unwrap().text,
        "edited"
    );

    let mem = crate::whatsapp::test_support::MemStore::from_default();
    assert!(mem.upsert_community_comment(&item).unwrap());
    assert_eq!(mem.update_community_comment_text(&cid, &m("cm1"), "original").unwrap(), None);
    assert_eq!(mem.update_community_comment_text(&cid, &m("cm1"), "edited").unwrap(), Some(m("p1")));
    assert_eq!(mem.get_community_comment(&cid, &m("cm1")).unwrap().unwrap().text, "edited");
}

#[test]
fn lockout_remaining_clamps_backward_wall_clock_jumps() {
    let now = 1_700_000_000;
    assert_eq!(app_lock_lockout_remaining(now + 10_000_000, now), APP_LOCK_MAX_BACKOFF_SECS);
    assert_eq!(app_lock_lockout_remaining(now - 50, now), 0);
    assert_eq!(app_lock_lockout_remaining(now + 45, now), 45);
    assert_eq!(chat_lock_lockout_remaining(now + 10_000_000, now), CHAT_LOCK_MAX_BACKOFF_SECS);
}
