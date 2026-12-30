use super::SqliteChatStore;
use std::collections::HashMap;

use rusqlite::{OptionalExtension, Transaction, params};

use super::chats::write_chat;
use super::expiry::not_expired_sql;
use super::message_query::{
    attach_reactions, hide_expired_quotes, hydrate_ephemeral_start, mark_deleted_in_tx,
    message_from_row, older_than, query_messages_timeline, read_message_at,
    update_message_timestamp_in_tx,
};
use super::message_write::{
    WriteMode, apply_body_edit, reindex, take_media_columns, write_message, write_message_as,
};
use super::receipts::update_receipt_in_tx;
use super::schema::MESSAGE_COLUMNS;
use super::sql::{path_text, query_rows, sql_limit, to_json};
use crate::domain::{
    ChatId, ChatSummary, Mention, MessageCursor, MessageId, MessageItem, MessageKind,
};
use crate::storage::{HistoryExistingUpdate, Result};

pub(super) fn sanitize_kind_for_storage(kind: &MessageKind) -> std::borrow::Cow<'_, MessageKind> {
    match kind {
        MessageKind::Location {
            latitude,
            longitude,
            ..
        } if crate::domain::Coordinates::new(*latitude, *longitude).is_none() => {
            std::borrow::Cow::Owned(MessageKind::Unsupported)
        }
        _ => std::borrow::Cow::Borrowed(kind),
    }
}

pub(super) fn encode_kind_for_storage(kind: &MessageKind) -> Result<String> {
    let sanitized = sanitize_kind_for_storage(kind);
    let json = to_json(sanitized.as_ref())?;
    if serde_json::from_str::<MessageKind>(&json).is_ok() {
        Ok(json)
    } else {
        to_json(&MessageKind::Unsupported)
    }
}

pub(super) fn sanitize_message_for_storage(
    message: &MessageItem,
) -> std::borrow::Cow<'_, MessageItem> {
    match sanitize_kind_for_storage(&message.kind) {
        std::borrow::Cow::Owned(new_kind) => {
            let mut sanitized = message.clone();
            sanitized.kind = new_kind;
            std::borrow::Cow::Owned(sanitized)
        }
        std::borrow::Cow::Borrowed(kind) => {
            let ok = to_json(kind)
                .ok()
                .is_some_and(|json| serde_json::from_str::<MessageKind>(&json).is_ok());
            if ok {
                std::borrow::Cow::Borrowed(message)
            } else {
                let mut sanitized = message.clone();
                sanitized.kind = MessageKind::Unsupported;
                std::borrow::Cow::Owned(sanitized)
            }
        }
    }
}

pub(super) fn upsert_messages_with_raw(
    store: &SqliteChatStore,
    messages: &[MessageItem],
    raw: &[(MessageId, Vec<u8>)],
) -> Result<()> {
    store.with_tx(|tx| {
        for message in messages {
            let message = sanitize_message_for_storage(message);
            write_message(tx, &message)?;
        }
        if let Some(chat) = messages.first().map(|m| &m.chat_id) {
            let mut stmt = tx.prepare_cached(
                "UPDATE messages SET raw_proto = ?3
                 WHERE chat_id = ?1 AND id = ?2 AND deleted = 0 AND view_once_opened = 0",
            )?;
            for (id, bytes) in raw {
                stmt.execute(params![chat.0, id.0, bytes])?;
            }
        }
        Ok(())
    })
}

pub(super) fn save_message_with_chat(
    store: &SqliteChatStore,
    message: &MessageItem,
    raw: Option<&[u8]>,
    chat: &ChatSummary,
) -> Result<()> {
    store.with_tx(|tx| {
        let message = sanitize_message_for_storage(message);
        write_message(tx, &message)?;
        if let Some(raw) = raw {
            tx.prepare_cached(
                "UPDATE messages SET raw_proto = ?3
                 WHERE chat_id = ?1 AND id = ?2 AND deleted = 0 AND view_once_opened = 0",
            )?
            .execute(params![message.chat_id.0, message.id.0, raw])?;
        }
        write_chat(tx, chat)
    })
}

