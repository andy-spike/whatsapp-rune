use std::fs;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::Connection;

use crate::domain::*;
use crate::storage::sqlite::{SqliteChatStore, backup};
use crate::storage::sqlite::test_support::*;
use crate::storage::{ChatStore, DatabaseBackupKind};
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

fn make_quote(target: &str, preview: &str, remote: Option<&str>) -> QuotedMessage {
    QuotedMessage {
        message_id: m(target),
        sender_name: "Ana".into(),
        preview: preview.into(),
        thumbnail_path: None,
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

fn mention(token: &str, user: &str) -> Mention {
    Mention {
        token: token.into(),
        user: Some(UserId::new(user)),
        wire: Some(user.into()),
    }
}

fn assert_expired_quotes_hidden_on(store: &dyn ChatStore, set_now: impl Fn(i64)) {
    let c1 = ChatId::new("c1@s.whatsapp.net");
    let c2 = ChatId::new("c2@s.whatsapp.net");
    let now = 2_000_i64;
    set_now(now);
    store.upsert_chat(&chat(&c1.0, 100)).unwrap();
    store.upsert_chat(&chat(&c2.0, 100)).unwrap();

    let mut unswept = msg(&c1.0, "exp-unswept", 100, "secret expiring");
    unswept.ephemeral_expiration = 60;
    unswept.ephemeral_start = 100;

    let mut kept = msg(&c1.0, "exp-kept", 100, "kept expiring");
    kept.ephemeral_expiration = 60;
    kept.ephemeral_start = 100;
    kept.kept = true;

    let mut swept = msg(&c1.0, "exp-swept", 100, "swept expiring");
    swept.ephemeral_expiration = 60;
    swept.ephemeral_start = 100;

    let live = msg(&c1.0, "live", 150, "still here");

    let mut q_same = msg(&c1.0, "q-same", 200, "reply to unswept");
    q_same.reply_to = Some(make_quote("exp-unswept", "secret", None));
    q_same.starred = true;

    let mut q_cross = msg(&c2.0, "q-cross", 200, "reply to swept cross");
    q_cross.reply_to = Some(make_quote("exp-swept", "secret", Some(&c1.0)));

    let mut q_kept = msg(&c1.0, "q-kept", 210, "reply to kept");
    q_kept.reply_to = Some(make_quote("exp-kept", "kept expiring", None));

    let mut q_live = msg(&c1.0, "q-live", 220, "reply to live");
    q_live.reply_to = Some(make_quote("live", "still here", None));

    let mut q_media = msg(&c2.0, "q-media", 230, "photo");
    q_media.kind = image("q-media", "photo").kind;
    q_media.reply_to = Some(make_quote("exp-unswept", "secret", Some(&c1.0)));

    store
        .upsert_messages(&[unswept, kept, swept, live, q_same, q_cross, q_kept, q_live, q_media])
        .unwrap();
    store
        .set_message_label(&c1, &m("q-same"), "vip", true)
        .unwrap();

    let (deleted, _) = store
        .delete_expired_message_collecting_quotes(&c1, &m("exp-swept"), &[], now)
        .unwrap();
    assert!(deleted);

    let mut q_late = msg(&c2.0, "q-late", 240, "late reply to swept tombstone");
    q_late.reply_to = Some(make_quote("exp-swept", "leaked late secret", Some(&c1.0)));
    store.upsert_message(&q_late).unwrap();

    store
        .save_draft(
            &c1,
            &make_draft("draft text", Some(make_quote("exp-unswept", "secret", None)), 50),
        )
        .unwrap();
    store
        .save_draft(
            &c2,
            &make_draft("", Some(make_quote("exp-swept", "secret", Some(&c1.0))), 60),
        )
        .unwrap();

    assert!(store.get_message(&c1, &m("q-same")).unwrap().unwrap().reply_to.is_none());
    let redacted_cross = store.get_message(&c2, &m("q-cross")).unwrap().unwrap().reply_to.unwrap();
    assert_eq!(redacted_cross.preview, "Disappearing message");
    assert_eq!(redacted_cross.thumbnail_path, None);
    assert!(store.get_message(&c2, &m("q-late")).unwrap().unwrap().reply_to.is_none());
    assert!(store.get_message(&c1, &m("q-kept")).unwrap().unwrap().reply_to.is_some());
    assert!(store.get_message(&c1, &m("q-live")).unwrap().unwrap().reply_to.is_some());

    let listed = store.list_messages(&c1, None, 20).unwrap();
    assert!(listed.iter().find(|x| x.id == m("q-same")).unwrap().reply_to.is_none());
    assert!(listed.iter().find(|x| x.id == m("q-kept")).unwrap().reply_to.is_some());
    assert!(listed.iter().find(|x| x.id == m("q-live")).unwrap().reply_to.is_some());

    let around = store.list_messages_around(&c1, &m("q-kept"), 10).unwrap();
    assert!(around.iter().find(|x| x.id == m("q-same")).unwrap().reply_to.is_none());
    assert!(around.iter().find(|x| x.id == m("q-live")).unwrap().reply_to.is_some());

    let by_ids = store
        .get_messages_by_ids(&c1, &[m("q-same"), m("q-live")])
        .unwrap();
    assert!(by_ids.get(&m("q-same")).unwrap().reply_to.is_none());
    assert!(by_ids.get(&m("q-live")).unwrap().reply_to.is_some());

    let starred = store.list_starred_messages(Some(&c1), 10).unwrap();
    assert!(starred[0].reply_to.is_none());

    let gallery = store.list_chat_gallery(&c2, 10).unwrap();
    assert!(gallery.iter().find(|x| x.id == m("q-media")).unwrap().reply_to.is_none());

    let d1 = store.get_draft(&c1).unwrap().unwrap();
    assert_eq!(d1.text, "draft text");
    assert!(d1.reply.is_none());
    let d2 = store.get_draft(&c2).unwrap().unwrap();
    assert!(d2.reply.is_none());
    let drafts = store.list_drafts().unwrap();
    assert_eq!(drafts.len(), 1);
    assert_eq!(drafts[0].chat_id, c1);
    assert!(drafts[0].draft.reply.is_none());
}

#[test]
fn expired_quotes_hidden_non_destructively_in_sqlite_and_memstore() {
    let sqlite = store();
    assert_expired_quotes_hidden_on(&sqlite, |now| sqlite.set_test_now(now));
    let raw_msg_reply: Option<String> = sqlite
        .conn()
        .query_row(
            "SELECT reply_json FROM messages WHERE chat_id = 'c1@s.whatsapp.net' AND id = 'q-same'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert!(raw_msg_reply.is_some());
    let raw_draft_reply: Option<String> = sqlite
        .conn()
        .query_row(
            "SELECT reply_json FROM drafts WHERE chat_id = 'c1@s.whatsapp.net'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert!(raw_draft_reply.is_some());

    let labeled = sqlite.list_labeled_messages("vip", 10).unwrap();
    assert_eq!(labeled.len(), 1);
    assert!(labeled[0].reply_to.is_none());

    let global = sqlite
        .list_global_media(MediaViewFilter::Photos, MediaViewSort::Newest, None, 10)
        .unwrap();
    assert!(global.messages.iter().find(|x| x.id == m("q-media")).unwrap().reply_to.is_none());

    let mut exported = Vec::new();
    sqlite
        .stream_export_messages(&ChatId::new("c1@s.whatsapp.net"), 2_000, &mut |item| {
            exported.push(item);
            Ok(true)
        })
        .unwrap();
    assert!(exported.iter().find(|x| x.id == m("q-same")).unwrap().reply_to.is_none());

    let mem = MemStore::from_default();
    let real_now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64;
    assert_expired_quotes_hidden_on(&mem, |target| mem.set_clock_offset_secs(target - real_now));
}

fn assert_merge_rewrites_remote_quotes(store: &dyn ChatStore) {
    let lid = ChatId::new("12345@lid");
    let pn = ChatId::new("15550001111@s.whatsapp.net");
    let group = ChatId::new("99999@g.us");
    let other = ChatId::new("15559990000@s.whatsapp.net");
    store.upsert_chat(&chat(&lid.0, 10)).unwrap();
    store.upsert_chat(&chat(&pn.0, 20)).unwrap();
    store.upsert_chat(&chat(&group.0, 30)).unwrap();
    store.upsert_chat(&chat(&other.0, 40)).unwrap();

    let mut in_group = msg(&group.0, "g1", 10, "quote lid");
    in_group.reply_to = Some(make_quote("m-lid", "from lid", Some(&lid.0)));
    let mut in_lid = msg(&lid.0, "l1", 11, "lid self remote");
    in_lid.reply_to = Some(make_quote("m-lid", "from lid", Some(&lid.0)));
    let mut in_pn = msg(&pn.0, "p1", 12, "pn quotes lid");
    in_pn.reply_to = Some(make_quote("m-lid", "from lid", Some(&lid.0)));
    let mut unrelated = msg(&group.0, "g2", 13, "quote other");
    unrelated.reply_to = Some(make_quote("m-other", "other", Some(&other.0)));
    store
        .upsert_messages(&[in_group, in_lid, in_pn, unrelated])
        .unwrap();

    store
        .save_draft(
            &group,
            &make_draft("dg", Some(make_quote("m-lid", "from lid", Some(&lid.0))), 10),
        )
        .unwrap();
    store
        .save_draft(
            &lid,
            &make_draft("dl", Some(make_quote("m-lid", "from lid", Some(&lid.0))), 11),
        )
        .unwrap();
    store
        .save_draft(
            &other,
            &make_draft("do", Some(make_quote("m-other", "other", Some(&other.0))), 12),
        )
        .unwrap();

    store.merge_chat_atomic(&lid, &pn).unwrap();

    assert_eq!(
        store.get_message(&group, &m("g1")).unwrap().unwrap().reply_to.unwrap().remote_jid,
        Some(pn.clone())
    );
    assert_eq!(
        store.get_message(&pn, &m("l1")).unwrap().unwrap().reply_to.unwrap().remote_jid,
        None
    );
    assert_eq!(
        store.get_message(&pn, &m("p1")).unwrap().unwrap().reply_to.unwrap().remote_jid,
        None
    );
    assert_eq!(
        store.get_message(&group, &m("g2")).unwrap().unwrap().reply_to.unwrap().remote_jid,
        Some(other.clone())
    );
    assert_eq!(
        store.get_draft(&group).unwrap().unwrap().reply.unwrap().remote_jid,
        Some(pn.clone())
    );
    assert_eq!(
        store.get_draft(&pn).unwrap().unwrap().reply.unwrap().remote_jid,
        None
    );
    assert_eq!(
        store.get_draft(&other).unwrap().unwrap().reply.unwrap().remote_jid,
        Some(other.clone())
    );
}

#[test]
fn merge_rewrites_remote_quotes_in_sqlite_and_memstore() {
    let sqlite = store();
    assert_merge_rewrites_remote_quotes(&sqlite);

    let mem = MemStore::from_default();
    assert_merge_rewrites_remote_quotes(&mem);
}

#[test]
fn list_unmerged_lid_pairs_discovers_orphan_remote_quote_references() {
    let s = store();
    let orphan_lid = ChatId::new("77777@lid");
    let orphan_pn = ChatId::new("15550007777@s.whatsapp.net");
    let unrelated_lid = ChatId::new("88888@lid");
    let unrelated_pn = ChatId::new("15550008888@s.whatsapp.net");
    let draft_lid = ChatId::new("66666@lid");
    let draft_pn = ChatId::new("15550006666@s.whatsapp.net");
    let group = ChatId::new("120363@g.us");

    s.upsert_lid_pn(&orphan_lid.0, &orphan_pn.0).unwrap();
    s.upsert_lid_pn(&unrelated_lid.0, &unrelated_pn.0).unwrap();
    s.upsert_lid_pn(&draft_lid.0, &draft_pn.0).unwrap();

    let mut m_group = msg(&group.0, "gm1", 10, "reply");
    m_group.reply_to = Some(make_quote("old", "hi", Some(&orphan_lid.0)));
    s.upsert_message(&m_group).unwrap();
    s.save_draft(
        &group,
        &make_draft("draft", Some(make_quote("old-d", "hi", Some(&draft_lid.0))), 20),
    )
    .unwrap();

    let pairs = s.list_unmerged_lid_pairs().unwrap();
    assert_eq!(
        pairs,
        vec![
            (draft_lid.0.clone(), draft_pn.0.clone()),
            (orphan_lid.0.clone(), orphan_pn.0.clone()),
        ]
    );

    s.merge_chat_atomic(&orphan_lid, &orphan_pn).unwrap();
    s.merge_chat_atomic(&draft_lid, &draft_pn).unwrap();
    assert!(s.list_unmerged_lid_pairs().unwrap().is_empty());
    assert_eq!(
        s.get_message(&group, &m("gm1")).unwrap().unwrap().reply_to.unwrap().remote_jid,
        Some(orphan_pn)
    );
    assert_eq!(
        s.get_draft(&group).unwrap().unwrap().reply.unwrap().remote_jid,
        Some(draft_pn)
    );
}

fn assert_extras_on(store: &dyn ChatStore) {
    let cid = ChatId::new("extras@s.whatsapp.net");
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64;
    store.upsert_chat(&chat(&cid.0, now)).unwrap();
    let initial = vec![mention("15551112222", "15551112222@s.whatsapp.net")];
    let updated_mentions = vec![mention("15553334444", "15553334444@s.whatsapp.net")];
    let mut item = msg(&cid.0, "m1", now, "hello @15551112222");
    item.mentions = initial;
    let mut deleted = msg(&cid.0, "m-del", now + 10, "gone");
    deleted.deleted = true;
    let mut vo = msg(&cid.0, "m-vo", now + 20, "secret");
    vo.view_once = true;
    let mut audio = msg(&cid.0, "m-aud", now + 30, "");
    audio.kind = MessageKind::Audio {
        media: MediaMeta::default(),
        duration_secs: Some(3),
        ptt: true,
        waveform: Vec::new(),
    };
    audio.mentions = updated_mentions.clone();
    store
        .upsert_messages(&[item, deleted, vo, audio])
        .unwrap();

    assert!(store.set_message_ephemeral_expiration(&cid, &m("m1"), 86_400).unwrap());
    assert!(!store.set_message_ephemeral_expiration(&cid, &m("m1"), 86_400).unwrap());
    assert_eq!(store.get_message(&cid, &m("m1")).unwrap().unwrap().ephemeral_expiration, 86_400);
    assert!(store.set_message_ephemeral_expiration(&cid, &m("m1"), 0).unwrap());
    assert_eq!(store.get_message(&cid, &m("m1")).unwrap().unwrap().ephemeral_expiration, 0);
    assert!(!store.set_message_ephemeral_expiration(&cid, &m("m-del"), 3600).unwrap());
    assert!(!store.set_message_ephemeral_expiration(&cid, &m("missing"), 3600).unwrap());

    assert!(
        store
            .update_body_and_mentions_at(&cid, &m("m1"), "edited @15553334444", &updated_mentions, 200)
            .unwrap()
    );
    let after = store.get_message(&cid, &m("m1")).unwrap().unwrap();
    assert_eq!(after.kind, MessageKind::Text("edited @15553334444".into()));
    assert_eq!(after.mentions, updated_mentions);
    assert!(after.edited);
    assert_eq!(store.get_message_edited_at(&cid, &m("m1")).unwrap(), Some(200));

    assert!(
        !store
            .update_body_and_mentions_at(&cid, &m("m1"), "stale", &[], 150)
            .unwrap()
    );
    assert!(
        !store
            .update_body_and_mentions_at(&cid, &m("m-del"), "nope", &[], 300)
            .unwrap()
    );
    assert!(
        !store
            .update_body_and_mentions_at(&cid, &m("m-vo"), "nope", &[], 300)
            .unwrap()
    );
    assert!(
        store
            .update_body_and_mentions_at(&cid, &m("m-aud"), "ignored", &[], 300)
            .unwrap()
    );
    assert_eq!(
        store.get_message(&cid, &m("m-aud")).unwrap().unwrap().mentions,
        updated_mentions
    );
    assert!(
        store
            .update_body_and_mentions_at(&cid, &m("m1"), "plain now", &[], 250)
            .unwrap()
    );
    assert!(store.get_message(&cid, &m("m1")).unwrap().unwrap().mentions.is_empty());

    let mut exp = msg(&cid.0, "m-exp", 10, "ephemeral");
    exp.ephemeral_expiration = 5;
    exp.ephemeral_start = 10;
    store.upsert_message(&exp).unwrap();
    assert!(!store.has_expired_message_tombstone(&cid, &m("m-exp")).unwrap());
    assert!(!store.has_expired_message_tombstone(&cid, &m("m-del")).unwrap());
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64;
    let (removed, _) = store
        .delete_expired_message_collecting_quotes(&cid, &m("m-exp"), &[], now)
        .unwrap();
    assert!(removed);
    assert!(store.has_expired_message_tombstone(&cid, &m("m-exp")).unwrap());
}

#[test]
fn chat_store_extras_work_on_sqlite_and_memstore() {
    let sqlite = store();
    assert_extras_on(&sqlite);
    let cid = ChatId::new("extras@s.whatsapp.net");
    assert_eq!(
        sqlite
            .search_messages("plain", Some(&cid), 10)
            .unwrap()
            .into_iter()
            .map(|h| h.message_id)
            .collect::<Vec<_>>(),
        vec![m("m1")]
    );
    assert!(sqlite.search_messages("edited", Some(&cid), 10).unwrap().is_empty());

    let mem = MemStore::from_default();
    assert_extras_on(&mem);
}

#[test]
fn restore_backup_preserves_wal_sidecar_alongside_corrupt_copy() {
    let dir = temp_dir("wr-wal-restore");
    let db = dir.join("app.db");
    let store = SqliteChatStore::open(&db).unwrap();
    store.upsert_chat(&chat("c1", 10)).unwrap();
    let saved = store
        .create_backup(DatabaseBackupKind::Manual, 1_000)
        .unwrap()
        .unwrap();

    store
        .conn()
        .execute_batch("PRAGMA wal_autocheckpoint = 0;")
        .unwrap();
    let reader = Connection::open(&db).unwrap();
    reader
        .execute_batch("BEGIN; SELECT COUNT(*) FROM chats;")
        .unwrap();
    store.upsert_chat(&chat("c2", 20)).unwrap();
    let wal_path = dir.join("app.db-wal");
    drop(store);
    assert!(fs::metadata(&wal_path).is_ok_and(|meta| meta.len() > 0));

    backup::restore_backup(&db, &saved.path, 9_999).unwrap();
    drop(reader);
    let corrupt_db = dir.join("app.db.corrupt-9999");
    let corrupt_wal = dir.join("app.db.corrupt-9999-wal");
    assert!(corrupt_db.is_file());
    assert!(corrupt_wal.is_file());

    let restored = SqliteChatStore::open(&db).unwrap();
    assert!(restored.get_chat(&ChatId::new("c1")).unwrap().is_some());
    assert!(restored.get_chat(&ChatId::new("c2")).unwrap().is_none());
    restored.check_integrity().unwrap();
    drop(restored);

    let corrupt_conn = Connection::open(&corrupt_db).unwrap();
    let check: String = corrupt_conn
        .query_row("PRAGMA integrity_check", [], |r| r.get(0))
        .unwrap();
    assert_eq!(check, "ok");
    let chat_ids: Vec<String> = corrupt_conn
        .prepare("SELECT id FROM chats ORDER BY id")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    assert_eq!(chat_ids, vec!["c1".to_owned(), "c2".to_owned()]);
}
