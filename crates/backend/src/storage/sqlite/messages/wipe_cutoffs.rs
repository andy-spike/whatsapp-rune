use rusqlite::{OptionalExtension, Transaction, params};

use super::super::SqliteChatStore;
use super::super::sql::to_json;
use crate::domain::{AppSettings, ChatId, MessageId, MessageKind, QuotedMessage};
use crate::storage::{Result, WipeFlags};

pub(in crate::storage::sqlite) fn get_wipe_state(store: &SqliteChatStore) -> Result<(bool, bool)> {
    let flags = get_wipe_flags(store)?;
    Ok((flags.wipe_media, flags.wipe_session))
}

pub(in crate::storage::sqlite) fn begin_logout_wipe(store: &SqliteChatStore) -> Result<()> {
    store.conn().execute(
        "INSERT INTO account_meta (id, wipe_db, wipe_session, wipe_pending) VALUES (1, 1, 1, 1)
         ON CONFLICT (id) DO UPDATE SET wipe_db = 1, wipe_session = 1, wipe_pending = 1",
        [],
    )?;
    Ok(())
}

pub(in crate::storage::sqlite) fn get_wipe_flags(store: &SqliteChatStore) -> Result<WipeFlags> {
    Ok(store
        .read_conn()
        .query_row(
            "SELECT wipe_db, wipe_session, wipe_pending FROM account_meta WHERE id = 1",
            [],
            |row| {
                Ok(WipeFlags {
                    wipe_db: row.get::<_, bool>(0)?,
                    wipe_session: row.get::<_, bool>(1)?,
                    wipe_media: row.get::<_, bool>(2)?,
                })
            },
        )
        .optional()?
        .unwrap_or_default())
}

pub(in crate::storage::sqlite) fn clear_wipe_session(store: &SqliteChatStore) -> Result<()> {
    store.conn().execute(
        "INSERT INTO account_meta (id, wipe_session) VALUES (1, 0)
         ON CONFLICT (id) DO UPDATE SET wipe_session = 0",
        [],
    )?;
    Ok(())
}

pub(in crate::storage::sqlite) fn clear_wipe_media(store: &SqliteChatStore) -> Result<()> {
    store.conn().execute(
        "INSERT INTO account_meta (id, wipe_pending) VALUES (1, 0)
         ON CONFLICT (id) DO UPDATE SET wipe_pending = 0",
        [],
    )?;
    Ok(())
}

pub(in crate::storage::sqlite) fn set_wipe_pending(
    store: &SqliteChatStore,
    pending: bool,
) -> Result<()> {
    if pending {
        super::super::pending_queues::set_wipe_pending(store, true)?;
    } else {
        store.conn().execute(
            "INSERT INTO account_meta (id, wipe_db, wipe_session, wipe_pending) VALUES (1, 0, 0, 0)
             ON CONFLICT (id) DO UPDATE SET wipe_db = 0, wipe_session = 0, wipe_pending = 0",
            [],
        )?;
    }
    Ok(())
}

pub(in crate::storage::sqlite) fn view_once_stub_preview(kind_json: &str) -> &'static str {
    match serde_json::from_str::<MessageKind>(kind_json) {
        Ok(MessageKind::Image { .. }) => "Photo",
        Ok(MessageKind::Video { .. }) => "Video",
        Ok(MessageKind::Audio { .. }) => "Voice message",
        _ => "View once message",
    }
}

fn has_draft_reply_json(tx: &Transaction<'_>) -> Result<bool> {
    let has_table: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'drafts')",
        [],
        |row| row.get(0),
    )?;
    if !has_table {
        return Ok(false);
    }
    Ok(tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_info('drafts') WHERE name = 'reply_json')",
        [],
        |row| row.get(0),
    )?)
}