pub(super) fn upsert_message(store: &SqliteChatStore, message: &MessageItem) -> Result<()> {
    upsert_messages(store, std::slice::from_ref(message))
}

pub(super) fn replace_message(store: &SqliteChatStore, message: &MessageItem) -> Result<()> {
    store.with_tx(|tx| {
        let message = sanitize_message_for_storage(message);
        write_message_as(tx, &message, WriteMode::Replace)
    })
}

pub(super) fn upsert_messages(store: &SqliteChatStore, messages: &[MessageItem]) -> Result<()> {
    store.with_tx(|tx| {
        for message in messages {
            let message = sanitize_message_for_storage(message);
            write_message(tx, &message)?;
        }
        Ok(())
    })
}

pub(super) fn list_messages(
    store: &SqliteChatStore,
    chat: &ChatId,
    before: Option<&MessageCursor>,
    limit: usize,
) -> Result<Vec<MessageItem>> {
    let now = store.query_now();
    older_than(&store.read_conn(), now, chat, before, limit)
}

pub(super) fn list_messages_around(
    store: &SqliteChatStore,
    chat: &ChatId,
    id: &MessageId,
    limit: usize,
) -> Result<Vec<MessageItem>> {
    let conn = store.read_conn();
    let now = store.query_now();
    let Some(target) = read_message_at(&conn, now, chat, id)? else {
        return Ok(Vec::new());
    };
    if limit == 0 {
        return Ok(Vec::new());
    }
    let cursor = target.cursor();
    let mut older = older_than(&conn, now, chat, Some(&cursor), limit - 1)?;
    let filter = not_expired_sql("", now);
    let mut newer = query_messages_timeline(
        &conn,
        &format!(
            "SELECT {MESSAGE_COLUMNS} FROM messages
             WHERE chat_id = ?1 AND (timestamp, seq, id) > (?2, ?3, ?4) AND {filter}
             ORDER BY timestamp, seq, id LIMIT ?5"
        ),
        params![
            chat.0,
            cursor.timestamp,
            cursor.seq,
            cursor.id.0,
            sql_limit(limit - 1)
        ],
    )?;
    hide_expired_quotes(&conn, &mut newer, now)?;
    let half = (limit - 1) / 2;
    let take_older = older.len().min(half.max(limit - 1 - newer.len()));
    newer.truncate(limit - 1 - take_older);
    let mut page = older.split_off(older.len() - take_older);
    page.push(target);
    page.append(&mut newer);
    Ok(page)
}

pub(super) fn get_message(
    store: &SqliteChatStore,
    chat: &ChatId,
    id: &MessageId,
) -> Result<Option<MessageItem>> {
    let now = store.query_now();
    read_message_at(&store.read_conn(), now, chat, id)
}

pub(super) fn get_messages_by_ids(
    store: &SqliteChatStore,
    chat: &ChatId,
    ids: &[MessageId],
) -> Result<HashMap<MessageId, MessageItem>> {
    if ids.is_empty() {
        return Ok(HashMap::new());
    }
    let conn = store.read_conn();
    let now = store.query_now();
    let filter = not_expired_sql("", now);
    let mut out = HashMap::new();
    for chunk in ids.chunks(400) {
        let placeholders = vec!["?"; chunk.len()].join(", ");
        let sql = format!(
            "SELECT {MESSAGE_COLUMNS} FROM messages
             WHERE chat_id = ? AND id IN ({placeholders}) AND {filter}"
        );
        let mut params_vec: Vec<&dyn rusqlite::ToSql> = Vec::with_capacity(chunk.len() + 1);
        params_vec.push(&chat.0);
        for id in chunk {
            params_vec.push(&id.0);
        }
        let mut messages = query_rows(
            &conn,
            &sql,
            rusqlite::params_from_iter(params_vec),
            message_from_row,
        )?;
        hydrate_ephemeral_start(&conn, &mut messages)?;
        attach_reactions(&conn, &mut messages)?;
        super::labels::attach_message_labels(&conn, &mut messages)?;
        hide_expired_quotes(&conn, &mut messages, now)?;
        for message in messages {
            out.insert(message.id.clone(), message);
        }
    }
    Ok(out)
}

