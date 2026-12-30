use super::SqliteChatStore;
use rusqlite::{Connection, OptionalExtension, Row, params};

use super::labels::attach_label_ids;
use super::schema::{CHAT_BASE_COLUMNS, CHAT_COLUMNS};
use super::sql::{from_json_opt, path_text, query_rows, to_json};
use crate::domain::{ChatFilter, ChatId, ChatPin, ChatNotify, ChatSummary, MediaPreview, MessageId};
use crate::storage::Result;

pub(super) fn upsert_chat(store: &SqliteChatStore, chat: &ChatSummary) -> Result<()> {
    write_chat(&store.conn(), chat)
}

pub(super) fn list_chats(store: &SqliteChatStore, filter: ChatFilter) -> Result<Vec<ChatSummary>> {
    let conn = store.read_conn();
    let mut chats = match &filter {
        ChatFilter::All => {
            let sql = format!(
                "SELECT {CHAT_BASE_COLUMNS} FROM chats WHERE archived = 0 AND is_locked = 0
                 ORDER BY pinned DESC, last_message_ts DESC, id"
            );
            query_rows(&conn, &sql, [], chat_from_base_row)?
        }
        ChatFilter::Unread => {
            let sql = format!(
                "SELECT {CHAT_BASE_COLUMNS} FROM chats
                 WHERE archived = 0 AND is_locked = 0 AND unread_count > 0
                 ORDER BY pinned DESC, last_message_ts DESC, id"
            );
            query_rows(&conn, &sql, [], chat_from_base_row)?
        }
        ChatFilter::Groups => {
            let sql = format!(
                "SELECT {CHAT_BASE_COLUMNS} FROM chats
                 WHERE archived = 0 AND is_locked = 0 AND kind = '\"Group\"'
                 ORDER BY pinned DESC, last_message_ts DESC, id"
            );
            query_rows(&conn, &sql, [], chat_from_base_row)?
        }
        ChatFilter::Archived => {
            let sql = format!(
                "SELECT {CHAT_BASE_COLUMNS} FROM chats WHERE archived = 1 AND is_locked = 0
                 ORDER BY pinned DESC, last_message_ts DESC, id"
            );
            query_rows(&conn, &sql, [], chat_from_base_row)?
        }
        ChatFilter::Favorites => {
            let sql = format!(
                "SELECT {CHAT_BASE_COLUMNS} FROM chats
                 WHERE is_favorite = 1 AND archived = 0 AND is_locked = 0
                 ORDER BY pinned DESC, last_message_ts DESC, id"
            );
            query_rows(&conn, &sql, [], chat_from_base_row)?
        }
        ChatFilter::Locked => {
            let sql = format!(
                "SELECT {CHAT_BASE_COLUMNS} FROM chats WHERE is_locked = 1
                 ORDER BY pinned DESC, last_message_ts DESC, id"
            );
            query_rows(&conn, &sql, [], chat_from_base_row)?
        }
        ChatFilter::Label(label_id) => {
            let sql = format!(
                "SELECT {CHAT_BASE_COLUMNS} FROM chats
                 WHERE id IN (SELECT chat_id FROM chat_labels WHERE label_id = ?1)
                   AND archived = 0 AND is_locked = 0
                 ORDER BY pinned DESC, last_message_ts DESC, id"
            );
            query_rows(&conn, &sql, [label_id.as_str()], chat_from_base_row)?
        }
    };
    attach_chat_extras(&conn, &mut chats)?;
    super::expiry::refresh_chat_previews(&conn, &mut chats, store.query_now())?;
    if matches!(filter, ChatFilter::Unread) {
        chats.retain(|chat| chat.unread_count > 0);
    }
    attach_label_ids(&conn, &mut chats)?;
    Ok(chats)
}

pub(super) fn get_chat(store: &SqliteChatStore, chat: &ChatId) -> Result<Option<ChatSummary>> {
    let conn = store.read_conn();
    let sql = format!("SELECT {CHAT_BASE_COLUMNS} FROM chats WHERE id = ?1");
    let mut chats = query_rows(&conn, &sql, [&chat.0], chat_from_base_row)?;
    attach_chat_extras(&conn, &mut chats)?;
    super::expiry::refresh_chat_previews(&conn, &mut chats, store.query_now())?;
    attach_label_ids(&conn, &mut chats)?;
    Ok(chats.pop())
}

