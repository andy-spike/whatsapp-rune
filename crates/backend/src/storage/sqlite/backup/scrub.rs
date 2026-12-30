use std::fs::File;
use std::path::Path;
use std::time::Duration;

use rusqlite::{Connection, params};

use super::{map_corrupt_error, remove, with_suffix};
use crate::domain::{
    ChatId, ChatPin, MediaPreview, Mention, MessageId, MessageItem, MessageKind, ReceiptState,
    UserId, last_sender_of,
};
use crate::storage::Result;

pub(super) fn table_exists(conn: &Connection, name: &str) -> Result<bool> {
    conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1)",
        [name],
        |row| row.get(0),
    )
    .map_err(map_corrupt_error)
}

pub(super) fn column_exists(conn: &Connection, table: &str, column: &str) -> Result<bool> {
    conn.query_row(
        &format!("SELECT EXISTS(SELECT 1 FROM pragma_table_info('{table}') WHERE name = ?1)"),
        [column],
        |row| row.get(0),
    )
    .map_err(map_corrupt_error)
}

pub(in crate::storage::sqlite) fn refresh_scrubbed_chat_previews(
    tx: &Connection,
    chat_ids: &[String],
) -> Result<()> {
    if chat_ids.is_empty() || !table_exists(tx, "chats")? {
        return Ok(());
    }
    let has_seq = column_exists(tx, "messages", "seq")?;
    let mentions_col = if column_exists(tx, "messages", "mentions_json")? {
        "mentions_json"
    } else {
        "NULL"
    };
    let has_extra = column_exists(tx, "chats", "last_mentions_json")?
        && column_exists(tx, "chats", "last_sender")?
        && column_exists(tx, "chats", "last_media")?;
    let order = if has_seq {
        "timestamp DESC, seq DESC, id DESC"
    } else {
        "timestamp DESC, id DESC"
    };
    let latest_sql = format!(
        "SELECT timestamp, outgoing, kind_json, receipt, deleted, sender_id, sender_name, {mentions_col}
         FROM messages WHERE chat_id = ?1 ORDER BY {order} LIMIT 1"
    );
    let mut stmt = tx.prepare(&latest_sql).map_err(map_corrupt_error)?;
    for chat_id in chat_ids {
        let row = stmt.query_row([chat_id], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, bool>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, bool>(4)?,
                r.get::<_, String>(5)?,
                r.get::<_, String>(6)?,
                r.get::<_, Option<String>>(7)?,
            ))
        });
        let latest = match row {
            Ok((timestamp, outgoing, kind_json, receipt_json, deleted, sender_id, sender_name, mentions_json)) => {
                let kind: Option<MessageKind> = serde_json::from_str(&kind_json).ok();
                let receipt =
                    serde_json::from_str::<ReceiptState>(&receipt_json).unwrap_or(ReceiptState::Sent);
                let mentions: Vec<Mention> = mentions_json
                    .as_deref()
                    .and_then(|s| serde_json::from_str(s).ok())
                    .unwrap_or_default();
                kind.map(|kind| MessageItem {
                    chat_id: ChatId::new(chat_id.as_str()),
                    id: MessageId::new(""),
                    timestamp,
                    seq: 0,
                    sender_id: UserId::new(sender_id),
                    sender_name,
                    outgoing,
                    kind,
                    reply_to: None,
                    reactions: Vec::new(),
                    receipt,
                    edited: false,
                    deleted,
                    starred: false,
                    forwarded: false,
                    mentions,
                    view_once: false,
                    view_once_opened: false,
                    kept: false,
                    ephemeral_expiration: 0,
                    link_preview: None,
                    label_ids: Vec::new(),
                    ephemeral_start: 0,
                })
            }
            Err(rusqlite::Error::QueryReturnedNoRows) => None,
            Err(err) => return Err(map_corrupt_error(err)),
        };
        if let Some(msg) = latest {
            let preview = if msg.deleted {
                "This message was deleted".to_owned()
            } else {
                msg.preview()
            };
            let receipt = msg
                .outgoing
                .then_some(msg.receipt)
                .and_then(|r| serde_json::to_string(&r).ok());
            if has_extra {
                let mentions = (!msg.deleted && !msg.mentions.is_empty())
                    .then(|| serde_json::to_string(&msg.mentions).ok())
                    .flatten();
                let (sender, media) = (
                    last_sender_of(&msg),
                    MediaPreview::of(&msg).map(MediaPreview::as_str),
                );
                tx.execute(
                    "UPDATE chats SET last_message_preview = ?2, last_message_ts = ?3, last_message_outgoing = ?4, last_receipt = ?5, last_mentions_json = ?6, last_sender = ?7, last_media = ?8 WHERE id = ?1",
                    params![chat_id, preview, msg.timestamp, msg.outgoing, receipt, mentions, sender, media],
                )
                .map_err(map_corrupt_error)?;
            } else {
                tx.execute(
                    "UPDATE chats SET last_message_preview = ?2, last_message_ts = ?3, last_message_outgoing = ?4, last_receipt = ?5 WHERE id = ?1",
                    params![chat_id, preview, msg.timestamp, msg.outgoing, receipt],
                )
                .map_err(map_corrupt_error)?;
            }
        } else if has_extra {
            tx.execute(
                "UPDATE chats SET last_message_preview = '', last_message_ts = 0, last_message_outgoing = 0, last_receipt = NULL, last_mentions_json = NULL, last_sender = NULL, last_media = NULL WHERE id = ?1",
                [chat_id],
            )
            .map_err(map_corrupt_error)?;
        } else {
            tx.execute(
                "UPDATE chats SET last_message_preview = '', last_message_ts = 0, last_message_outgoing = 0, last_receipt = NULL WHERE id = ?1",
                [chat_id],
            )
            .map_err(map_corrupt_error)?;
        }
    }
    Ok(())
}