pub(super) fn commit_history_conversation(
    store: &SqliteChatStore,
    chat: &ChatId,
    existing_updates: &[HistoryExistingUpdate],
    messages: &[MessageItem],
    raw: &[(MessageId, Vec<u8>)],
    wire_senders: &[(MessageId, String)],
) -> Result<Vec<MessageId>> {
    commit_history_conversation_with_secrets(
        store,
        chat,
        existing_updates,
        messages,
        raw,
        wire_senders,
        &[],
    )
}

pub(super) fn commit_history_conversation_with_secrets(
    store: &SqliteChatStore,
    chat: &ChatId,
    existing_updates: &[HistoryExistingUpdate],
    messages: &[MessageItem],
    raw: &[(MessageId, Vec<u8>)],
    wire_senders: &[(MessageId, String)],
    secrets: &[(MessageId, Vec<u8>)],
) -> Result<Vec<MessageId>> {
    let now = store.query_now();
    store.with_tx(|tx| {
        let mut changed = Vec::new();
        {
            let mut star_stmt = tx
                .prepare_cached("UPDATE messages SET starred = 1 WHERE chat_id = ?1 AND id = ?2")?;
            for update in existing_updates {
                let mut did_change = false;
                if let Some(timestamp) = update.timestamp {
                    did_change |= update_message_timestamp_in_tx(tx, chat, &update.id, timestamp)?;
                }
                if update.mark_deleted {
                    did_change |= scrub_deleted_in_tx(tx, chat, &update.id, now)?.0;
                }
                if update.mark_starred {
                    did_change |= star_stmt.execute(params![&chat.0, &update.id.0])? > 0;
                }
                if let Some(receipt) = update.receipt {
                    did_change |= update_receipt_in_tx(tx, chat, &update.id, receipt)?;
                }
                if did_change {
                    changed.push(update.id.clone());
                }
            }
        }
        for message in messages {
            let message = sanitize_message_for_storage(message);
            write_message(tx, &message)?;
        }
        if !raw.is_empty() {
            let mut stmt = tx.prepare_cached(
                "UPDATE messages SET raw_proto = ?3
                 WHERE chat_id = ?1 AND id = ?2 AND deleted = 0 AND view_once_opened = 0",
            )?;
            for (id, bytes) in raw {
                stmt.execute(params![chat.0, id.0, bytes])?;
            }
        }
        if !wire_senders.is_empty() {
            let mut stmt = tx.prepare_cached(
                "UPDATE messages SET wire_sender = ?3 WHERE chat_id = ?1 AND id = ?2",
            )?;
            for (id, sender) in wire_senders {
                stmt.execute(params![chat.0, id.0, sender])?;
            }
        }
        if !secrets.is_empty() {
            let mut stmt = tx.prepare_cached(
                "INSERT OR REPLACE INTO message_secrets (chat_id, message_id, secret)
                 VALUES (?1, ?2, ?3)",
            )?;
            for (id, secret) in secrets {
                stmt.execute(params![chat.0, id.0, secret])?;
            }
        }
        Ok(changed)
    })
}

pub(super) fn delete_message(store: &SqliteChatStore, chat: &ChatId, id: &MessageId) -> Result<bool> {
    delete_message_collecting_quotes(store, chat, id).map(|(deleted, _)| deleted)
}