pub(super) fn delete_chat(store: &SqliteChatStore, chat: &ChatId) -> Result<bool> {
    delete_chat_collecting_quotes(store, chat).map(|(deleted, _)| deleted)
}

pub(super) fn delete_chat_collecting_quotes(
    store: &SqliteChatStore,
    chat: &ChatId,
) -> Result<(bool, Vec<(ChatId, MessageId)>)> {
    let now = store.query_now();
    store.with_tx(|tx| {
        let mut files = Vec::new();
        {
            let mut stmt = tx.prepare_cached(
                "SELECT kind_json, media_local_path, media_thumbnail_path, link_preview_json
                 FROM messages WHERE chat_id = ?1",
            )?;
            let rows = stmt.query_map([&chat.0], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, Option<String>>(1)?,
                    row.get::<_, Option<String>>(2)?,
                    row.get::<_, Option<String>>(3)?,
                ))
            })?;
            for row in rows {
                let (kind_json, local, thumb, link) = row?;
                files.extend(super::pending_files::collect_message_delete_files(
                    &kind_json,
                    local.as_deref(),
                    thumb.as_deref(),
                    link.as_deref(),
                ));
            }
        }
        tx.execute(
            "DELETE FROM pending_mutations WHERE chat_id = ?1",
            [&chat.0],
        )?;
        tx.execute("DELETE FROM message_secrets WHERE chat_id = ?1", [&chat.0])?;
        tx.execute(
            "DELETE FROM message_reactions WHERE chat_id = ?1",
            [&chat.0],
        )?;
        tx.execute("DELETE FROM message_receipts WHERE chat_id = ?1", [&chat.0])?;
        tx.execute("DELETE FROM chat_labels WHERE chat_id = ?1", [&chat.0])?;
        tx.execute("DELETE FROM favorite_chats WHERE chat_id = ?1", [&chat.0])?;
        tx.execute(
            "DELETE FROM deferred_chat_flags WHERE chat_id = ?1",
            [&chat.0],
        )?;
        tx.execute("DELETE FROM drafts WHERE chat_id = ?1", [&chat.0])?;
        tx.execute("DELETE FROM scheduled_messages WHERE chat_id = ?1", [&chat.0])?;
        tx.execute(
            "DELETE FROM incoming_scheduled_envelopes WHERE chat_id = ?1",
            [&chat.0],
        )?;
        tx.execute(
            "DELETE FROM pending_scheduled_reveals WHERE chat_id = ?1",
            [&chat.0],
        )?;
        tx.execute(
            "DELETE FROM pending_read_receipts WHERE chat_id = ?1",
            [&chat.0],
        )?;
        tx.execute(
            "DELETE FROM pending_unread_marks WHERE chat_id = ?1",
            [&chat.0],
        )?;
        tx.execute(
            "DELETE FROM community_comments WHERE chat_id = ?1",
            [&chat.0],
        )?;
        tx.execute("DELETE FROM offline_queue WHERE chat_id = ?1", [&chat.0])?;
        tx.execute(
            "DELETE FROM deleted_message_tombstones WHERE chat_id = ?1",
            [&chat.0],
        )?;
        tx.execute(
            "DELETE FROM expired_message_tombstones WHERE chat_id = ?1",
            [&chat.0],
        )?;
        tx.execute("DELETE FROM chat_themes WHERE chat_id = ?1", [&chat.0])?;
        tx.execute("DELETE FROM message_labels WHERE chat_id = ?1", [&chat.0])?;
        tx.execute("DELETE FROM groups WHERE id = ?1", [&chat.0])?;
        tx.execute("DELETE FROM messages WHERE chat_id = ?1", [&chat.0])?;
        let redacted = super::messages::wipe_cutoffs::redact_cross_chat_replies_for_chat_in_tx(
            tx,
            &chat.0,
            "This message was deleted",
        )?;
        if !files.is_empty() {
            super::pending_files::queue_unreferenced_files(tx, &files, now)?;
        }
        Ok((tx.execute("DELETE FROM chats WHERE id = ?1", [&chat.0])? > 0, redacted))
    })
}

pub(super) fn clear_messages_before(
    store: &SqliteChatStore,
    chat: &ChatId,
    up_to_ts: i64,
    delete_starred: bool,
) -> Result<usize> {
    clear_messages_before_collecting_quotes(store, chat, up_to_ts, delete_starred)
        .map(|(count, _)| count)
}

