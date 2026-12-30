use super::SqliteChatStore;
use rusqlite::{OptionalExtension, Transaction, params};

use super::media::message_in_gallery;
use super::expiry::not_expired_sql;
use super::message_query::{attach_reactions, message_from_row};
use super::message_write::write_reaction_at;
use super::schema::MESSAGE_COLUMNS;
use super::sql::{query_rows, sql_limit};
use crate::domain::{ChatId, MessageId, MessageItem, Reaction};
use crate::storage::Result;

const GALLERY_FILTER_SQL: &str = "(m.kind_json LIKE '{\"Image\"%' OR m.kind_json LIKE '{\"Video\"%' OR m.kind_json LIKE '{\"Document\"%' OR m.link_preview_json IS NOT NULL OR m.kind_json LIKE '%.%') AND m.view_once = 0";

pub(super) fn set_reaction(
    store: &SqliteChatStore,
    chat: &ChatId,
    id: &MessageId,
    reaction: &Reaction,
) -> Result<bool> {
    set_reaction_at(store, chat, id, reaction, 0)
}

pub(super) fn set_reaction_at(
    store: &SqliteChatStore,
    chat: &ChatId,
    id: &MessageId,
    reaction: &Reaction,
    ts: i64,
) -> Result<bool> {
    store.with_tx(|tx| {
        let exists = tx
            .prepare_cached("SELECT 1 FROM messages WHERE chat_id = ?1 AND id = ?2")?
            .exists([&chat.0, &id.0])?;
        if !exists {
            return Ok(false);
        }
        if ts > 0 {
            let existing_ts: Option<i64> = tx
                .prepare_cached(
                    "SELECT timestamp FROM message_reactions
                     WHERE chat_id = ?1 AND message_id = ?2 AND sender_id = ?3",
                )?
                .query_row([&chat.0, &id.0, &reaction.sender_id.0], |row| row.get(0))
                .optional()?;
            if existing_ts.is_some_and(|existing| existing > ts) {
                return Ok(false);
            }
        }
        if reaction.emoji.is_empty() {
            if ts > 0 {
                tx.execute(
                    "INSERT INTO message_reactions
                         (chat_id, message_id, sender_id, emoji, sender_name, timestamp)
                     VALUES (?1, ?2, ?3, '', NULL, ?4)
                     ON CONFLICT (chat_id, message_id, sender_id)
                     DO UPDATE SET emoji = '', sender_name = NULL, timestamp = excluded.timestamp",
                    params![&chat.0, &id.0, &reaction.sender_id.0, ts],
                )?;
            } else {
                tx.execute(
                    "DELETE FROM message_reactions
                     WHERE chat_id = ?1 AND message_id = ?2 AND sender_id = ?3",
                    [&chat.0, &id.0, &reaction.sender_id.0],
                )?;
            }
        } else {
            write_reaction_at(tx, chat, id, reaction, ts)?;
        }
        Ok(true)
    })
}

pub(super) fn set_starred(
    store: &SqliteChatStore,
    chat: &ChatId,
    id: &MessageId,
    starred: bool,
) -> Result<bool> {
    store.update_message_column("starred", chat, id, starred)
}

pub(super) fn set_message_kept(
    store: &SqliteChatStore,
    chat: &ChatId,
    id: &MessageId,
    kept: bool,
) -> Result<bool> {
    store.update_message_column("kept", chat, id, kept)
}

type ViewOnceRow = (i64, String, Option<String>, Option<String>, Option<String>);

pub(super) fn strip_view_once_caption(kind_json: &str) -> Option<String> {
    let mut kind: crate::domain::MessageKind = serde_json::from_str(kind_json).ok()?;
    let changed = match &mut kind {
        crate::domain::MessageKind::Text(text) if !text.is_empty() => {
            text.clear();
            true
        }
        crate::domain::MessageKind::Image { caption, .. }
        | crate::domain::MessageKind::Video { caption, .. }
        | crate::domain::MessageKind::Document { caption, .. }
        | crate::domain::MessageKind::GroupInvite { caption, .. } => caption.take().is_some(),
        _ => false,
    };
    changed.then(|| serde_json::to_string(&kind).ok()).flatten()
}

