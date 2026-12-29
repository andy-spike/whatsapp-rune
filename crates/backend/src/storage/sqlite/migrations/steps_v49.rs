use rusqlite::{OptionalExtension, Transaction, params};

use super::super::messages::wipe_cutoffs::{
    RawQuoteScrub, scrub_quoted_message_from_raw_proto, view_once_stub_preview,
};
use crate::domain::{
    ChatId, QuotedMessage, VIEW_ONCE_RECEIVED_TEXT, VIEW_ONCE_SENT_TEXT,
};
use crate::storage::Result;

fn table_exists(tx: &Transaction<'_>, table: &str) -> Result<bool> {
    Ok(tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1)",
        [table],
        |row| row.get(0),
    )?)
}

fn has_column(tx: &Transaction<'_>, table: &str, column: &str) -> Result<bool> {
    let sql = format!("SELECT EXISTS(SELECT 1 FROM pragma_table_info('{table}') WHERE name = ?1)");
    Ok(tx.query_row(&sql, [column], |row| row.get(0))?)
}

fn is_redacted_stub_preview(preview: &str) -> bool {
    matches!(
        preview,
        "Disappearing message"
            | "This message was deleted"
            | "View once message"
            | VIEW_ONCE_RECEIVED_TEXT
            | VIEW_ONCE_SENT_TEXT
            | "Photo"
            | "Video"
            | "Voice message"
    )
}

enum TargetRedaction {
    Stub(&'static str),
    AlreadyRedactedMissing,
    Untouched,
}

pub(in crate::storage::sqlite) fn migrate_v48_to_v49(tx: &Transaction<'_>) -> Result<()> {
    if !table_exists(tx, "messages")?
        || !has_column(tx, "messages", "chat_id")?
        || !has_column(tx, "messages", "id")?
        || !has_column(tx, "messages", "reply_json")?
        || !has_column(tx, "messages", "raw_proto")?
    {
        return Ok(());
    }
    let deleted_expr = if has_column(tx, "messages", "deleted")? {
        "deleted"
    } else {
        "0"
    };
    let vo_expr = if has_column(tx, "messages", "view_once")? {
        "view_once"
    } else {
        "0"
    };
    let kind_expr = if has_column(tx, "messages", "kind_json")? {
        "kind_json"
    } else {
        "'\"Unsupported\"'"
    };
    let rows: Vec<(i64, String, String, Vec<u8>)> = {
        let mut stmt = tx.prepare(
            "SELECT rowid, chat_id, reply_json, raw_proto
             FROM messages
             WHERE reply_json IS NOT NULL AND raw_proto IS NOT NULL",
        )?;
        let mapped = stmt.query_map([], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
        })?;
        mapped.collect::<rusqlite::Result<_>>()?
    };
    if rows.is_empty() {
        return Ok(());
    }
    let lookup_sql = format!(
        "SELECT {deleted_expr}, {vo_expr}, {kind_expr} FROM messages WHERE chat_id = ?1 AND id = ?2"
    );
    let mut lookup = tx.prepare(&lookup_sql)?;
    let mut update_both =
        tx.prepare("UPDATE messages SET reply_json = ?2, raw_proto = ?3 WHERE rowid = ?1")?;
    let mut update_reply = tx.prepare("UPDATE messages SET reply_json = ?2 WHERE rowid = ?1")?;
    let mut update_raw = tx.prepare("UPDATE messages SET raw_proto = ?2 WHERE rowid = ?1")?;
    for (row_id, chat_id, reply_json, raw_proto) in rows {
        let Ok(mut quote) = serde_json::from_str::<QuotedMessage>(&reply_json) else {
            continue;
        };
        let target_chat = quote
            .remote_jid
            .as_ref()
            .map_or(chat_id.as_str(), ChatId::as_str);
        let target: Option<(bool, bool, String)> = lookup
            .query_row([target_chat, quote.message_id.as_str()], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?))
            })
            .optional()?;
        let action = match target {
            Some((true, _, _)) => TargetRedaction::Stub("This message was deleted"),
            Some((false, true, kind_json)) => {
                TargetRedaction::Stub(view_once_stub_preview(&kind_json))
            }
            Some((false, false, _)) => TargetRedaction::Untouched,
            None if is_redacted_stub_preview(&quote.preview) => {
                TargetRedaction::AlreadyRedactedMissing
            }
            None => TargetRedaction::Untouched,
        };
        let new_reply_json = match action {
            TargetRedaction::Untouched => continue,
            TargetRedaction::Stub(stub) => {
                if quote.preview == stub && quote.thumbnail_path.is_none() {
                    None
                } else {
                    quote.preview = stub.to_owned();
                    quote.thumbnail_path = None;
                    Some(serde_json::to_string(&quote)?)
                }
            }
            TargetRedaction::AlreadyRedactedMissing => {
                if quote.thumbnail_path.is_none() {
                    None
                } else {
                    quote.thumbnail_path = None;
                    Some(serde_json::to_string(&quote)?)
                }
            }
        };
        let next_raw = match scrub_quoted_message_from_raw_proto(&raw_proto) {
            RawQuoteScrub::Unchanged => None,
            RawQuoteScrub::Scrubbed(bytes) => Some(Some(bytes)),
            RawQuoteScrub::Undecodable => Some(None),
        };
        match (new_reply_json, next_raw) {
            (Some(reply), Some(raw)) => {
                update_both.execute(params![row_id, reply, raw])?;
            }
            (Some(reply), None) => {
                update_reply.execute(params![row_id, reply])?;
            }
            (None, Some(raw)) => {
                update_raw.execute(params![row_id, raw])?;
            }
            (None, None) => {}
        }
    }
    Ok(())
}