pub(super) fn clear_messages_before_collecting_quotes(
    store: &SqliteChatStore,
    chat: &ChatId,
    up_to_ts: i64,
    delete_starred: bool,
) -> Result<(usize, Vec<(ChatId, MessageId)>)> {
    let now = store.query_now();
    store.with_tx(|tx| {
        let mut stmt = tx.prepare_cached(
            "SELECT row_id, id, kind_json, media_local_path, media_thumbnail_path, link_preview_json
             FROM messages
             WHERE chat_id = ?1 AND timestamp <= ?2 AND (?3 = 1 OR starred = 0)",
        )?;
        let rows = stmt.query_map(params![&chat.0, up_to_ts, delete_starred], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, Option<String>>(3)?,
                row.get::<_, Option<String>>(4)?,
                row.get::<_, Option<String>>(5)?,
            ))
        })?;
        let mut victims = Vec::new();
        let mut files = Vec::new();
        for row in rows {
            let (row_id, msg_id, kind_json, local, thumb, link) = row?;
            files.extend(super::pending_files::collect_message_delete_files(
                &kind_json,
                local.as_deref(),
                thumb.as_deref(),
                link.as_deref(),
            ));
            victims.push((row_id, msg_id));
        }
        drop(stmt);
        for (row_id, msg_id) in &victims {
            tx.execute(
                "DELETE FROM message_reactions WHERE chat_id = ?1 AND message_id = ?2",
                [&chat.0, msg_id],
            )?;
            tx.execute(
                "DELETE FROM message_secrets WHERE chat_id = ?1 AND message_id = ?2",
                [&chat.0, msg_id],
            )?;
            tx.execute(
                "DELETE FROM message_receipts WHERE chat_id = ?1 AND message_id = ?2",
                [&chat.0, msg_id],
            )?;
            tx.execute(
                "DELETE FROM message_labels WHERE chat_id = ?1 AND message_id = ?2",
                [&chat.0, msg_id],
            )?;
            tx.execute("DELETE FROM messages_fts WHERE rowid = ?1", [row_id])?;
            tx.execute("DELETE FROM messages WHERE row_id = ?1", [row_id])?;
        }
        if !victims.is_empty() {
            tx.execute(
                "DELETE FROM community_comments
                 WHERE chat_id = ?1
                   AND NOT EXISTS (
                       SELECT 1 FROM messages m
                       WHERE m.chat_id = community_comments.chat_id
                         AND m.id = community_comments.parent_message_id
                   )",
                [&chat.0],
            )?;
        }
        let victim_ids: std::collections::HashSet<&str> =
            victims.iter().map(|(_, id)| id.as_str()).collect();
        let mut redacted = std::collections::BTreeSet::new();
        for (_, msg_id) in &victims {
            for pair in super::messages::wipe_cutoffs::redact_replies_and_drafts_in_tx(
                tx,
                &chat.0,
                msg_id,
                "This message was deleted",
            )? {
                if !(&pair.0 == chat && victim_ids.contains(pair.1.as_str())) {
                    redacted.insert(pair);
                }
            }
        }
        if !files.is_empty() {
            super::pending_files::queue_unreferenced_files(tx, &files, now)?;
        }
        Ok((victims.len(), redacted.into_iter().collect()))
    })
}

pub(super) fn set_pinned(store: &SqliteChatStore, chat: &ChatId, pinned: bool) -> Result<bool> {
    store.update_chat_column("pinned", chat, pinned)
}

pub(super) fn set_muted_until(
    store: &SqliteChatStore,
    chat: &ChatId,
    until: Option<i64>,
) -> Result<bool> {
    store.update_chat_column("muted_until", chat, until)
}

pub(super) fn set_archived(store: &SqliteChatStore, chat: &ChatId, archived: bool) -> Result<bool> {
    store.update_chat_column("archived", chat, archived)
}

pub(super) fn set_unread_count(store: &SqliteChatStore, chat: &ChatId, count: u32) -> Result<bool> {
    let changed = if count == 0 {
        store
            .conn()
            .prepare_cached("UPDATE chats SET unread_count = 0, marked_unread = 0 WHERE id = ?1")?
            .execute([&chat.0])?
    } else {
        store
            .conn()
            .prepare_cached("UPDATE chats SET unread_count = ?2 WHERE id = ?1")?
            .execute(params![&chat.0, count])?
    };
    Ok(changed > 0)
}