pub(in crate::storage::sqlite) fn redact_replies_and_drafts_in_tx(
    tx: &Transaction<'_>,
    chat_id: &str,
    target_id: &str,
    stub_preview: &str,
) -> Result<Vec<(ChatId, MessageId)>> {
    let rows: Vec<(i64, String, String, String)> = {
        let mut stmt = tx.prepare_cached(
            "SELECT row_id, chat_id, id, reply_json FROM messages
             WHERE reply_json IS NOT NULL
               AND json_extract(reply_json, '$.message_id') = ?2
               AND (
                   (chat_id = ?1 AND json_extract(reply_json, '$.remote_jid') IS NULL)
                   OR json_extract(reply_json, '$.remote_jid') = ?1
               )",
        )?;
        let mapped = stmt.query_map([chat_id, target_id], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
        })?;
        mapped.collect::<rusqlite::Result<_>>()?
    };
    let mut redacted = Vec::new();
    if !rows.is_empty() {
        let mut stmt = tx.prepare_cached("UPDATE messages SET reply_json = ?2 WHERE row_id = ?1")?;
        for (row_id, row_chat_id, row_msg_id, reply_json) in rows {
            let Ok(mut quote) = serde_json::from_str::<QuotedMessage>(&reply_json) else {
                continue;
            };
            if quote.preview == stub_preview && quote.thumbnail_path.is_none() {
                continue;
            }
            quote.preview = stub_preview.to_owned();
            quote.thumbnail_path = None;
            stmt.execute(params![row_id, serde_json::to_string(&quote)?])?;
            redacted.push((ChatId::new(row_chat_id), MessageId::new(row_msg_id)));
        }
    }
    if has_draft_reply_json(tx)? {
        let draft_rows: Vec<(String, String)> = {
            let mut stmt = tx.prepare_cached(
                "SELECT chat_id, reply_json FROM drafts
                 WHERE reply_json IS NOT NULL
                   AND json_extract(reply_json, '$.message_id') = ?2
                   AND (
                       (chat_id = ?1 AND json_extract(reply_json, '$.remote_jid') IS NULL)
                       OR json_extract(reply_json, '$.remote_jid') = ?1
                   )",
            )?;
            let mapped = stmt.query_map([chat_id, target_id], |row| {
                Ok((row.get(0)?, row.get(1)?))
            })?;
            mapped.collect::<rusqlite::Result<_>>()?
        };
        if !draft_rows.is_empty() {
            let mut stmt =
                tx.prepare_cached("UPDATE drafts SET reply_json = ?2 WHERE chat_id = ?1")?;
            for (draft_chat_id, reply_json) in draft_rows {
                let Ok(mut quote) = serde_json::from_str::<QuotedMessage>(&reply_json) else {
                    continue;
                };
                if quote.preview == stub_preview && quote.thumbnail_path.is_none() {
                    continue;
                }
                quote.preview = stub_preview.to_owned();
                quote.thumbnail_path = None;
                stmt.execute(params![draft_chat_id, serde_json::to_string(&quote)?])?;
            }
        }
    }
    Ok(redacted)
}

pub(in crate::storage::sqlite) fn redact_replies_to_view_once_in_tx(
    tx: &Transaction<'_>,
    chat_id: &str,
    target_id: &str,
    stub_preview: &str,
) -> Result<usize> {
    Ok(redact_replies_and_drafts_in_tx(tx, chat_id, target_id, stub_preview)?.len())
}

pub(in crate::storage::sqlite) fn sanitize_settings_in_tx(tx: &Transaction<'_>) -> Result<()> {
    let raw: Option<String> = tx
        .query_row("SELECT json FROM settings WHERE id = 1", [], |row| row.get(0))
        .optional()?;
    let mut settings = raw
        .as_deref()
        .and_then(|json| serde_json::from_str::<AppSettings>(json).ok())
        .unwrap_or_default();
    settings.reset_account_scoped();
    tx.execute(
        "INSERT OR REPLACE INTO settings (id, json) VALUES (1, ?1)",
        [to_json(&settings)?],
    )?;
    Ok(())
}

pub(in crate::storage::sqlite) fn get_chat_history_cutoff(
    store: &SqliteChatStore,
    chat: &ChatId,
) -> Result<Option<(i64, i64)>> {
    Ok(store
        .read_conn()
        .prepare_cached(
            "SELECT cleared_before, deleted_at FROM chat_history_cutoffs WHERE chat_id = ?1",
        )?
        .query_row([&chat.0], |row| Ok((row.get(0)?, row.get(1)?)))
        .optional()?)
}

pub(in crate::storage::sqlite) fn set_chat_cleared_before(
    store: &SqliteChatStore,
    chat: &ChatId,
    ts: i64,
) -> Result<()> {
    store
        .conn()
        .prepare_cached(
            "INSERT INTO chat_history_cutoffs (chat_id, cleared_before, deleted_at)
             VALUES (?1, ?2, 0)
             ON CONFLICT (chat_id) DO UPDATE SET
                 cleared_before = MAX(chat_history_cutoffs.cleared_before, excluded.cleared_before)",
        )?
        .execute(params![&chat.0, ts])?;
    Ok(())
}

pub(in crate::storage::sqlite) fn set_chat_deleted_at(
    store: &SqliteChatStore,
    chat: &ChatId,
    ts: i64,
) -> Result<()> {
    store
        .conn()
        .prepare_cached(
            "INSERT INTO chat_history_cutoffs (chat_id, cleared_before, deleted_at)
             VALUES (?1, 0, ?2)
             ON CONFLICT (chat_id) DO UPDATE SET
                 deleted_at = MAX(chat_history_cutoffs.deleted_at, excluded.deleted_at)",
        )?
        .execute(params![&chat.0, ts])?;
    Ok(())
}

pub(in crate::storage::sqlite) fn is_message_deleted_tombstone(
    store: &SqliteChatStore,
    chat: &ChatId,
    id: &MessageId,
) -> Result<bool> {
    Ok(store
        .read_conn()
        .prepare_cached(
            "SELECT EXISTS(SELECT 1 FROM deleted_message_tombstones WHERE chat_id = ?1 AND message_id = ?2)",
        )?
        .query_row([&chat.0, &id.0], |row| row.get(0))?)
}

pub(in crate::storage::sqlite) fn list_deleted_tombstones(
    store: &SqliteChatStore,
    chat: &ChatId,
) -> Result<std::collections::HashSet<MessageId>> {
    let conn = store.read_conn();
    let mut stmt = conn.prepare_cached(
        "SELECT message_id FROM deleted_message_tombstones WHERE chat_id = ?1",
    )?;
    let rows = stmt.query_map([&chat.0], |row| Ok(MessageId(row.get(0)?)))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}