pub(super) fn delete_message_collecting_quotes(
    store: &SqliteChatStore,
    chat: &ChatId,
    id: &MessageId,
) -> Result<(bool, Vec<(ChatId, MessageId)>)> {
    let now = store.query_now();
    store.with_tx(|tx| {
        type MediaRow = (String, Option<String>, Option<String>, Option<String>);
        let row: Option<MediaRow> = tx
            .prepare_cached(
                "SELECT kind_json, media_local_path, media_thumbnail_path, link_preview_json
                 FROM messages WHERE chat_id = ?1 AND id = ?2",
            )?
            .query_row([&chat.0, &id.0], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
            })
            .optional()?;
        let files = row
            .map(|(kind_json, local, thumb, link)| {
                super::pending_files::collect_message_delete_files(
                    &kind_json,
                    local.as_deref(),
                    thumb.as_deref(),
                    link.as_deref(),
                )
            })
            .unwrap_or_default();
        tx.execute(
            "DELETE FROM message_secrets WHERE chat_id = ?1 AND message_id = ?2",
            [&chat.0, &id.0],
        )?;
        tx.execute(
            "DELETE FROM message_reactions WHERE chat_id = ?1 AND message_id = ?2",
            [&chat.0, &id.0],
        )?;
        tx.execute(
            "DELETE FROM message_receipts WHERE chat_id = ?1 AND message_id = ?2",
            [&chat.0, &id.0],
        )?;
        tx.execute(
            "DELETE FROM message_labels WHERE chat_id = ?1 AND message_id = ?2",
            [&chat.0, &id.0],
        )?;
        tx.execute(
            "DELETE FROM community_comments WHERE chat_id = ?1 AND parent_message_id = ?2",
            [&chat.0, &id.0],
        )?;
        let changed = tx.execute(
            "DELETE FROM messages WHERE chat_id = ?1 AND id = ?2",
            [&chat.0, &id.0],
        )?;
        if changed > 0 {
            tx.execute(
                "INSERT INTO deleted_message_tombstones (chat_id, message_id, deleted_at)
                 VALUES (?1, ?2, ?3)
                 ON CONFLICT(chat_id, message_id) DO UPDATE SET
                     deleted_at = MAX(deleted_message_tombstones.deleted_at, excluded.deleted_at)",
                params![&chat.0, &id.0, now],
            )?;
            if !files.is_empty() {
                super::pending_files::queue_unreferenced_files(tx, &files, now)?;
            }
            let redacted = wipe_cutoffs::redact_replies_and_drafts_in_tx(tx, &chat.0, &id.0, "This message was deleted")?;
            return Ok((true, redacted));
        }
        Ok((false, Vec::new()))
    })
}

pub(super) fn mark_deleted(store: &SqliteChatStore, chat: &ChatId, id: &MessageId) -> Result<bool> {
    store.with_tx(|tx| {
        let changed = mark_deleted_in_tx(tx, chat, id)?;
        if changed {
            tx.execute(
                "DELETE FROM community_comments WHERE chat_id = ?1 AND parent_message_id = ?2",
                [&chat.0, &id.0],
            )?;
        }
        Ok(changed)
    })
}

const SCRUB_SQL: &str = "UPDATE messages
     SET deleted = 1,
         kind_json = '{\"Text\":\"\"}',
         raw_proto = NULL,
         reply_json = NULL,
         mentions_json = NULL,
         link_preview_json = NULL,
         media_local_path = NULL,
         media_thumbnail_path = NULL,
         media_status_json = NULL,
         media_sha256 = NULL
     WHERE row_id = ?1";

type ScrubRow = (i64, String, Option<String>, Option<String>, Option<String>);