pub(super) fn set_marked_unread(
    store: &SqliteChatStore,
    chat: &ChatId,
    marked: bool,
) -> Result<bool> {
    store.update_chat_column("marked_unread", chat, marked)
}

pub(super) fn is_marked_unread(store: &SqliteChatStore, chat: &ChatId) -> Result<bool> {
    Ok(store
        .read_conn()
        .prepare_cached("SELECT marked_unread FROM chats WHERE id = ?1")?
        .query_row([&chat.0], |row| row.get::<_, bool>(0))
        .optional()?
        .unwrap_or(false))
}

pub(super) fn set_chat_ephemeral(
    store: &SqliteChatStore,
    chat: &ChatId,
    secs: u32,
) -> Result<bool> {
    store.update_chat_column("ephemeral_expiration", chat, secs)
}

pub(super) fn set_chat_pinned_message(
    store: &SqliteChatStore,
    chat: &ChatId,
    id: Option<&MessageId>,
    until: Option<i64>,
) -> Result<bool> {
    let pins: Vec<ChatPin> = id
        .map(|message_id| {
            vec![ChatPin {
                message_id: message_id.clone(),
                pinned_at: 0,
                pinned_until: until,
            }]
        })
        .unwrap_or_default();
    store.with_tx(|tx| {
        tx.execute(
            "UPDATE chats SET pinned_message_id = ?2, pinned_until = ?3,
                 pinned_messages_json = ?4 WHERE id = ?1",
            params![
                chat.0,
                id.map(MessageId::as_str),
                until,
                (!pins.is_empty()).then(|| to_json(&pins)).transpose()?,
            ],
        )?;
        Ok(tx.changes() > 0)
    })
}

pub(super) fn set_chat_pinned_messages(
    store: &SqliteChatStore,
    chat: &ChatId,
    pins: &[ChatPin],
) -> Result<bool> {
    let newest = pins
        .iter()
        .max_by_key(|pin| (pin.pinned_at, pin.message_id.as_str()));
    let updated = store
        .conn()
        .prepare_cached(
            "UPDATE chats SET pinned_messages_json = ?2,
                 pinned_message_id = ?3, pinned_until = ?4 WHERE id = ?1",
        )?
        .execute(params![
            chat.0,
            (!pins.is_empty()).then(|| to_json(&pins)).transpose()?,
            newest.map(|pin| pin.message_id.as_str()),
            newest.and_then(|pin| pin.pinned_until),
        ])?;
    Ok(updated > 0)
}

pub(super) fn set_chat_notify_for(
    store: &SqliteChatStore,
    chat: &ChatId,
    notify_for: ChatNotify,
) -> Result<bool> {
    let updated = store
        .conn()
        .prepare_cached("UPDATE chats SET notify_for_json = ?2 WHERE id = ?1")?
        .execute(params![chat.0, to_json(&notify_for)?])?;
    Ok(updated > 0)
}

pub(super) fn chat_from_base_row(row: &Row<'_>) -> Result<ChatSummary> {
    Ok(ChatSummary {
        id: ChatId(row.get(0)?),
        kind: serde_json::from_str(&row.get::<_, String>(1)?)?,
        title: row.get(2)?,
        avatar_path: row.get::<_, Option<String>>(3)?.map(Into::into),
        initials: row.get(4)?,
        last_message_preview: row.get(5)?,
        last_sender: row.get(13)?,
        last_media: row
            .get::<_, Option<String>>(14)?
            .as_deref()
            .and_then(MediaPreview::parse),
        last_message_ts: row.get(6)?,
        last_message_outgoing: row.get(7)?,
        last_receipt: from_json_opt(row.get(8)?)?,
        unread_count: row.get(9)?,
        pinned: row.get(10)?,
        muted_until: row.get(11)?,
        archived: row.get(12)?,
        typing_users: Vec::new(),
        ephemeral_expiration: row.get(15)?,
        pinned_message_id: row.get::<_, Option<String>>(16)?.map(MessageId),
        pinned_until: row.get(17)?,
        favorite: row.get(18)?,
        locked: row.get(19)?,
        last_mentions: from_json_opt(row.get(20)?)?.unwrap_or_default(),
        label_ids: Vec::new(),
        notify_for: ChatNotify::All,
        pinned_messages: Vec::new(),
    })
}