#[derive(Clone, Copy)]
enum BackupQuoteStub {
    Disappearing,
    Deleted,
    ViewOnce,
}

impl BackupQuoteStub {
    fn text(self) -> &'static str {
        match self {
            Self::Disappearing => "Disappearing message",
            Self::Deleted => "This message was deleted",
            Self::ViewOnce => crate::domain::VIEW_ONCE_RECEIVED_TEXT,
        }
    }

    fn priority(self) -> u8 {
        match self {
            Self::Disappearing => 1,
            Self::Deleted => 2,
            Self::ViewOnce => 3,
        }
    }
}

fn redact_replies_to_deleted_targets(
    tx: &Connection,
    targets: &[(String, String, BackupQuoteStub)],
    has_reply_json: bool,
    has_draft_reply: bool,
    has_raw_proto: bool,
) -> Result<()> {
    use super::super::messages::wipe_cutoffs::{RawQuoteScrub, scrub_quoted_message_from_raw_proto};
    if targets.is_empty() || (!has_reply_json && !has_draft_reply) {
        return Ok(());
    }
    let mut map: std::collections::HashMap<(&str, &str), BackupQuoteStub> =
        std::collections::HashMap::with_capacity(targets.len());
    for (chat_id, msg_id, stub) in targets {
        map.entry((chat_id.as_str(), msg_id.as_str()))
            .and_modify(|cur| {
                if stub.priority() > cur.priority() {
                    *cur = *stub;
                }
            })
            .or_insert(*stub);
    }
    if has_reply_json {
        let raw_col = if has_raw_proto { "raw_proto" } else { "NULL" };
        let rows: Vec<(i64, String, String, Option<Vec<u8>>)> = {
            let mut stmt = tx
                .prepare(&format!(
                    "SELECT row_id, chat_id, reply_json, {raw_col} FROM messages WHERE reply_json IS NOT NULL"
                ))
                .map_err(map_corrupt_error)?;
            let mapped = stmt
                .query_map([], |row| {
                    Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
                })
                .map_err(map_corrupt_error)?;
            mapped
                .collect::<rusqlite::Result<_>>()
                .map_err(map_corrupt_error)?
        };
        let mut update_reply = tx
            .prepare("UPDATE messages SET reply_json = ?2 WHERE row_id = ?1")
            .map_err(map_corrupt_error)?;
        let mut update_raw = tx
            .prepare("UPDATE messages SET raw_proto = ?2 WHERE row_id = ?1")
            .map_err(map_corrupt_error)?;
        for (row_id, chat_id, reply_json, raw_proto) in rows {
            let Ok(mut quote) = serde_json::from_str::<crate::domain::QuotedMessage>(&reply_json)
            else {
                continue;
            };
            let target_chat = quote
                .remote_jid
                .as_ref()
                .map_or(chat_id.as_str(), ChatId::as_str);
            let Some(stub) = map
                .get(&(target_chat, quote.message_id.as_str()))
                .copied()
                .map(BackupQuoteStub::text)
            else {
                continue;
            };
            if quote.preview != stub || quote.thumbnail_path.is_some() {
                quote.preview = stub.to_owned();
                quote.thumbnail_path = None;
                update_reply
                    .execute(params![row_id, serde_json::to_string(&quote)?])
                    .map_err(map_corrupt_error)?;
            }
            if let Some(bytes) = raw_proto {
                match scrub_quoted_message_from_raw_proto(&bytes) {
                    RawQuoteScrub::Unchanged => {}
                    RawQuoteScrub::Scrubbed(scrubbed) => {
                        update_raw
                            .execute(params![row_id, scrubbed])
                            .map_err(map_corrupt_error)?;
                    }
                    RawQuoteScrub::Undecodable => {
                        update_raw
                            .execute(params![row_id, Option::<Vec<u8>>::None])
                            .map_err(map_corrupt_error)?;
                    }
                }
            }
        }
    }
    if has_draft_reply {
        let rows: Vec<(String, String)> = {
            let mut stmt = tx
                .prepare("SELECT chat_id, reply_json FROM drafts WHERE reply_json IS NOT NULL")
                .map_err(map_corrupt_error)?;
            let mapped = stmt
                .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
                .map_err(map_corrupt_error)?;
            mapped
                .collect::<rusqlite::Result<_>>()
                .map_err(map_corrupt_error)?
        };
        let mut update = tx
            .prepare("UPDATE drafts SET reply_json = ?2 WHERE chat_id = ?1")
            .map_err(map_corrupt_error)?;
        for (chat_id, reply_json) in rows {
            let Ok(mut quote) = serde_json::from_str::<crate::domain::QuotedMessage>(&reply_json)
            else {
                continue;
            };
            let target_chat = quote
                .remote_jid
                .as_ref()
                .map_or(chat_id.as_str(), ChatId::as_str);
            let Some(stub) = map
                .get(&(target_chat, quote.message_id.as_str()))
                .copied()
                .map(BackupQuoteStub::text)
            else {
                continue;
            };
            if quote.preview == stub && quote.thumbnail_path.is_none() {
                continue;
            }
            quote.preview = stub.to_owned();
            quote.thumbnail_path = None;
            update
                .execute(params![chat_id, serde_json::to_string(&quote)?])
                .map_err(map_corrupt_error)?;
        }
    }
    Ok(())
}