pub(super) fn scrub_deleted_in_tx(
    tx: &Transaction<'_>,
    chat: &ChatId,
    id: &MessageId,
    now: i64,
) -> Result<(bool, Vec<(ChatId, MessageId)>)> {
    let row: Option<ScrubRow> = tx
        .prepare_cached(
            "SELECT row_id, kind_json, media_local_path, media_thumbnail_path, link_preview_json
             FROM messages WHERE chat_id = ?1 AND id = ?2",
        )?
        .query_row([&chat.0, &id.0], |row| {
            Ok((
                row.get(0)?,
                row.get(1)?,
                row.get(2)?,
                row.get(3)?,
                row.get(4)?,
            ))
        })
        .optional()?;
    let Some((row_id, kind_json, local, thumb, link)) = row else {
        return Ok((false, Vec::new()));
    };
    let files = super::pending_files::collect_message_delete_files(
        &kind_json,
        local.as_deref(),
        thumb.as_deref(),
        link.as_deref(),
    );
    tx.prepare_cached(SCRUB_SQL)?.execute([row_id])?;
    tx.prepare_cached("DELETE FROM messages_fts WHERE rowid = ?1")?
        .execute([row_id])?;
    tx.execute(
        "DELETE FROM community_comments WHERE chat_id = ?1 AND parent_message_id = ?2",
        [&chat.0, &id.0],
    )?;
    let redacted = wipe_cutoffs::redact_replies_and_drafts_in_tx(
        tx,
        &chat.0,
        &id.0,
        "This message was deleted",
    )?;
    if !files.is_empty() {
        super::pending_files::queue_unreferenced_files(tx, &files, now)?;
    }
    Ok((true, redacted))
}

pub(super) fn scrub_deleted_message_collecting_quotes(
    store: &SqliteChatStore,
    chat: &ChatId,
    id: &MessageId,
) -> Result<(bool, Vec<(ChatId, MessageId)>)> {
    let now = store.query_now();
    store.with_tx(|tx| {
        let is_deleted: bool = tx
            .prepare_cached("SELECT deleted FROM messages WHERE chat_id = ?1 AND id = ?2")?
            .query_row([&chat.0, &id.0], |row| row.get(0))
            .optional()?
            .unwrap_or(false);
        if !is_deleted {
            return Ok((false, Vec::new()));
        }
        scrub_deleted_in_tx(tx, chat, id, now)
    })
}

pub(super) fn scrub_deleted_message(
    store: &SqliteChatStore,
    chat: &ChatId,
    id: &MessageId,
) -> Result<bool> {
    scrub_deleted_message_collecting_quotes(store, chat, id).map(|(scrubbed, _)| scrubbed)
}

pub(super) fn scrub_all_deleted_messages(store: &SqliteChatStore) -> Result<usize> {
    let now = store.query_now();
    store.with_tx(|tx| {
        let rows: Vec<ScrubRow> = {
            let mut stmt = tx.prepare_cached(
                "SELECT row_id, kind_json, media_local_path, media_thumbnail_path, link_preview_json
                 FROM messages
                 WHERE deleted = 1 AND (
                     kind_json != '{\"Text\":\"\"}'
                     OR raw_proto IS NOT NULL
                     OR reply_json IS NOT NULL
                     OR mentions_json IS NOT NULL
                     OR link_preview_json IS NOT NULL
                     OR media_local_path IS NOT NULL
                     OR media_thumbnail_path IS NOT NULL
                     OR media_status_json IS NOT NULL
                     OR media_sha256 IS NOT NULL
                 )",
            )?;
            let mapped = stmt.query_map([], |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                ))
            })?;
            mapped.collect::<rusqlite::Result<_>>()?
        };
        if rows.is_empty() {
            return Ok(0);
        }
        let mut files = Vec::new();
        let mut scrub = tx.prepare_cached(SCRUB_SQL)?;
        let mut del_fts = tx.prepare_cached("DELETE FROM messages_fts WHERE rowid = ?1")?;
        for (row_id, kind_json, local, thumb, link) in &rows {
            files.extend(super::pending_files::collect_message_delete_files(
                kind_json,
                local.as_deref(),
                thumb.as_deref(),
                link.as_deref(),
            ));
            scrub.execute([row_id])?;
            del_fts.execute([row_id])?;
        }
        drop(scrub);
        drop(del_fts);
        if !files.is_empty() {
            super::pending_files::queue_unreferenced_files(tx, &files, now)?;
        }
        Ok(rows.len())
    })
}