pub(super) fn chat_from_row(row: &Row<'_>) -> Result<ChatSummary> {
    let mut chat = chat_from_base_row(row)?;
    chat.notify_for = parse_notify_for(row.get_ref(21)?);
    chat.pinned_messages = match row.get_ref(22)? {
        rusqlite::types::ValueRef::Text(bytes) => serde_json::from_slice(bytes)?,
        _ => Vec::new(),
    };
    Ok(chat)
}

fn parse_notify_for(value: rusqlite::types::ValueRef<'_>) -> ChatNotify {
    match value {
        rusqlite::types::ValueRef::Text(bytes) if bytes.contains(&b'H') => ChatNotify::Highlights,
        _ => ChatNotify::All,
    }
}

fn attach_chat_extras(conn: &Connection, chats: &mut [ChatSummary]) -> Result<()> {
    if chats.is_empty() {
        return Ok(());
    }
    let mut stmt = conn.prepare_cached(
        "SELECT id, notify_for_json, pinned_messages_json FROM chats
         WHERE notify_for_json != '\"All\"' OR pinned_messages_json IS NOT NULL",
    )?;
    let rows = stmt.query_map([], |row| {
        Ok((
            row.get::<_, String>(0)?,
            parse_notify_for(row.get_ref(1)?),
            row.get::<_, Option<String>>(2)?,
        ))
    })?;
    for row in rows {
        let (id, notify_for, pinned) = row?;
        let Some(chat) = chats.iter_mut().find(|chat| chat.id.0 == id) else {
            continue;
        };
        chat.notify_for = notify_for;
        if let Some(pinned) = pinned {
            chat.pinned_messages = serde_json::from_str(&pinned)?;
        }
    }
    Ok(())
}