const SCRUB_VIEW_ONCE_SQL: &str = "UPDATE messages
     SET view_once_opened = 1,
         kind_json = COALESCE(?2, kind_json),
         raw_proto = NULL,
         media_local_path = NULL,
         media_thumbnail_path = NULL,
         media_status_json = '\"DeletedPermanently\"',
         media_sha256 = NULL,
         link_preview_json = NULL
     WHERE row_id = ?1";

pub(super) fn scrub_view_once_in_tx(
    tx: &Transaction<'_>,
    chat: &ChatId,
    id: &MessageId,
    now: i64,
) -> Result<(bool, Vec<(ChatId, MessageId)>)> {
    let row: Option<ViewOnceRow> = tx
        .prepare_cached(
            "SELECT row_id, kind_json, media_local_path, media_thumbnail_path, link_preview_json
             FROM messages WHERE chat_id = ?1 AND id = ?2",
        )?
        .query_row([&chat.0, &id.0], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?))
        })
        .optional()?;
    let Some((row_id, kind_json, local, thumb, link)) = row else {
        return Ok((false, Vec::new()));
    };
    let files = super::pending_files::collect_message_delete_files(&kind_json, local.as_deref(), thumb.as_deref(), link.as_deref());
    let stripped = strip_view_once_caption(&kind_json);
    tx.prepare_cached(SCRUB_VIEW_ONCE_SQL)?.execute(params![row_id, stripped])?;
    tx.prepare_cached("DELETE FROM messages_fts WHERE rowid = ?1")?.execute([row_id])?;
    let stub = super::messages::wipe_cutoffs::view_once_stub_preview(&kind_json);
    let redacted = super::messages::wipe_cutoffs::redact_replies_and_drafts_in_tx(tx, &chat.0, &id.0, stub)?;
    if !files.is_empty() {
        super::pending_files::queue_unreferenced_files(tx, &files, now)?;
    }
    Ok((true, redacted))
}

const OPEN_VIEW_ONCE_SQL: &str = "UPDATE messages
     SET view_once_opened = 1,
         kind_json = COALESCE(?2, kind_json),
         raw_proto = NULL,
         media_thumbnail_path = NULL,
         media_sha256 = NULL,
         link_preview_json = NULL
     WHERE row_id = ?1";

pub(super) fn mark_view_once_opened_collecting_quotes(
    store: &SqliteChatStore,
    chat: &ChatId,
    id: &MessageId,
) -> Result<(bool, Vec<(ChatId, MessageId)>)> {
    let now = store.query_now();
    store.with_tx(|tx| {
        let row: Option<(i64, String, Option<String>, Option<String>)> = tx
            .prepare_cached(
                "SELECT row_id, kind_json, media_thumbnail_path, link_preview_json
                 FROM messages WHERE chat_id = ?1 AND id = ?2",
            )?
            .query_row([&chat.0, &id.0], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
            })
            .optional()?;
        let Some((row_id, kind_json, thumb, link)) = row else {
            return Ok((false, Vec::new()));
        };
        let files = super::pending_files::collect_message_delete_files(&kind_json, None, thumb.as_deref(), link.as_deref());
        let stripped = strip_view_once_caption(&kind_json);
        tx.prepare_cached(OPEN_VIEW_ONCE_SQL)?.execute(params![row_id, stripped])?;
        tx.prepare_cached("DELETE FROM messages_fts WHERE rowid = ?1")?.execute([row_id])?;
        let stub = super::messages::wipe_cutoffs::view_once_stub_preview(&kind_json);
        let redacted = super::messages::wipe_cutoffs::redact_replies_and_drafts_in_tx(tx, &chat.0, &id.0, stub)?;
        if !files.is_empty() {
            super::pending_files::queue_unreferenced_files(tx, &files, now)?;
        }
        Ok((true, redacted))
    })
}