pub(super) fn update_body(
    store: &SqliteChatStore,
    chat: &ChatId,
    id: &MessageId,
    body: &str,
) -> Result<bool> {
    update_body_at(store, chat, id, body, 0)
}

pub(super) fn update_body_at(
    store: &SqliteChatStore,
    chat: &ChatId,
    id: &MessageId,
    body: &str,
    edited_at: i64,
) -> Result<bool> {
    update_body_inner(store, chat, id, body, None, edited_at)
}

pub(super) fn update_body_and_mentions_at(
    store: &SqliteChatStore,
    chat: &ChatId,
    id: &MessageId,
    body: &str,
    mentions: &[Mention],
    edited_at: i64,
) -> Result<bool> {
    update_body_inner(store, chat, id, body, Some(mentions), edited_at)
}

fn update_body_inner(
    store: &SqliteChatStore,
    chat: &ChatId,
    id: &MessageId,
    body: &str,
    mentions: Option<&[Mention]>,
    edited_at: i64,
) -> Result<bool> {
    store.with_tx(|tx| {
        let stored: Option<(i64, String, bool, bool, i64)> = tx
            .prepare_cached(
                "SELECT row_id, kind_json, deleted, view_once, edited_at
                 FROM messages WHERE chat_id = ?1 AND id = ?2",
            )?
            .query_row([&chat.0, &id.0], |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                ))
            })
            .optional()?;
        let Some((row_id, kind_json, deleted, view_once, existing_edited_at)) = stored else {
            return Ok(false);
        };
        if deleted || view_once {
            return Ok(false);
        }
        if edited_at > 0 && existing_edited_at > edited_at {
            return Ok(false);
        }
        let mut kind: MessageKind = serde_json::from_str(&kind_json)?;
        if !apply_body_edit(&mut kind, body) {
            return Ok(true);
        }
        let updated = match mentions {
            Some(mentions) => {
                let mentions_json = (!mentions.is_empty()).then(|| to_json(&mentions)).transpose()?;
                if edited_at > 0 {
                    tx.execute(
                        "UPDATE messages SET kind_json = ?2, edited = 1,
                             edited_at = MAX(edited_at, ?3), mentions_json = ?4
                         WHERE row_id = ?1 AND deleted = 0 AND view_once = 0",
                        params![row_id, to_json(&kind)?, edited_at, mentions_json],
                    )?
                } else {
                    tx.execute(
                        "UPDATE messages SET kind_json = ?2, edited = 1, mentions_json = ?3
                         WHERE row_id = ?1 AND deleted = 0 AND view_once = 0",
                        params![row_id, to_json(&kind)?, mentions_json],
                    )?
                }
            }
            None if edited_at > 0 => tx.execute(
                "UPDATE messages SET kind_json = ?2, edited = 1,
                     edited_at = MAX(edited_at, ?3)
                 WHERE row_id = ?1 AND deleted = 0 AND view_once = 0",
                params![row_id, to_json(&kind)?, edited_at],
            )?,
            None => tx.execute(
                "UPDATE messages SET kind_json = ?2, edited = 1
                 WHERE row_id = ?1 AND deleted = 0 AND view_once = 0",
                params![row_id, to_json(&kind)?],
            )?,
        };
        if updated == 0 {
            return Ok(false);
        }
        reindex(tx, row_id, chat, id, &kind, deleted, view_once)?;
        Ok(true)
    })
}

pub(super) fn set_message_ephemeral_expiration(
    store: &SqliteChatStore,
    chat: &ChatId,
    id: &MessageId,
    expiration: u32,
) -> Result<bool> {
    let changed = store
        .conn()
        .prepare_cached(
            "UPDATE messages SET ephemeral_expiration = ?3
             WHERE chat_id = ?1 AND id = ?2 AND deleted = 0 AND ephemeral_expiration != ?3",
        )?
        .execute(params![&chat.0, &id.0, expiration])?;
    Ok(changed > 0)
}