fn prune_dangling_chat_pins(tx: &Connection, has_deleted: bool) -> Result<()> {
    if !table_exists(tx, "chats")? || !table_exists(tx, "messages")? {
        return Ok(());
    }
    let has_pin_id = column_exists(tx, "chats", "pinned_message_id")?;
    let has_pin_until = column_exists(tx, "chats", "pinned_until")?;
    let has_pins_json = column_exists(tx, "chats", "pinned_messages_json")?;
    if !has_pin_id && !has_pins_json {
        return Ok(());
    }
    let pin_id_col = if has_pin_id { "pinned_message_id" } else { "NULL" };
    let pin_until_col = if has_pin_until { "pinned_until" } else { "NULL" };
    let pins_json_col = if has_pins_json {
        "pinned_messages_json"
    } else {
        "NULL"
    };
    let where_clause = match (has_pin_id, has_pins_json) {
        (true, true) => "pinned_message_id IS NOT NULL OR pinned_messages_json IS NOT NULL",
        (true, false) => "pinned_message_id IS NOT NULL",
        (false, true) => "pinned_messages_json IS NOT NULL",
        (false, false) => return Ok(()),
    };
    type ChatPinRow = (String, Option<String>, Option<i64>, Option<String>);
    let rows: Vec<ChatPinRow> = {
        let mut stmt = tx
            .prepare(&format!(
                "SELECT id, {pin_id_col}, {pin_until_col}, {pins_json_col}
                 FROM chats WHERE {where_clause}"
            ))
            .map_err(map_corrupt_error)?;
        let mapped = stmt
            .query_map([], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
            })
            .map_err(map_corrupt_error)?;
        mapped
            .collect::<rusqlite::Result<_>>()
            .map_err(map_corrupt_error)?
    };
    if rows.is_empty() {
        return Ok(());
    }
    let alive_sql = if has_deleted {
        "SELECT EXISTS(SELECT 1 FROM messages WHERE chat_id = ?1 AND id = ?2 AND deleted = 0)"
    } else {
        "SELECT EXISTS(SELECT 1 FROM messages WHERE chat_id = ?1 AND id = ?2)"
    };
    let mut alive_stmt = tx.prepare(alive_sql).map_err(map_corrupt_error)?;
    for (chat_id, cur_pin_id, cur_pin_until, cur_pins_json) in rows {
        let (next_pin_id, next_pin_until, next_pins_json) = if let Some(ref json) = cur_pins_json {
            let pins: Vec<ChatPin> = serde_json::from_str(json).unwrap_or_default();
            let mut kept = Vec::with_capacity(pins.len());
            for pin in pins {
                let alive: bool = alive_stmt
                    .query_row([&chat_id, &pin.message_id.0], |r| r.get(0))
                    .map_err(map_corrupt_error)?;
                if alive {
                    kept.push(pin);
                }
            }
            let newest = kept
                .iter()
                .max_by_key(|pin| (pin.pinned_at, pin.message_id.as_str()));
            let next_json = (!kept.is_empty())
                .then(|| serde_json::to_string(&kept))
                .transpose()?;
            (
                newest.map(|pin| pin.message_id.0.clone()),
                newest.and_then(|pin| pin.pinned_until),
                next_json,
            )
        } else if let Some(ref legacy_id) = cur_pin_id {
            let alive: bool = alive_stmt
                .query_row([&chat_id, legacy_id], |r| r.get(0))
                .map_err(map_corrupt_error)?;
            if alive {
                (cur_pin_id.clone(), cur_pin_until, None)
            } else {
                (None, None, None)
            }
        } else {
            (None, None, None)
        };
        if (&next_pin_id, next_pin_until, &next_pins_json)
            == (&cur_pin_id, cur_pin_until, &cur_pins_json)
        {
            continue;
        }
        match (has_pin_id, has_pin_until, has_pins_json) {
            (true, true, true) => {
                tx.execute(
                    "UPDATE chats SET pinned_message_id = ?2, pinned_until = ?3, pinned_messages_json = ?4 WHERE id = ?1",
                    params![chat_id, next_pin_id, next_pin_until, next_pins_json],
                )
                .map_err(map_corrupt_error)?;
            }
            (true, true, false) => {
                tx.execute(
                    "UPDATE chats SET pinned_message_id = ?2, pinned_until = ?3 WHERE id = ?1",
                    params![chat_id, next_pin_id, next_pin_until],
                )
                .map_err(map_corrupt_error)?;
            }
            (true, false, true) => {
                tx.execute(
                    "UPDATE chats SET pinned_message_id = ?2, pinned_messages_json = ?3 WHERE id = ?1",
                    params![chat_id, next_pin_id, next_pins_json],
                )
                .map_err(map_corrupt_error)?;
            }
            (true, false, false) => {
                tx.execute(
                    "UPDATE chats SET pinned_message_id = ?2 WHERE id = ?1",
                    params![chat_id, next_pin_id],
                )
                .map_err(map_corrupt_error)?;
            }
            (false, _, true) => {
                tx.execute(
                    "UPDATE chats SET pinned_messages_json = ?2 WHERE id = ?1",
                    params![chat_id, next_pins_json],
                )
                .map_err(map_corrupt_error)?;
            }
            (false, _, false) => {}
        }
    }
    Ok(())
}