pub(super) fn mark_view_once_opened(store: &SqliteChatStore, chat: &ChatId, id: &MessageId) -> Result<bool> {
    mark_view_once_opened_collecting_quotes(store, chat, id).map(|(changed, _)| changed)
}

pub(super) fn scrub_view_once_media_collecting_quotes(
    store: &SqliteChatStore,
    chat: &ChatId,
    id: &MessageId,
) -> Result<(bool, Vec<(ChatId, MessageId)>)> {
    let now = store.query_now();
    store.with_tx(|tx| scrub_view_once_in_tx(tx, chat, id, now))
}

pub(super) fn scrub_view_once_media(store: &SqliteChatStore, chat: &ChatId, id: &MessageId) -> Result<bool> {
    scrub_view_once_media_collecting_quotes(store, chat, id).map(|(changed, _)| changed)
}

pub(super) fn scrub_opened_view_once_messages(store: &SqliteChatStore) -> Result<usize> {
    let now = store.query_now();
    store.with_tx(|tx| {
        type ScrubVoRow = (i64, String, String, String, Option<String>, Option<String>, Option<String>);
        let rows: Vec<ScrubVoRow> = {
            let mut stmt = tx.prepare_cached(
                "SELECT row_id, chat_id, id, kind_json, media_local_path, media_thumbnail_path, link_preview_json
                 FROM messages
                 WHERE view_once = 1
                   AND (view_once_opened = 1 OR (outgoing = 1 AND receipt NOT IN ('\"Pending\"', '\"Failed\"')))
                   AND (
                       raw_proto IS NOT NULL OR media_local_path IS NOT NULL
                       OR media_thumbnail_path IS NOT NULL OR media_sha256 IS NOT NULL
                       OR link_preview_json IS NOT NULL
                       OR (media_status_json IS NOT NULL AND media_status_json != '\"DeletedPermanently\"')
                       OR (json_extract(kind_json, '$.Text') IS NOT NULL AND json_extract(kind_json, '$.Text') != '')
                       OR json_extract(kind_json, '$.Image.caption') IS NOT NULL
                       OR json_extract(kind_json, '$.Video.caption') IS NOT NULL
                       OR json_extract(kind_json, '$.Document.caption') IS NOT NULL
                       OR json_extract(kind_json, '$.GroupInvite.caption') IS NOT NULL
                       OR EXISTS(SELECT 1 FROM messages_fts WHERE rowid = messages.row_id)
                   )",
            )?;
            let mapped = stmt.query_map([], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?, row.get(5)?, row.get(6)?))
            })?;
            mapped.collect::<rusqlite::Result<_>>()?
        };
        if rows.is_empty() {
            return Ok(0);
        }
        let mut files = Vec::new();
        for (row_id, chat_id, id, kind_json, local, thumb, link) in &rows {
            files.extend(super::pending_files::collect_message_delete_files(kind_json, local.as_deref(), thumb.as_deref(), link.as_deref()));
            let stripped = strip_view_once_caption(kind_json);
            tx.prepare_cached(SCRUB_VIEW_ONCE_SQL)?.execute(params![row_id, stripped])?;
            tx.prepare_cached("DELETE FROM messages_fts WHERE rowid = ?1")?.execute([row_id])?;
            let stub = super::messages::wipe_cutoffs::view_once_stub_preview(kind_json);
            super::messages::wipe_cutoffs::redact_replies_to_view_once_in_tx(tx, chat_id, id, stub)?;
        }
        if !files.is_empty() {
            super::pending_files::queue_unreferenced_files(tx, &files, now)?;
        }
        Ok(rows.len())
    })
}

