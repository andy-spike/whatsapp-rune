use std::collections::BTreeSet;

use rusqlite::{OptionalExtension, Transaction, params};

use super::super::backup::refresh_scrubbed_chat_previews;
use super::super::messages::wipe_cutoffs::view_once_stub_preview;
use crate::domain::{ChatId, Coordinates, MessageKind, QuotedMessage};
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

fn repair_invalid_kinds(tx: &Transaction<'_>) -> Result<()> {
    if !table_exists(tx, "messages")? || !has_column(tx, "messages", "kind_json")? {
        return Ok(());
    }
    let rows: Vec<(i64, String, String)> = {
        let mut stmt = tx.prepare("SELECT rowid, chat_id, kind_json FROM messages")?;
        let mapped = stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?;
        mapped.collect::<rusqlite::Result<_>>()?
    };
    let mut invalid_rows: Vec<(i64, String)> = Vec::new();
    for (row_id, chat_id, kind_json) in rows {
        let invalid = match serde_json::from_str::<MessageKind>(&kind_json) {
            Ok(MessageKind::Location {
                latitude,
                longitude,
                ..
            }) => Coordinates::new(latitude, longitude).is_none(),
            Ok(_) => false,
            Err(_) => true,
        };
        if invalid {
            invalid_rows.push((row_id, chat_id));
        }
    }
    if invalid_rows.is_empty() {
        return Ok(());
    }
    let unsupported_json = serde_json::to_string(&MessageKind::Unsupported)?;
    let mut set_clauses = vec!["kind_json = ?2"];
    for col in [
        "media_local_path",
        "media_thumbnail_path",
        "media_status_json",
    ] {
        if has_column(tx, "messages", col)? {
            set_clauses.push(match col {
                "media_local_path" => "media_local_path = NULL",
                "media_thumbnail_path" => "media_thumbnail_path = NULL",
                _ => "media_status_json = NULL",
            });
        }
    }
    let update_sql = format!(
        "UPDATE messages SET {} WHERE rowid = ?1",
        set_clauses.join(", ")
    );
    let has_fts = table_exists(tx, "messages_fts")?;
    let mut affected_chats = BTreeSet::new();
    {
        let mut update = tx.prepare(&update_sql)?;
        let mut del_fts = if has_fts {
            Some(tx.prepare("DELETE FROM messages_fts WHERE rowid = ?1")?)
        } else {
            None
        };
        for (row_id, chat_id) in invalid_rows {
            update.execute(params![row_id, &unsupported_json])?;
            if let Some(stmt) = del_fts.as_mut() {
                stmt.execute([row_id])?;
            }
            affected_chats.insert(chat_id);
        }
    }
    let affected: Vec<String> = affected_chats.into_iter().collect();
    refresh_scrubbed_chat_previews(tx, &affected)?;
    Ok(())
}

fn backfill_draft_replies(tx: &Transaction<'_>) -> Result<()> {
    if !table_exists(tx, "drafts")?
        || !has_column(tx, "drafts", "chat_id")?
        || !has_column(tx, "drafts", "reply_json")?
        || !table_exists(tx, "messages")?
        || !has_column(tx, "messages", "kind_json")?
    {
        return Ok(());
    }
    let has_deleted = has_column(tx, "messages", "deleted")?;
    let has_view_once = has_column(tx, "messages", "view_once")?;
    if !has_deleted && !has_view_once {
        return Ok(());
    }
    let deleted_expr = if has_deleted { "deleted" } else { "0" };
    let vo_expr = if has_view_once { "view_once" } else { "0" };
    let drafts: Vec<(String, String)> = {
        let mut stmt =
            tx.prepare("SELECT chat_id, reply_json FROM drafts WHERE reply_json IS NOT NULL")?;
        let mapped = stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?;
        mapped.collect::<rusqlite::Result<_>>()?
    };
    if drafts.is_empty() {
        return Ok(());
    }
    let lookup_sql = format!(
        "SELECT {deleted_expr}, {vo_expr}, kind_json FROM messages WHERE chat_id = ?1 AND id = ?2"
    );
    let mut lookup = tx.prepare(&lookup_sql)?;
    let mut update = tx.prepare("UPDATE drafts SET reply_json = ?2 WHERE chat_id = ?1")?;
    for (chat_id, reply_json) in drafts {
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
        let Some((deleted, view_once, kind_json)) = target else {
            continue;
        };
        let stub = if deleted {
            "This message was deleted"
        } else if view_once {
            view_once_stub_preview(&kind_json)
        } else {
            continue;
        };
        if quote.preview == stub && quote.thumbnail_path.is_none() {
            continue;
        }
        quote.preview = stub.to_owned();
        quote.thumbnail_path = None;
        update.execute(params![chat_id, serde_json::to_string(&quote)?])?;
    }
    Ok(())
}

pub(in crate::storage::sqlite) fn migrate_v47_to_v48(tx: &Transaction<'_>) -> Result<()> {
    repair_invalid_kinds(tx)?;
    backfill_draft_replies(tx)?;
    Ok(())
}