pub(super) fn scrub_backup_sensitive_content(partial: &Path, clear_transient: bool) -> Result<()> {
    {
        let mut conn = Connection::open(partial).map_err(map_corrupt_error)?;
        conn.busy_timeout(Duration::from_millis(2000))
            .map_err(map_corrupt_error)?;
        conn.execute_batch("PRAGMA secure_delete = ON; PRAGMA foreign_keys = ON;")
            .map_err(map_corrupt_error)?;
        if table_exists(&conn, "messages")? {
            let has_vo = column_exists(&conn, "messages", "view_once")?;
            let cond = match (
                has_vo,
                column_exists(&conn, "messages", "ephemeral_expiration")?,
                column_exists(&conn, "messages", "kept")?,
            ) {
                (true, true, true) => Some("view_once = 1 OR (ephemeral_expiration > 0 AND kept = 0)"),
                (true, true, false) => Some("view_once = 1 OR ephemeral_expiration > 0"),
                (true, false, _) => Some("view_once = 1"),
                (false, true, true) => Some("ephemeral_expiration > 0 AND kept = 0"),
                (false, true, false) => Some("ephemeral_expiration > 0"),
                (false, false, _) => None,
            };
            let has_reply = column_exists(&conn, "messages", "reply_json")?;
            let has_raw_proto = column_exists(&conn, "messages", "raw_proto")?;
            let has_draft_reply =
                table_exists(&conn, "drafts")? && column_exists(&conn, "drafts", "reply_json")?;
            let has_deleted = column_exists(&conn, "messages", "deleted")?;
            let has_chats = table_exists(&conn, "chats")?;
            if cond.is_some()
                || has_raw_proto
                || (has_deleted && (has_reply || has_draft_reply))
                || has_chats
            {
                let tx = conn.transaction().map_err(map_corrupt_error)?;
                let mut targets: Vec<(String, String, BackupQuoteStub)> = Vec::new();
                if has_deleted && (has_reply || has_draft_reply) {
                    let mut stmt = tx
                        .prepare("SELECT chat_id, id FROM messages WHERE deleted = 1")
                        .map_err(map_corrupt_error)?;
                    let rows = stmt
                        .query_map([], |r| {
                            Ok((r.get(0)?, r.get(1)?, BackupQuoteStub::Deleted))
                        })
                        .map_err(map_corrupt_error)?;
                    targets.extend(
                        rows.collect::<rusqlite::Result<Vec<_>>>()
                            .map_err(map_corrupt_error)?,
                    );
                }
                if let Some(cond) = cond {
                    if has_reply || has_draft_reply {
                        let vo_expr = if has_vo { "view_once" } else { "0" };
                        let mut stmt = tx
                            .prepare(&format!("SELECT chat_id, id, {vo_expr} FROM messages WHERE {cond}"))
                            .map_err(map_corrupt_error)?;
                        let rows = stmt
                            .query_map([], |r| {
                                Ok((
                                    r.get(0)?,
                                    r.get(1)?,
                                    if r.get::<_, bool>(2)? {
                                        BackupQuoteStub::ViewOnce
                                    } else {
                                        BackupQuoteStub::Disappearing
                                    },
                                ))
                            })
                            .map_err(map_corrupt_error)?;
                        targets.extend(
                            rows.collect::<rusqlite::Result<Vec<_>>>()
                                .map_err(map_corrupt_error)?,
                        );
                    }
                    let affected_chats: Vec<String> = if has_chats {
                        let mut stmt = tx
                            .prepare(&format!("SELECT DISTINCT chat_id FROM messages WHERE {cond}"))
                            .map_err(map_corrupt_error)?;
                        let rows = stmt
                            .query_map([], |row| row.get::<_, String>(0))
                            .map_err(map_corrupt_error)?;
                        rows.collect::<rusqlite::Result<_>>()
                            .map_err(map_corrupt_error)?
                    } else {
                        Vec::new()
                    };
                    if table_exists(&tx, "messages_fts")? {
                        let _ = tx.execute(
                            "INSERT INTO messages_fts(messages_fts, rank) VALUES('secure-delete', 1)",
                            [],
                        );
                        tx.execute(
                            &format!(
                                "DELETE FROM messages_fts WHERE rowid IN (SELECT row_id FROM messages WHERE {cond})"
                            ),
                            [],
                        )
                        .map_err(map_corrupt_error)?;
                    }
                    tx.execute(&format!("DELETE FROM messages WHERE {cond}"), [])
                        .map_err(map_corrupt_error)?;
                    for aux in [
                        "message_secrets",
                        "message_reactions",
                        "message_receipts",
                        "message_labels",
                    ] {
                        if table_exists(&tx, aux)? {
                            tx.execute(
                                &format!(
                                    "DELETE FROM {aux} WHERE NOT EXISTS (SELECT 1 FROM messages m WHERE m.chat_id = {aux}.chat_id AND m.id = {aux}.message_id)"
                                ),
                                [],
                            )
                            .map_err(map_corrupt_error)?;
                        }
                    }
                    if table_exists(&tx, "community_comments")? {
                        let extra = if column_exists(&tx, "community_comments", "ephemeral_expiration")?
                        {
                            " OR ephemeral_expiration > 0"
                        } else {
                            ""
                        };
                        tx.execute(
                            &format!(
                                "DELETE FROM community_comments WHERE NOT EXISTS (SELECT 1 FROM messages m WHERE m.chat_id = community_comments.chat_id AND m.id = community_comments.parent_message_id){extra}"
                            ),
                            [],
                        )
                        .map_err(map_corrupt_error)?;
                    }
                    if table_exists(&tx, "expired_message_tombstones")? {
                        tx.execute("DELETE FROM expired_message_tombstones", [])
                            .map_err(map_corrupt_error)?;
                    }
                    refresh_scrubbed_chat_previews(&tx, &affected_chats)?;
                }
                if has_chats {
                    prune_dangling_chat_pins(&tx, has_deleted)?;
                }
                redact_replies_to_deleted_targets(
                    &tx,
                    &targets,
                    has_reply,
                    has_draft_reply,
                    has_raw_proto,
                )?;
                if has_raw_proto {
                    super::super::messages::wipe_cutoffs::scrub_all_raw_proto_quotes_in_tx(
                        &tx, false,
                    )?;
                }
                tx.commit().map_err(map_corrupt_error)?;
            }
        }
        if clear_transient {
            let tx = conn.transaction().map_err(map_corrupt_error)?;
            for table in [
                "status_items",
                "status_mutes",
                "status_viewers",
                "history_sync_staging",
                "scheduled_messages",
                "incoming_scheduled_envelopes",
                "pending_scheduled_reveals",
                "pending_mutations",
            ] {
                if table_exists(&tx, table)? {
                    tx.execute(&format!("DELETE FROM {table}"), [])
                        .map_err(map_corrupt_error)?;
                }
            }
            tx.commit().map_err(map_corrupt_error)?;
        }
        conn.execute_batch("PRAGMA secure_delete = ON; PRAGMA wal_checkpoint(TRUNCATE); VACUUM;")
            .map_err(map_corrupt_error)?;
    }
    for suffix in ["-wal", "-shm", "-journal"] {
        let _ = remove(&with_suffix(partial, suffix));
    }
    File::open(partial)?.sync_all()?;
    Ok(())
}