pub(super) fn set_raw_message(
    store: &SqliteChatStore,
    chat: &ChatId,
    id: &MessageId,
    raw: &[u8],
) -> Result<bool> {
    let changed = store
        .conn()
        .prepare_cached(
            "UPDATE messages SET raw_proto = ?3
             WHERE chat_id = ?1 AND id = ?2 AND deleted = 0 AND view_once_opened = 0",
        )?
        .execute(params![chat.0, id.0, raw])?;
    Ok(changed > 0)
}

pub(super) fn get_raw_message(
    store: &SqliteChatStore,
    chat: &ChatId,
    id: &MessageId,
) -> Result<Option<Vec<u8>>> {
    let raw: Option<Option<Vec<u8>>> = store
        .read_conn()
        .prepare_cached("SELECT raw_proto FROM messages WHERE chat_id = ?1 AND id = ?2")?
        .query_row([&chat.0, &id.0], |row| row.get(0))
        .optional()?;
    Ok(raw.flatten())
}

pub(super) fn set_message_secret(
    store: &SqliteChatStore,
    chat: &ChatId,
    id: &MessageId,
    secret: &[u8],
) -> Result<bool> {
    let changed = store.conn().execute(
        "INSERT INTO message_secrets (chat_id, message_id, secret) VALUES (?1, ?2, ?3)
         ON CONFLICT (chat_id, message_id) DO UPDATE SET secret = excluded.secret",
        params![&chat.0, &id.0, secret],
    )?;
    Ok(changed > 0)
}

pub(super) fn get_message_secret(
    store: &SqliteChatStore,
    chat: &ChatId,
    id: &MessageId,
) -> Result<Option<Vec<u8>>> {
    let secret: Option<Vec<u8>> = store
        .read_conn()
        .prepare_cached(
            "SELECT secret FROM message_secrets WHERE chat_id = ?1 AND message_id = ?2",
        )?
        .query_row([&chat.0, &id.0], |row| row.get(0))
        .optional()?;
    Ok(secret)
}

pub(super) fn upsert_lid_pn(store: &SqliteChatStore, lid: &str, pn: &str) -> Result<()> {
    store
        .conn()
        .prepare_cached(
            "INSERT INTO lid_pn_map (lid, pn) VALUES (?1, ?2)
             ON CONFLICT(lid) DO UPDATE SET pn = excluded.pn",
        )?
        .execute(params![lid, pn])?;
    Ok(())
}

pub(super) fn upsert_lid_pn_batch(
    store: &SqliteChatStore,
    pairs: &[(String, String)],
) -> Result<()> {
    if pairs.is_empty() {
        return Ok(());
    }
    store.with_tx(|tx| {
        let mut stmt = tx.prepare_cached(
            "INSERT INTO lid_pn_map (lid, pn) VALUES (?1, ?2)
             ON CONFLICT(lid) DO UPDATE SET pn = excluded.pn",
        )?;
        for (lid, pn) in pairs {
            stmt.execute(params![lid, pn])?;
        }
        Ok(())
    })
}