pub(super) fn restore_message_body(
    store: &SqliteChatStore,
    chat: &ChatId,
    id: &MessageId,
    body: &str,
    edited: bool,
    edited_at: i64,
) -> Result<bool> {
    store.with_tx(|tx| {
        let stored: Option<(i64, String, bool, bool)> = tx
            .prepare_cached(
                "SELECT row_id, kind_json, deleted, view_once
                 FROM messages WHERE chat_id = ?1 AND id = ?2",
            )?
            .query_row([&chat.0, &id.0], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
            })
            .optional()?;
        let Some((row_id, kind_json, deleted, view_once)) = stored else {
            return Ok(false);
        };
        let mut kind: MessageKind = serde_json::from_str(&kind_json)?;
        if !apply_body_edit(&mut kind, body) {
            return Ok(true);
        }
        tx.execute(
            "UPDATE messages SET kind_json = ?2, edited = ?3, edited_at = ?4
             WHERE row_id = ?1",
            params![row_id, to_json(&kind)?, edited, edited_at],
        )?;
        reindex(tx, row_id, chat, id, &kind, deleted, view_once)?;
        Ok(true)
    })
}

pub(super) fn get_message_edited_at(
    store: &SqliteChatStore,
    chat: &ChatId,
    id: &MessageId,
) -> Result<Option<i64>> {
    Ok(store
        .read_conn()
        .prepare_cached("SELECT edited_at FROM messages WHERE chat_id = ?1 AND id = ?2")?
        .query_row([&chat.0, &id.0], |row| row.get(0))
        .optional()?)
}

pub(super) fn update_message_kind(
    store: &SqliteChatStore,
    chat: &ChatId,
    id: &MessageId,
    kind: &MessageKind,
) -> Result<bool> {
    store.with_tx(|tx| {
        let stored: Option<(i64, bool, bool)> = tx
            .prepare_cached(
                "SELECT row_id, deleted, view_once FROM messages
                 WHERE chat_id = ?1 AND id = ?2 AND deleted = 0",
            )?
            .query_row([&chat.0, &id.0], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?))
            })
            .optional()?;
        let Some((row_id, deleted, view_once)) = stored else {
            return Ok(false);
        };
        let mut kind = sanitize_kind_for_storage(kind).into_owned();
        let media = take_media_columns(&mut kind);
        let kind_json = encode_kind_for_storage(&kind)?;
        if kind_json == "\"Unsupported\"" && !matches!(kind, MessageKind::Unsupported) {
            kind = MessageKind::Unsupported;
        }
        tx.execute(
            "UPDATE messages SET kind_json = ?2,
                 media_local_path = COALESCE(?3, media_local_path),
                 media_thumbnail_path = COALESCE(?4, media_thumbnail_path),
                 media_status_json = COALESCE(?5, media_status_json)
             WHERE row_id = ?1",
            params![
                row_id,
                kind_json,
                path_text(media.local_path.as_deref())?,
                path_text(media.thumbnail_path.as_deref())?,
                media.status.as_ref().map(to_json).transpose()?,
            ],
        )?;
        reindex(tx, row_id, chat, id, &kind, deleted, view_once)?;
        Ok(true)
    })
}

pub(super) fn set_message_timestamp(
    store: &SqliteChatStore,
    chat: &ChatId,
    id: &MessageId,
    timestamp: i64,
) -> Result<bool> {
    store.with_tx(|tx| update_message_timestamp_in_tx(tx, chat, id, timestamp))
}

pub(super) mod offline_queue;
pub(super) mod wipe_cutoffs;

#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_hardening;
#[cfg(test)]
mod tests_ronda10;
#[cfg(test)]
mod tests_ronda11;
#[cfg(test)]
mod tests_ronda12;
#[cfg(test)]
mod tests_ronda13;
#[cfg(test)]
mod tests_ronda14;
#[cfg(test)]
mod tests_ronda15;
#[cfg(test)]
mod tests_ronda16;