pub(super) fn write_chat(conn: &Connection, chat: &ChatSummary) -> Result<()> {
    let sql = format!(
        "INSERT INTO chats ({CHAT_COLUMNS})
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21, ?22, ?23)
         ON CONFLICT (id) DO UPDATE SET
             kind = excluded.kind,
             title = excluded.title,
             avatar_path = excluded.avatar_path,
             initials = excluded.initials,
             last_message_preview = excluded.last_message_preview,
             last_message_ts = excluded.last_message_ts,
             last_message_outgoing = excluded.last_message_outgoing,
             last_receipt = excluded.last_receipt,
             unread_count = excluded.unread_count,
             pinned = excluded.pinned,
             muted_until = excluded.muted_until,
             archived = excluded.archived,
             last_sender = excluded.last_sender,
             last_media = excluded.last_media,
             ephemeral_expiration = excluded.ephemeral_expiration,
             pinned_message_id = excluded.pinned_message_id,
             pinned_until = excluded.pinned_until,
             is_favorite = excluded.is_favorite,
             is_locked = excluded.is_locked,
             last_mentions_json = excluded.last_mentions_json,
             notify_for_json = excluded.notify_for_json,
             pinned_messages_json = excluded.pinned_messages_json,
             marked_unread = CASE
                 WHEN excluded.unread_count = 0 THEN 0
                 ELSE chats.marked_unread
             END"
    );
    conn.prepare_cached(&sql)?.execute(params![
        chat.id.0,
        to_json(&chat.kind)?,
        chat.title,
        path_text(chat.avatar_path.as_deref())?,
        chat.initials,
        chat.last_message_preview,
        chat.last_message_ts,
        chat.last_message_outgoing,
        chat.last_receipt.as_ref().map(to_json).transpose()?,
        chat.unread_count,
        chat.pinned,
        chat.muted_until,
        chat.archived,
        chat.last_sender,
        chat.last_media.map(MediaPreview::as_str),
        chat.ephemeral_expiration,
        chat.pinned_message_id.as_ref().map(MessageId::as_str),
        chat.pinned_until,
        chat.favorite,
        chat.locked,
        (!chat.last_mentions.is_empty())
            .then(|| to_json(&chat.last_mentions))
            .transpose()?,
        to_json(&chat.notify_for)?,
        (!chat.pinned_messages.is_empty())
            .then(|| to_json(&chat.pinned_messages))
            .transpose()?,
    ])?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use crate::domain::*;
    use crate::storage::sqlite::test_support::*;
    #[test]
    fn clear_messages_before_respects_starred_and_fail_pending_outgoing() {
        let store = store();
        let cid = c();
        store.upsert_chat(&chat("c", 300)).unwrap();
        let mut m1 = text("m1", 100, "old plain");
        m1.outgoing = true;
        m1.receipt = ReceiptState::Pending;
        let mut m2 = text("m2", 150, "old starred");
        m2.receipt = ReceiptState::Read;
        m2.starred = true;
        let mut m3 = text("m3", 300, "newer");
        m3.outgoing = false;
        store.upsert_messages(&[m1, m2, m3]).unwrap();

        assert_eq!(store.fail_all_pending_outgoing().unwrap(), 1);
        assert_eq!(
            store.get_message(&cid, &m("m1")).unwrap().unwrap().receipt,
            ReceiptState::Failed
        );

        let removed = store.clear_messages_before(&cid, 200, false).unwrap();
        assert_eq!(removed, 1);
        assert!(store.get_message(&cid, &m("m1")).unwrap().is_none());
        assert!(store.get_message(&cid, &m("m2")).unwrap().is_some());
        assert!(store.get_message(&cid, &m("m3")).unwrap().is_some());
    }
    #[test]
    fn chats_round_trip_filter_and_sort() {
        let store = store();
        let mut pinned = chat("pinned", 1);
        pinned.pinned = true;
        let mut group = chat("group", 20);
        group.kind = ChatKind::Group;
        group.unread_count = 3;
        let mut archived = chat("archived", 99);
        archived.archived = true;
        archived.unread_count = 1;
        archived.kind = ChatKind::Group;
        let all = [
            chat("b", 10),
            chat("a", 10),
            pinned.clone(),
            group,
            archived,
        ];
        for item in &all {
            let mut typing = item.clone();
            typing.typing_users = vec!["x".into()];
            store.upsert_chat(&typing).unwrap();
        }

        for filter in [
            ChatFilter::All,
            ChatFilter::Unread,
            ChatFilter::Groups,
            ChatFilter::Archived,
        ] {
            let mut expected: Vec<_> = all.iter().filter(|c| filter.matches(c)).cloned().collect();
            expected.sort_by(|a, b| a.sort_key().cmp(&b.sort_key()));
            assert_eq!(
                store.list_chats(filter.clone()).unwrap(),
                expected,
                "{filter:?}"
            );
        }
        assert_eq!(store.get_chat(&pinned.id).unwrap(), Some(pinned));
        assert_eq!(store.get_chat(&ChatId::new("none")).unwrap(), None);
    }
    #[test]
    fn chat_setters_report_existence() {
        let store = store();
        store.upsert_chat(&chat("c", 1)).unwrap();
        assert!(store.set_pinned(&c(), true).unwrap());
        assert!(store.set_muted_until(&c(), Some(MUTED_FOREVER)).unwrap());
        assert!(store.set_archived(&c(), true).unwrap());
        assert!(store.set_unread_count(&c(), u32::MAX).unwrap());
        let saved = store.get_chat(&c()).unwrap().unwrap();
        assert!(saved.pinned && saved.archived);
        assert_eq!(saved.muted_until, Some(MUTED_FOREVER));
        assert_eq!(saved.unread_count, u32::MAX);
        assert!(store.set_muted_until(&c(), None).unwrap());
        assert_eq!(store.get_chat(&c()).unwrap().unwrap().muted_until, None);

        let none = ChatId::new("none");
        assert!(!store.set_pinned(&none, true).unwrap());
        assert!(!store.set_muted_until(&none, None).unwrap());
        assert!(!store.set_archived(&none, true).unwrap());
        assert!(!store.set_unread_count(&none, 1).unwrap());
    }
    #[test]
    fn delete_chat_removes_messages_reactions_and_index() {
        let store = store();
        store.upsert_chat(&chat("c", 1)).unwrap();
        let mut item = text("1", 1, "hello");
        item.reactions = vec![reaction("a", "👍")];
        store.upsert_message(&item).unwrap();
        let mut other = text("1", 1, "hello");
        other.chat_id = ChatId::new("other");
        store.upsert_message(&other).unwrap();

        assert!(store.delete_chat(&c()).unwrap());
        assert!(!store.delete_chat(&c()).unwrap());
        assert!(store.list_messages(&c(), None, 10).unwrap().is_empty());
        assert_eq!(count(&store, "message_reactions"), 0);
        assert_eq!(count(&store, "messages_fts"), 1);
    }

    #[test]
    fn delete_chat_and_clear_before_queue_unreferenced_media_and_clean_aux_tables() {
        use crate::storage::{IncomingScheduledEnvelope, StoredChatFlags};
        let store = store();
        let cid = c();
        let other = ChatId::new("other");
        store.upsert_chat(&chat("c", 20)).unwrap();
        store.upsert_chat(&chat("other", 20)).unwrap();
        let mut m_old = image("old", "o");
        m_old.timestamp = 10;
        m_old.kind.media_mut().unwrap().local_path = Some("/m/old.jpg".into());
        let mut m_shared = image("shared", "s");
        m_shared.timestamp = 10;
        m_shared.kind.media_mut().unwrap().local_path = Some("/m/shared.jpg".into());
        let mut m_keep = image("keep", "k");
        m_keep.timestamp = 30;
        m_keep.kind.media_mut().unwrap().local_path = Some("/m/keep.jpg".into());
        let mut m_other = image("other-shared", "s");
        m_other.chat_id = other.clone();
        m_other.kind.media_mut().unwrap().local_path = Some("/m/shared.jpg".into());
        store
            .upsert_messages(&[m_old, m_shared, m_keep, m_other])
            .unwrap();
        assert_eq!(store.clear_messages_before(&cid, 20, true).unwrap(), 2);
        let queued: Vec<_> = store
            .pending_file_deletes()
            .unwrap()
            .into_iter()
            .map(|p| p.path.to_string_lossy().into_owned())
            .collect();
        assert_eq!(queued, vec!["/m/old.jpg"]);

        store.set_chat_favorite(&cid, true).unwrap();
        store
            .save_deferred_chat_flags(
                &cid,
                &StoredChatFlags {
                    pinned: Some(true),
                    ..Default::default()
                },
            )
            .unwrap();
        store
            .save_incoming_scheduled_envelope(&IncomingScheduledEnvelope {
                reveal_key_id: "del-rk".into(),
                chat_id: cid.clone(),
                message_id: m("del-m"),
                sender_id: UserId::new("u"),
                sender_name: "Ana".into(),
                wire_sender: None,
                outgoing: false,
                timestamp: 1,
                scheduled_at: 2,
                raw_proto: vec![1],
                created_at: 1,
                ephemeral_expiration: 0,
            })
            .unwrap();
        store
            .add_pending_read_receipt(&cid, None, &["m".into()], 1)
            .unwrap();
        store.add_pending_unread_mark(&cid, 1).unwrap();
        store
            .upsert_community_comment(&CommentItem {
                id: m("dc"),
                chat_id: cid.clone(),
                parent_message_id: m("dp"),
                sender_id: UserId::new("u"),
                sender_name: "Ana".into(),
                outgoing: false,
                timestamp: 1,
                text: "bye".into(),
                ephemeral_expiration: 0,
                ephemeral_start: 0,
            })
            .unwrap();
        store
            .enqueue_offline_action(
                &cid,
                &crate::storage::OfflineActionKind::SendMessage {
                    message_id: m("del-m"),
                    handed_to_socket: false,
                },
                1,
            )
            .unwrap();
        assert!(store.delete_chat(&cid).unwrap());
        let queued: Vec<_> = store
            .pending_file_deletes()
            .unwrap()
            .into_iter()
            .map(|p| p.path.to_string_lossy().into_owned())
            .collect();
        assert!(queued.contains(&"/m/keep.jpg".to_owned()));
        assert!(!queued.contains(&"/m/shared.jpg".to_owned()));
        assert!(!store.list_favorite_chat_ids().unwrap().contains(&cid));
        assert_eq!(store.get_deferred_chat_flags(&cid).unwrap(), None);
        assert_eq!(store.take_incoming_scheduled_envelope("del-rk").unwrap(), None);
        assert!(store.list_pending_read_receipts().unwrap().is_empty());
        assert!(store.list_pending_unread_marks().unwrap().is_empty());
        assert!(store.list_community_comments(&cid, &m("dp")).unwrap().is_empty());
        assert!(store.list_offline_actions().unwrap().is_empty());
    }
}