pub(super) fn load_lid_pn_map(store: &SqliteChatStore) -> Result<Vec<(String, String)>> {
    let conn = store.read_conn();
    let mut stmt = conn.prepare_cached("SELECT lid, pn FROM lid_pn_map")?;
    let rows = stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

pub(super) fn set_wire_sender(
    store: &SqliteChatStore,
    chat: &ChatId,
    id: &MessageId,
    sender: &str,
) -> Result<bool> {
    store.update_message_column("wire_sender", chat, id, sender)
}

pub(super) fn get_wire_sender(
    store: &SqliteChatStore,
    chat: &ChatId,
    id: &MessageId,
) -> Result<Option<String>> {
    let sender: Option<Option<String>> = store
        .read_conn()
        .prepare_cached("SELECT wire_sender FROM messages WHERE chat_id = ?1 AND id = ?2")?
        .query_row([&chat.0, &id.0], |row| row.get(0))
        .optional()?;
    Ok(sender.flatten())
}

pub(super) fn list_chat_gallery(
    store: &SqliteChatStore,
    chat: &ChatId,
    limit: usize,
) -> Result<Vec<MessageItem>> {
    if limit == 0 {
        return Ok(Vec::new());
    }
    let conn = store.read_conn();
    let now = store.query_now();
    let filter = not_expired_sql("m.", now);
    let batch = 256usize;
    let mut out = Vec::new();
    let mut before: Option<(i64, i64, String)> = None;
    loop {
        let rows = match &before {
            Some((timestamp, seq, id)) => query_rows(
                &conn,
                &format!(
                    "SELECT {MESSAGE_COLUMNS} FROM messages m
                     WHERE m.chat_id = ?1 AND m.deleted = 0
                       AND (m.timestamp, m.seq, m.id) < (?2, ?3, ?4)
                       AND {GALLERY_FILTER_SQL} AND {filter}
                     ORDER BY m.timestamp DESC, m.seq DESC, m.id DESC LIMIT ?5"
                ),
                params![chat.0, timestamp, seq, id, sql_limit(batch)],
                message_from_row,
            )?,
            None => query_rows(
                &conn,
                &format!(
                    "SELECT {MESSAGE_COLUMNS} FROM messages m
                     WHERE m.chat_id = ?1 AND m.deleted = 0 AND {GALLERY_FILTER_SQL}
                       AND {filter}
                     ORDER BY m.timestamp DESC, m.seq DESC, m.id DESC LIMIT ?2"
                ),
                params![chat.0, sql_limit(batch)],
                message_from_row,
            )?,
        };
        if rows.is_empty() {
            break;
        }
        let fetched = rows.len();
        if let Some(last) = rows.last() {
            before = Some((last.timestamp, last.seq, last.id.0.clone()));
        }
        for message in rows {
            if !message_in_gallery(&message) {
                continue;
            }
            out.push(message);
            if out.len() >= limit {
                attach_reactions(&conn, &mut out)?;
                super::labels::attach_message_labels(&conn, &mut out)?;
                super::message_query::hide_expired_quotes(&conn, &mut out, now)?;
                return Ok(out);
            }
        }
        if fetched < batch {
            break;
        }
    }
    attach_reactions(&conn, &mut out)?;
    super::labels::attach_message_labels(&conn, &mut out)?;
    super::message_query::hide_expired_quotes(&conn, &mut out, now)?;
    Ok(out)
}

pub(super) fn find_message_on_or_after(
    store: &SqliteChatStore,
    chat: &ChatId,
    timestamp: i64,
) -> Result<Option<MessageId>> {
    let conn = store.read_conn();
    let filter = not_expired_sql("", store.query_now());
    let after: Option<String> = conn
        .prepare_cached(&format!(
            "SELECT id FROM messages
             WHERE chat_id = ?1 AND deleted = 0 AND timestamp >= ?2 AND {filter}
             ORDER BY timestamp ASC, seq ASC, id ASC LIMIT 1"
        ))?
        .query_row(params![chat.0, timestamp], |row| row.get(0))
        .optional()?;
    if let Some(id) = after {
        return Ok(Some(MessageId(id)));
    }
    let before: Option<String> = conn
        .prepare_cached(&format!(
            "SELECT id FROM messages
             WHERE chat_id = ?1 AND deleted = 0 AND timestamp < ?2 AND {filter}
             ORDER BY timestamp DESC, seq DESC, id DESC LIMIT 1"
        ))?
        .query_row(params![chat.0, timestamp], |row| row.get(0))
        .optional()?;
    Ok(before.map(MessageId))
}

#[cfg(test)]
mod tests {
    use crate::domain::*;
    use crate::storage::sqlite::test_support::*;
    #[test]
    fn lid_map_and_wire_sender_persist_survive_upsert_and_merge() {
        let store = store();
        let pn = ChatId::new("1555@s.whatsapp.net");
        let lid = ChatId::new("123@lid");
        store.upsert_chat(&chat("1555@s.whatsapp.net", 10)).unwrap();
        store.upsert_chat(&chat("123@lid", 20)).unwrap();

        let mut target_msg = text("dup", 20, "target");
        target_msg.chat_id = pn.clone();
        target_msg.sender_id = UserId::new(pn.as_str());
        target_msg.outgoing = false;
        store.upsert_message(&target_msg).unwrap();
        assert_eq!(store.get_wire_sender(&pn, &m("dup")).unwrap(), None);

        let mut source_msg = text("dup", 20, "source");
        source_msg.chat_id = lid.clone();
        source_msg.sender_id = UserId::new(lid.as_str());
        source_msg.outgoing = false;
        store.upsert_message(&source_msg).unwrap();
        assert!(store.set_wire_sender(&lid, &m("dup"), "123@lid").unwrap());

        let mut kept = text("m1", 5, "hello");
        kept.chat_id = pn.clone();
        store.upsert_message(&kept).unwrap();
        assert!(store.set_wire_sender(&pn, &m("m1"), "999@lid").unwrap());
        kept.starred = true;
        store.upsert_message(&kept).unwrap();
        assert_eq!(
            store.get_wire_sender(&pn, &m("m1")).unwrap(),
            Some("999@lid".to_owned())
        );

        store.merge_chat_atomic(&lid, &pn).unwrap().unwrap();
        assert_eq!(
            store.get_wire_sender(&pn, &m("dup")).unwrap(),
            Some("123@lid".to_owned())
        );

        store
            .upsert_lid_pn("123@lid", "1555@s.whatsapp.net")
            .unwrap();
        store
            .upsert_lid_pn("456@lid", "1666@s.whatsapp.net")
            .unwrap();
        let mut map = store.load_lid_pn_map().unwrap();
        map.sort();
        assert_eq!(
            map,
            vec![
                ("123@lid".to_owned(), "1555@s.whatsapp.net".to_owned()),
                ("456@lid".to_owned(), "1666@s.whatsapp.net".to_owned()),
            ]
        );

        store.clear_account_data().unwrap();
        assert!(store.load_lid_pn_map().unwrap().is_empty());
        assert_eq!(store.get_wire_sender(&pn, &m("m1")).unwrap(), None);
        assert_eq!(store.get_wire_sender(&pn, &m("dup")).unwrap(), None);
    }
    #[test]
    fn reactions_add_replace_remove() {
        let store = store();
        let item = text("1", 1, "hi");
        store.upsert_message(&item).unwrap();
        let set = |r: Reaction| store.set_reaction(&c(), &m("1"), &r).unwrap();
        let current = || store.get_message(&c(), &m("1")).unwrap().unwrap().reactions;

        assert!(set(reaction("a", "👍")));
        assert!(set(reaction("b", "🎉")));
        assert!(set(reaction("a", "❤️")));
        assert_eq!(current(), [reaction("a", "❤️"), reaction("b", "🎉")]);
        assert!(set(reaction("a", "")));
        assert_eq!(current(), [reaction("b", "🎉")]);
        assert!(
            !store
                .set_reaction(&c(), &m("none"), &reaction("a", "👍"))
                .unwrap()
        );

        let mut merged = item.clone();
        merged.reactions = vec![reaction("z", "🔥"), reaction("b", "")];
        store.upsert_message(&merged).unwrap();
        assert_eq!(current(), [reaction("z", "🔥")]);
        set(reaction("b", "🎉"));
        let mut replaced = item;
        replaced.reactions = vec![reaction("y", "👀")];
        store.replace_message(&replaced).unwrap();
        assert_eq!(current(), [reaction("y", "👀")]);
        assert!(store.delete_message(&c(), &m("1")).unwrap());
        assert_eq!(count(&store, "message_reactions"), 0);
    }
    #[test]
    fn lid_pn_batch_upserts_and_overwrites_pairs() {
        let store = store();
        store
            .upsert_lid_pn_batch(&[
                ("1@lid".to_owned(), "1555@s.whatsapp.net".to_owned()),
                ("2@lid".to_owned(), "1666@s.whatsapp.net".to_owned()),
            ])
            .unwrap();
        store
            .upsert_lid_pn_batch(&[
                ("1@lid".to_owned(), "1777@s.whatsapp.net".to_owned()),
                ("3@lid".to_owned(), "1888@s.whatsapp.net".to_owned()),
            ])
            .unwrap();
        let mut map = store.load_lid_pn_map().unwrap();
        map.sort();
        assert_eq!(
            map,
            vec![
                ("1@lid".to_owned(), "1777@s.whatsapp.net".to_owned()),
                ("2@lid".to_owned(), "1666@s.whatsapp.net".to_owned()),
                ("3@lid".to_owned(), "1888@s.whatsapp.net".to_owned()),
            ]
        );
        store.upsert_lid_pn_batch(&[]).unwrap();
    }
    #[test]
    fn raw_message_and_star_survive_upsert() {
        let store = store();
        let mut item = text("1", 1, "hi");
        assert!(!store.set_raw_message(&c(), &m("1"), &[1]).unwrap());
        store.upsert_message(&item).unwrap();
        assert_eq!(store.get_raw_message(&c(), &m("1")).unwrap(), None);
        assert!(store.set_raw_message(&c(), &m("1"), &[0, 255, 7]).unwrap());
        item.starred = true;
        store.upsert_message(&item).unwrap();
        assert_eq!(
            store.get_raw_message(&c(), &m("1")).unwrap(),
            Some(vec![0, 255, 7])
        );
        assert_eq!(store.get_raw_message(&c(), &m("none")).unwrap(), None);

        assert!(store.set_starred(&c(), &m("1"), false).unwrap());
        assert!(!store.get_message(&c(), &m("1")).unwrap().unwrap().starred);
        assert!(!store.set_starred(&c(), &m("none"), true).unwrap());
    }
    #[test]
    fn batched_reactions_preserve_order_across_large_page() {
        let store = store();
        let mut expected = Vec::new();
        let mut batch = Vec::new();
        for i in 0..60 {
            let id = format!("m{i:02}");
            let mut item = text(&id, i as i64 + 1, &id);
            item.reactions = if i % 7 == 0 {
                vec![
                    reaction("a", "👍"),
                    reaction("b", "🎉"),
                    reaction("c", "🔥"),
                ]
            } else if i % 3 == 0 {
                vec![reaction("b", "🎉"), reaction("a", "👍")]
            } else {
                Vec::new()
            };
            expected.push((id, item.reactions.clone()));
            batch.push(item);
        }
        store.upsert_messages(&batch).unwrap();
        let page = store.list_messages(&c(), None, 60).unwrap();
        assert_eq!(page.len(), 60);
        for message in page {
            let (_, reactions) = expected
                .iter()
                .find(|(id, _)| id == message.id.as_str())
                .unwrap();
            assert_eq!(&message.reactions, reactions, "{}", message.id.0);
        }
    }
    #[test]
    fn message_secrets_follow_merge_and_disappear_on_delete_and_wipe() {
        let store = store();
        let secret = vec![9u8; 32];
        store.upsert_chat(&chat("c", 1)).unwrap();
        store.upsert_message(&text("m1", 1, "hello")).unwrap();
        assert!(store.set_message_secret(&c(), &m("m1"), &secret).unwrap());
        assert_eq!(
            store.get_message_secret(&c(), &m("m1")).unwrap(),
            Some(secret.clone())
        );
        assert!(
            store
                .set_message_secret(&c(), &m("m1"), &[1u8; 32])
                .unwrap()
        );
        assert_eq!(
            store.get_message_secret(&c(), &m("m1")).unwrap(),
            Some(vec![1u8; 32])
        );

        assert!(store.delete_chat(&c()).unwrap());
        assert_eq!(store.get_message_secret(&c(), &m("m1")).unwrap(), None);

        let from = ChatId::new("from");
        let into = ChatId::new("into");
        let mut from_chat = chat("from", 5);
        from_chat.id = from.clone();
        let mut into_chat = chat("into", 1);
        into_chat.id = into.clone();
        store.upsert_chat(&from_chat).unwrap();
        store.upsert_chat(&into_chat).unwrap();
        let mut message = text("m2", 5, "move me");
        message.chat_id = from.clone();
        store.upsert_message(&message).unwrap();
        store.set_message_secret(&from, &m("m2"), &secret).unwrap();
        assert!(store.merge_chat_atomic(&from, &into).unwrap().is_some());
        assert_eq!(store.get_message_secret(&from, &m("m2")).unwrap(), None);
        assert_eq!(
            store.get_message_secret(&into, &m("m2")).unwrap(),
            Some(secret.clone())
        );

        store.set_message_secret(&into, &m("m2"), &secret).unwrap();
        store.clear_account_data().unwrap();
        assert_eq!(store.get_message_secret(&into, &m("m2")).unwrap(), None);
        assert_eq!(count(&store, "message_secrets"), 0);
    }
    #[test]
    fn list_chat_gallery_returns_media_docs_and_links_newest_first() {
        let store = store();
        let mut image = text("img", 100, "photo");
        image.kind = MessageKind::Image {
            media: MediaMeta::default(),
            caption: Some("look".into()),
        };
        let mut video = text("vid", 200, "video");
        video.kind = MessageKind::Video {
            media: MediaMeta {
                mime_type: "video/mp4".into(),
                ..MediaMeta::default()
            },
            caption: None,
            duration_secs: Some(4),
            gif_playback: false,
            ptv: false,
        };
        let mut doc = text("doc", 300, "report.pdf");
        doc.kind = MessageKind::Document {
            media: MediaMeta::default(),
            file_name: "report.pdf".into(),
            caption: None,
        };
        let link = text("link", 400, "see https://example.com/news today");
        let mut preview = text("preview", 500, "https://preview.test");
        preview.link_preview = Some(LinkPreview {
            url: "https://preview.test/article".into(),
            title: Some("Preview".into()),
            description: None,
            canonical_url: None,
            thumbnail_path: None,
        });
        let plain = text("plain", 600, "just words");
        let mut deleted = text("deleted", 700, "https://deleted.test");
        deleted.kind = MessageKind::Image {
            media: MediaMeta::default(),
            caption: None,
        };
        deleted.deleted = true;
        let mut other = text("other", 800, "https://other.test");
        other.chat_id = ChatId::new("other");
        store
            .upsert_messages(&[image, video, doc, link, preview, plain, deleted, other])
            .unwrap();
        let gallery = store.list_chat_gallery(&c(), 10).unwrap();
        assert_eq!(ids(&gallery), ["preview", "link", "doc", "vid", "img"]);
        assert_eq!(
            ids(&store.list_chat_gallery(&c(), 2).unwrap()),
            ["preview", "link"]
        );
        assert!(store.list_chat_gallery(&c(), 0).unwrap().is_empty());
        assert!(
            store
                .list_chat_gallery(&ChatId::new("missing"), 10)
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn list_chat_gallery_with_limit_does_not_duplicate_label_ids() {
        let store = store();
        store.upsert_chat(&chat("c", 10)).unwrap();
        let mut first = image("img1", "one");
        first.timestamp = 100;
        let mut second = image("img2", "two");
        second.timestamp = 200;
        store.upsert_messages(&[first, second]).unwrap();
        store.set_message_label(&c(), &m("img1"), "work", true).unwrap();
        store.set_message_label(&c(), &m("img2"), "work", true).unwrap();
        let limited = store.list_chat_gallery(&c(), 1).unwrap();
        assert_eq!(ids(&limited), ["img2"]);
        assert_eq!(limited[0].label_ids, vec!["work".to_owned()]);
    }
}
