use rusqlite::{OptionalExtension, Transaction, params};
use whatsapp_rust::prelude::wa;
use whatsapp_rust::waproto::protobuf::{Message as ProtoMessage, MessageField};

use super::super::SqliteChatStore;
use super::super::sql::to_json;
use crate::domain::{AppSettings, ChatId, MessageId, MessageKind, QuotedMessage};
use crate::storage::{Result, WipeFlags};

impl SqliteChatStore {
    pub fn get_wipe_state(&self) -> Result<(bool, bool)> {
        let flags = self.get_wipe_flags()?;
        Ok((flags.wipe_media, flags.wipe_session))
    }

    pub fn begin_logout_wipe(&self) -> Result<()> {
        self.conn().execute(
            "INSERT INTO account_meta (id, wipe_db, wipe_session, wipe_pending) VALUES (1, 1, 1, 1)
             ON CONFLICT (id) DO UPDATE SET wipe_db = 1, wipe_session = 1, wipe_pending = 1",
            [],
        )?;
        Ok(())
    }

    pub fn get_wipe_flags(&self) -> Result<WipeFlags> {
        Ok(self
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

    pub fn clear_wipe_session(&self) -> Result<()> {
        self.conn().execute(
            "INSERT INTO account_meta (id, wipe_session) VALUES (1, 0)
             ON CONFLICT (id) DO UPDATE SET wipe_session = 0",
            [],
        )?;
        Ok(())
    }

    pub fn clear_wipe_media(&self) -> Result<()> {
        self.conn().execute(
            "INSERT INTO account_meta (id, wipe_pending) VALUES (1, 0)
             ON CONFLICT (id) DO UPDATE SET wipe_pending = 0",
            [],
        )?;
        Ok(())
    }

    pub fn set_wipe_pending(&self, pending: bool) -> Result<()> {
        if pending {
            super::super::pending_queues::set_wipe_pending(self, true)?;
        } else {
            self.conn().execute(
                "INSERT INTO account_meta (id, wipe_db, wipe_session, wipe_pending) VALUES (1, 0, 0, 0)
                 ON CONFLICT (id) DO UPDATE SET wipe_db = 0, wipe_session = 0, wipe_pending = 0",
                [],
            )?;
        }
        Ok(())
    }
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

pub(crate) enum RawQuoteScrub {
    Unchanged,
    Scrubbed(Vec<u8>),
    Undecodable,
}

fn clear_quoted_message(msg: &mut wa::Message) -> bool {
    crate::proto_walk::visit_context_info_mut(msg, &mut |ctx| {
        if ctx.quoted_message.is_set() {
            ctx.quoted_message = MessageField::none();
            true
        } else {
            false
        }
    })
}

pub(crate) fn scrub_quoted_message_from_raw_proto(raw: &[u8]) -> RawQuoteScrub {
    let Ok(mut msg) = <wa::Message as ProtoMessage>::decode_from_slice(raw) else {
        return RawQuoteScrub::Undecodable;
    };
    if clear_quoted_message(&mut msg) {
        RawQuoteScrub::Scrubbed(msg.encode_to_vec())
    } else {
        RawQuoteScrub::Unchanged
    }
}

pub(crate) fn strip_quoted_message_from_raw_proto(raw: &[u8]) -> Option<Vec<u8>> {
    match scrub_quoted_message_from_raw_proto(raw) {
        RawQuoteScrub::Scrubbed(bytes) => Some(bytes),
        RawQuoteScrub::Unchanged | RawQuoteScrub::Undecodable => None,
    }
}

fn conn_has_table(conn: &rusqlite::Connection, table: &str) -> Result<bool> {
    Ok(conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1)",
        [table],
        |row| row.get(0),
    )?)
}

fn conn_has_column(conn: &rusqlite::Connection, table: &str, column: &str) -> Result<bool> {
    let sql = format!("SELECT EXISTS(SELECT 1 FROM pragma_table_info('{table}') WHERE name = ?1)");
    Ok(conn.query_row(&sql, [column], |row| row.get(0))?)
}

pub(in crate::storage::sqlite) fn scrub_all_raw_proto_quotes_in_tx(
    conn: &rusqlite::Connection,
    skip_pending_outgoing: bool,
) -> Result<usize> {
    if !conn_has_table(conn, "messages")? || !conn_has_column(conn, "messages", "raw_proto")? {
        return Ok(0);
    }
    let select_sql = if skip_pending_outgoing && conn_has_column(conn, "messages", "outgoing")? {
        if conn_has_column(conn, "messages", "receipt")? {
            "SELECT rowid, raw_proto FROM messages
             WHERE raw_proto IS NOT NULL
               AND (outgoing = 0 OR COALESCE(receipt, '') != '\"Pending\"')"
        } else {
            "SELECT rowid, raw_proto FROM messages
             WHERE raw_proto IS NOT NULL AND outgoing = 0"
        }
    } else {
        "SELECT rowid, raw_proto FROM messages WHERE raw_proto IS NOT NULL"
    };
    let rows: Vec<(i64, Vec<u8>)> = {
        let mut stmt = conn.prepare(select_sql)?;
        let mapped = stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?;
        mapped.collect::<rusqlite::Result<_>>()?
    };
    if rows.is_empty() {
        return Ok(0);
    }
    let mut update = conn.prepare("UPDATE messages SET raw_proto = ?2 WHERE rowid = ?1")?;
    let mut scrubbed_count = 0usize;
    for (row_id, raw_proto) in rows {
        match scrub_quoted_message_from_raw_proto(&raw_proto) {
            RawQuoteScrub::Unchanged => {}
            RawQuoteScrub::Scrubbed(bytes) => {
                update.execute(params![row_id, bytes])?;
                scrubbed_count += 1;
            }
            RawQuoteScrub::Undecodable => {
                update.execute(params![row_id, Option::<Vec<u8>>::None])?;
                scrubbed_count += 1;
            }
        }
    }
    Ok(scrubbed_count)
}

type ReplyRedactRow = (i64, String, String, String, Option<Vec<u8>>);

fn apply_message_quote_redactions_in_tx(
    tx: &Transaction<'_>,
    rows: Vec<ReplyRedactRow>,
    stub_preview: &str,
) -> Result<Vec<(ChatId, MessageId)>> {
    let mut redacted = Vec::new();
    if rows.is_empty() {
        return Ok(redacted);
    }
    let mut update_reply =
        tx.prepare_cached("UPDATE messages SET reply_json = ?2 WHERE row_id = ?1")?;
    let mut update_raw =
        tx.prepare_cached("UPDATE messages SET raw_proto = ?2 WHERE row_id = ?1")?;
    for (row_id, row_chat_id, row_msg_id, reply_json, raw_proto) in rows {
        if let Ok(mut quote) = serde_json::from_str::<QuotedMessage>(&reply_json)
            && (quote.preview != stub_preview || quote.thumbnail_path.is_some())
        {
            quote.preview = stub_preview.to_owned();
            quote.thumbnail_path = None;
            update_reply.execute(params![row_id, serde_json::to_string(&quote)?])?;
            redacted.push((ChatId::new(row_chat_id), MessageId::new(row_msg_id)));
        }
        if let Some(bytes) = raw_proto {
            match scrub_quoted_message_from_raw_proto(&bytes) {
                RawQuoteScrub::Unchanged => {}
                RawQuoteScrub::Scrubbed(scrubbed) => {
                    update_raw.execute(params![row_id, scrubbed])?;
                }
                RawQuoteScrub::Undecodable => {
                    update_raw.execute(params![row_id, Option::<Vec<u8>>::None])?;
                }
            }
        }
    }
    Ok(redacted)
}

fn apply_draft_quote_redactions_in_tx(
    tx: &Transaction<'_>,
    draft_rows: Vec<(String, String)>,
    stub_preview: &str,
) -> Result<()> {
    if draft_rows.is_empty() {
        return Ok(());
    }
    let mut stmt = tx.prepare_cached("UPDATE drafts SET reply_json = ?2 WHERE chat_id = ?1")?;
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
    Ok(())
}

pub(in crate::storage::sqlite) fn redact_replies_and_drafts_in_tx(
    tx: &Transaction<'_>,
    chat_id: &str,
    target_id: &str,
    stub_preview: &str,
) -> Result<Vec<(ChatId, MessageId)>> {
    let has_raw_proto: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_info('messages') WHERE name = 'raw_proto')",
        [],
        |row| row.get(0),
    )?;
    let raw_col = if has_raw_proto { "raw_proto" } else { "NULL" };
    let select_sql = format!(
        "SELECT row_id, chat_id, id, reply_json, {raw_col} FROM messages
         WHERE reply_json IS NOT NULL
           AND json_extract(reply_json, '$.message_id') = ?2
           AND (
               (chat_id = ?1 AND json_extract(reply_json, '$.remote_jid') IS NULL)
               OR json_extract(reply_json, '$.remote_jid') = ?1
           )"
    );
    let rows: Vec<ReplyRedactRow> = {
        let mut stmt = tx.prepare_cached(&select_sql)?;
        let mapped = stmt.query_map([chat_id, target_id], |row| {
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
    let redacted = apply_message_quote_redactions_in_tx(tx, rows, stub_preview)?;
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
        apply_draft_quote_redactions_in_tx(tx, draft_rows, stub_preview)?;
    }
    Ok(redacted)
}

pub(in crate::storage::sqlite) fn redact_cross_chat_replies_for_chat_in_tx(
    tx: &Transaction<'_>,
    deleted_chat_id: &str,
    stub_preview: &str,
) -> Result<Vec<(ChatId, MessageId)>> {
    let has_raw_proto: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_info('messages') WHERE name = 'raw_proto')",
        [],
        |row| row.get(0),
    )?;
    let raw_col = if has_raw_proto { "raw_proto" } else { "NULL" };
    let select_sql = format!(
        "SELECT row_id, chat_id, id, reply_json, {raw_col} FROM messages
         WHERE reply_json IS NOT NULL
           AND json_extract(reply_json, '$.remote_jid') = ?1
           AND chat_id != ?1"
    );
    let rows: Vec<ReplyRedactRow> = {
        let mut stmt = tx.prepare_cached(&select_sql)?;
        let mapped = stmt.query_map([deleted_chat_id], |row| {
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
    let redacted = apply_message_quote_redactions_in_tx(tx, rows, stub_preview)?;
    if has_draft_reply_json(tx)? {
        let draft_rows: Vec<(String, String)> = {
            let mut stmt = tx.prepare_cached(
                "SELECT chat_id, reply_json FROM drafts
                 WHERE reply_json IS NOT NULL
                   AND json_extract(reply_json, '$.remote_jid') = ?1",
            )?;
            let mapped = stmt.query_map([deleted_chat_id], |row| Ok((row.get(0)?, row.get(1)?)))?;
            mapped.collect::<rusqlite::Result<_>>()?
        };
        apply_draft_quote_redactions_in_tx(tx, draft_rows, stub_preview)?;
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

impl SqliteChatStore {
    pub fn get_chat_history_cutoff(&self, chat: &ChatId) -> Result<Option<(i64, i64)>> {
        Ok(self
            .read_conn()
            .prepare_cached(
                "SELECT cleared_before, deleted_at FROM chat_history_cutoffs WHERE chat_id = ?1",
            )?
            .query_row([&chat.0], |row| Ok((row.get(0)?, row.get(1)?)))
            .optional()?)
    }

    pub fn set_chat_cleared_before(&self, chat: &ChatId, ts: i64) -> Result<()> {
        self.conn()
            .prepare_cached(
                "INSERT INTO chat_history_cutoffs (chat_id, cleared_before, deleted_at)
                 VALUES (?1, ?2, 0)
                 ON CONFLICT (chat_id) DO UPDATE SET
                     cleared_before = MAX(chat_history_cutoffs.cleared_before, excluded.cleared_before)",
            )?
            .execute(params![&chat.0, ts])?;
        Ok(())
    }

    pub fn set_chat_deleted_at(&self, chat: &ChatId, ts: i64) -> Result<()> {
        self.conn()
            .prepare_cached(
                "INSERT INTO chat_history_cutoffs (chat_id, cleared_before, deleted_at)
                 VALUES (?1, 0, ?2)
                 ON CONFLICT (chat_id) DO UPDATE SET
                     deleted_at = MAX(chat_history_cutoffs.deleted_at, excluded.deleted_at)",
            )?
            .execute(params![&chat.0, ts])?;
        Ok(())
    }

    pub fn is_message_deleted_tombstone(&self, chat: &ChatId, id: &MessageId) -> Result<bool> {
        Ok(self
            .read_conn()
            .prepare_cached(
                "SELECT EXISTS(SELECT 1 FROM deleted_message_tombstones WHERE chat_id = ?1 AND message_id = ?2)",
            )?
            .query_row([&chat.0, &id.0], |row| row.get(0))?)
    }

    pub fn has_deleted_message_tombstone(&self, chat: &ChatId, id: &MessageId) -> Result<bool> {
        self.is_message_deleted_tombstone(chat, id)
    }

    pub fn strip_raw_message_quote(&self, chat: &ChatId, id: &MessageId) -> Result<bool> {
        self.with_tx(|tx| {
            let raw: Option<Vec<u8>> = tx
                .prepare_cached(
                    "SELECT raw_proto FROM messages
                     WHERE chat_id = ?1 AND id = ?2 AND raw_proto IS NOT NULL",
                )?
                .query_row([&chat.0, &id.0], |row| row.get(0))
                .optional()?;
            let Some(raw) = raw else {
                return Ok(false);
            };
            match scrub_quoted_message_from_raw_proto(&raw) {
                RawQuoteScrub::Unchanged => Ok(false),
                RawQuoteScrub::Scrubbed(bytes) => {
                    tx.prepare_cached("UPDATE messages SET raw_proto = ?3 WHERE chat_id = ?1 AND id = ?2")?
                        .execute(params![&chat.0, &id.0, bytes])?;
                    Ok(true)
                }
                RawQuoteScrub::Undecodable => {
                    tx.prepare_cached("UPDATE messages SET raw_proto = NULL WHERE chat_id = ?1 AND id = ?2")?
                        .execute(params![&chat.0, &id.0])?;
                    Ok(true)
                }
            }
        })
    }

    pub fn list_deleted_tombstones(&self, chat: &ChatId) -> Result<std::collections::HashSet<MessageId>> {
        let conn = self.read_conn();
        let mut stmt = conn.prepare_cached(
            "SELECT message_id FROM deleted_message_tombstones WHERE chat_id = ?1",
        )?;
        let rows = stmt.query_map([&chat.0], |row| Ok(MessageId(row.get(0)?)))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }
}
