use super::SqliteChatStore;
use rusqlite::{OptionalExtension, Transaction, params};

use super::chats::{chat_from_row, write_chat};
use super::labels::label_ids_for_chat;
use super::message_query::{query_messages, read_message};
use super::message_write::{reindex, write_message};
use super::schema::{CHAT_COLUMNS, MESSAGE_COLUMNS};
use super::sql::to_json;
use crate::domain::{ChatId, ChatSummary, MessageId, MessageItem, ReceiptState, UserId};
use crate::storage::Result;

pub(super) fn merge_chat_atomic(
    store: &SqliteChatStore,
    from: &ChatId,
    into: &ChatId,
) -> Result<Option<(ChatSummary, bool)>> {
    if from == into {
        return Ok(None);
    }
    store.with_tx(|tx| {
        let chat_sql = format!("SELECT {CHAT_COLUMNS} FROM chats WHERE id = ?1");
        let Some(mut old) = tx
            .prepare_cached(&chat_sql)?
            .query_row([&from.0], |row| Ok(chat_from_row(row)))
            .optional()?
            .transpose()?
        else {
            return Ok(None);
        };
        let mut existing_target = tx
            .prepare_cached(&chat_sql)?
            .query_row([&into.0], |row| Ok(chat_from_row(row)))
            .optional()?
            .transpose()?;
        old.label_ids = label_ids_for_chat(tx, &from.0)?;
        if let Some(chat) = existing_target.as_mut() {
            chat.label_ids = label_ids_for_chat(tx, &into.0)?;
        }
        tx.execute(
            "INSERT OR IGNORE INTO chat_labels (chat_id, label_id)
             SELECT ?2, label_id FROM chat_labels WHERE chat_id = ?1",
            params![&from.0, &into.0],
        )?;
        tx.execute("DELETE FROM chat_labels WHERE chat_id = ?1", [&from.0])?;
        tx.execute(
            "INSERT OR IGNORE INTO message_labels (chat_id, message_id, label_id)
             SELECT ?2, message_id, label_id FROM message_labels WHERE chat_id = ?1",
            params![&from.0, &into.0],
        )?;
        tx.execute("DELETE FROM message_labels WHERE chat_id = ?1", [&from.0])?;
        super::drafts::merge_drafts(tx, from, into)?;
        tx.execute(
            "UPDATE OR IGNORE chat_themes SET chat_id = ?2 WHERE chat_id = ?1",
            params![&from.0, &into.0],
        )?;
        tx.execute("DELETE FROM chat_themes WHERE chat_id = ?1", [&from.0])?;
        let msgs_sql = format!(
            "SELECT {MESSAGE_COLUMNS} FROM messages WHERE chat_id = ?1 ORDER BY timestamp, seq, id"
        );
        let source_msgs = query_messages(tx, &msgs_sql, [&from.0])?;
        let mut moved_any = false;
        let mut dup_unread: u32 = 0;
        type ExtraColumns = (Option<Vec<u8>>, Option<String>, Option<Vec<u8>>);
        for mut message in source_msgs {
            let extra: Option<ExtraColumns> = tx
                .prepare_cached(
                    "SELECT raw_proto, wire_sender, media_sha256
                     FROM messages WHERE chat_id = ?1 AND id = ?2",
                )?
                .query_row([&from.0, &message.id.0], |row| {
                    Ok((row.get(0)?, row.get(1)?, row.get(2)?))
                })
                .optional()?;
            let (raw, wire, sha256) = extra.unwrap_or((None, None, None));
            message.chat_id = into.clone();
            if message.sender_id.as_str() == from.as_str() {
                message.sender_id = UserId::new(into.as_str());
            }
            for reaction in &mut message.reactions {
                if reaction.sender_id.as_str() == from.as_str() {
                    reaction.sender_id = UserId::new(into.as_str());
                }
            }
            if let Some(existing) = read_message(tx, into, &message.id)? {
                if !message.outgoing && message.receipt != ReceiptState::Read {
                    dup_unread = dup_unread.saturating_add(1);
                }
                reconcile_duplicate_message(tx, into, &message, &existing, raw.as_deref())?;
                backfill_media_from(tx, from, into, &message.id)?;
                continue;
            }
            write_message(tx, &message)?;
            if message.seq > 0 {
                tx.execute(
                    "UPDATE messages SET seq = ?3 WHERE chat_id = ?1 AND id = ?2",
                    params![&into.0, &message.id.0, message.seq],
                )?;
            }
            moved_any = true;
            if let Some(raw) = raw {
                tx.execute(
                    "UPDATE messages SET raw_proto = ?3 WHERE chat_id = ?1 AND id = ?2",
                    params![&into.0, &message.id.0, raw],
                )?;
            }
            if let Some(wire) = wire {
                tx.execute(
                    "UPDATE messages SET wire_sender = ?3 WHERE chat_id = ?1 AND id = ?2",
                    params![&into.0, &message.id.0, wire],
                )?;
            }
            if let Some(sha256) = sha256 {
                tx.execute(
                    "UPDATE messages SET media_sha256 = ?3 WHERE chat_id = ?1 AND id = ?2",
                    params![&into.0, &message.id.0, sha256],
                )?;
            }
        }
        tx.execute(
            "UPDATE pending_mutations SET chat_id = ?2 WHERE chat_id = ?1",
            params![&from.0, &into.0],
        )?;
        tx.execute(
            "UPDATE pending_mutations SET author_id = ?2 WHERE author_id = ?1",
            params![&from.0, &into.0],
        )?;
        tx.execute(
            "INSERT OR REPLACE INTO message_secrets (chat_id, message_id, secret)
             SELECT ?2, message_id, secret FROM message_secrets WHERE chat_id = ?1",
            params![&from.0, &into.0],
        )?;
        tx.execute(
            "INSERT INTO message_receipts
                 (chat_id, message_id, user_id, delivered_at, read_at, played_at)
             SELECT ?2, message_id, user_id, delivered_at, read_at, played_at
             FROM message_receipts WHERE chat_id = ?1
             ON CONFLICT (chat_id, message_id, user_id) DO UPDATE SET
                 delivered_at = CASE
                     WHEN message_receipts.delivered_at IS NULL THEN excluded.delivered_at
                     WHEN excluded.delivered_at IS NULL THEN message_receipts.delivered_at
                     ELSE MIN(message_receipts.delivered_at, excluded.delivered_at)
                 END,
                 read_at = CASE
                     WHEN message_receipts.read_at IS NULL THEN excluded.read_at
                     WHEN excluded.read_at IS NULL THEN message_receipts.read_at
                     ELSE MIN(message_receipts.read_at, excluded.read_at)
                 END,
                 played_at = CASE
                     WHEN message_receipts.played_at IS NULL THEN excluded.played_at
                     WHEN excluded.played_at IS NULL THEN message_receipts.played_at
                     ELSE MIN(message_receipts.played_at, excluded.played_at)
                 END",
            params![&from.0, &into.0],
        )?;
        let merged = merge_chat_summaries(old, existing_target, into, dup_unread);
        write_chat(tx, &merged)?;
        tx.execute("DELETE FROM message_secrets WHERE chat_id = ?1", [&from.0])?;
        tx.execute(
            "DELETE FROM message_reactions WHERE chat_id = ?1",
            [&from.0],
        )?;
        tx.execute("DELETE FROM message_receipts WHERE chat_id = ?1", [&from.0])?;
        tx.execute("DELETE FROM messages_fts WHERE chat_id = ?1", [&from.0])?;
        tx.execute("DELETE FROM messages WHERE chat_id = ?1", [&from.0])?;
        tx.execute("DELETE FROM chats WHERE id = ?1", [&from.0])?;
        Ok(Some((merged, moved_any)))
    })
}

pub(super) fn reconcile_duplicate_message(
    tx: &Transaction<'_>,
    into: &ChatId,
    message: &MessageItem,
    existing: &MessageItem,
    raw: Option<&[u8]>,
) -> Result<()> {
    if message.starred && !existing.starred {
        tx.execute(
            "UPDATE messages SET starred = 1 WHERE chat_id = ?1 AND id = ?2",
            [&into.0, &message.id.0],
        )?;
    }
    if message.forwarded && !existing.forwarded {
        tx.execute(
            "UPDATE messages SET forwarded = 1 WHERE chat_id = ?1 AND id = ?2",
            [&into.0, &message.id.0],
        )?;
    }
    if message.view_once && !existing.view_once {
        tx.execute(
            "UPDATE messages SET view_once = 1 WHERE chat_id = ?1 AND id = ?2",
            [&into.0, &message.id.0],
        )?;
    }
    if message.view_once_opened && !existing.view_once_opened {
        tx.execute(
            "UPDATE messages SET view_once_opened = 1 WHERE chat_id = ?1 AND id = ?2",
            [&into.0, &message.id.0],
        )?;
    }
    if message.kept && !existing.kept {
        tx.execute(
            "UPDATE messages SET kept = 1 WHERE chat_id = ?1 AND id = ?2",
            [&into.0, &message.id.0],
        )?;
    }
    if message.ephemeral_expiration > existing.ephemeral_expiration {
        tx.execute(
            "UPDATE messages SET ephemeral_expiration = ?3 WHERE chat_id = ?1 AND id = ?2",
            params![&into.0, &message.id.0, message.ephemeral_expiration],
        )?;
    }
    if message.ephemeral_start > 0 && message.ephemeral_start != existing.ephemeral_start {
        tx.execute(
            "UPDATE messages SET ephemeral_start = ?3 WHERE chat_id = ?1 AND id = ?2",
            params![&into.0, &message.id.0, message.ephemeral_start],
        )?;
    }
    if existing.link_preview.is_none() && message.link_preview.is_some() {
        tx.execute(
            "UPDATE messages SET link_preview_json = ?3 WHERE chat_id = ?1 AND id = ?2",
            params![
                &into.0,
                &message.id.0,
                message.link_preview.as_ref().map(to_json).transpose()?,
            ],
        )?;
    }
    let row_id: Option<i64> = tx
        .prepare_cached("SELECT row_id FROM messages WHERE chat_id = ?1 AND id = ?2")?
        .query_row([&into.0, &message.id.0], |r| r.get(0))
        .optional()?;
    if message.deleted && !existing.deleted {
        tx.execute(
            "UPDATE messages SET deleted = 1 WHERE chat_id = ?1 AND id = ?2",
            [&into.0, &message.id.0],
        )?;
        if let Some(row_id) = row_id {
            tx.execute("DELETE FROM messages_fts WHERE rowid = ?1", [row_id])?;
        }
    } else if message.edited && !existing.edited && !existing.deleted {
        tx.execute(
            "UPDATE messages SET kind_json = ?3, edited = 1 WHERE chat_id = ?1 AND id = ?2",
            params![&into.0, &message.id.0, to_json(&message.kind)?],
        )?;
        if let Some(raw) = raw {
            tx.execute(
                "UPDATE messages SET raw_proto = ?3 WHERE chat_id = ?1 AND id = ?2",
                params![&into.0, &message.id.0, raw],
            )?;
        }
        if let Some(row_id) = row_id {
            reindex(tx, row_id, into, &message.id, &message.kind, false)?;
        }
    }
    for reaction in message.reactions.iter().filter(|r| !r.emoji.is_empty()) {
        tx.execute(
            "INSERT OR IGNORE INTO message_reactions (chat_id, message_id, sender_id, emoji, sender_name)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                &into.0,
                &message.id.0,
                &reaction.sender_id.0,
                &reaction.emoji,
                &reaction.sender_name,
            ],
        )?;
    }
    let next_receipt = existing.receipt.advance(message.receipt);
    if next_receipt != existing.receipt {
        tx.execute(
            "UPDATE messages SET receipt = ?3 WHERE chat_id = ?1 AND id = ?2",
            params![&into.0, &message.id.0, to_json(&next_receipt)?],
        )?;
    }
    Ok(())
}

pub(super) fn backfill_media_from(
    tx: &Transaction<'_>,
    from: &ChatId,
    into: &ChatId,
    id: &MessageId,
) -> Result<()> {
    tx.execute(
        "UPDATE messages SET
             raw_proto = COALESCE(raw_proto,
                 (SELECT raw_proto FROM messages WHERE chat_id = ?1 AND id = ?3)),
             wire_sender = COALESCE(wire_sender,
                 (SELECT wire_sender FROM messages WHERE chat_id = ?1 AND id = ?3)),
             media_status_json = CASE
                 WHEN media_local_path IS NULL
                      AND (SELECT media_local_path FROM messages WHERE chat_id = ?1 AND id = ?3) IS NOT NULL
                 THEN (SELECT media_status_json FROM messages WHERE chat_id = ?1 AND id = ?3)
                 ELSE media_status_json END,
             media_local_path = COALESCE(media_local_path,
                 (SELECT media_local_path FROM messages WHERE chat_id = ?1 AND id = ?3)),
             media_thumbnail_path = COALESCE(media_thumbnail_path,
                 (SELECT media_thumbnail_path FROM messages WHERE chat_id = ?1 AND id = ?3)),
             media_sha256 = COALESCE(media_sha256,
                 (SELECT media_sha256 FROM messages WHERE chat_id = ?1 AND id = ?3))
         WHERE chat_id = ?2 AND id = ?3",
        params![&from.0, &into.0, &id.0],
    )?;
    Ok(())
}

pub(super) fn merge_chat_summaries(
    old: ChatSummary,
    existing_target: Option<ChatSummary>,
    into: &ChatId,
    dup_unread: u32,
) -> ChatSummary {
    match existing_target {
        Some(mut chat) => {
            if old.last_message_ts > chat.last_message_ts {
                chat.last_message_ts = old.last_message_ts;
                chat.last_message_preview = old.last_message_preview.clone();
                chat.last_mentions = old.last_mentions.clone();
                chat.last_sender = old.last_sender.clone();
                chat.last_media = old.last_media;
                chat.last_message_outgoing = old.last_message_outgoing;
                chat.last_receipt = old.last_receipt;
            }
            chat.pinned |= old.pinned;
            chat.muted_until = match (chat.muted_until, old.muted_until) {
                (Some(a), Some(b)) => Some(a.max(b)),
                (a, b) => a.or(b),
            };
            if chat.avatar_path.is_none() {
                chat.avatar_path = old.avatar_path.clone();
            }
            if chat.ephemeral_expiration == 0 {
                chat.ephemeral_expiration = old.ephemeral_expiration;
            }
            if chat.pinned_message_id.is_none() {
                chat.pinned_message_id = old.pinned_message_id.clone();
                chat.pinned_until = old.pinned_until;
            }
            for pin in old.pinned_messages {
                if !chat
                    .pinned_messages
                    .iter()
                    .any(|existing| existing.message_id == pin.message_id)
                {
                    chat.pinned_messages.push(pin);
                }
            }
            while chat.pinned_messages.len() > 4 {
                let oldest = chat
                    .pinned_messages
                    .iter()
                    .enumerate()
                    .min_by_key(|(_, pin)| (pin.pinned_at, pin.message_id.as_str()))
                    .map(|(index, _)| index)
                    .unwrap_or(0);
                chat.pinned_messages.remove(oldest);
            }
            chat.sync_legacy_pin();
            if chat.notify_for == crate::domain::ChatNotify::All
                && old.notify_for != crate::domain::ChatNotify::All
            {
                chat.notify_for = old.notify_for;
            }
            chat.favorite |= old.favorite;
            chat.locked |= old.locked;
            for label in old.label_ids {
                if !chat.label_ids.contains(&label) {
                    chat.label_ids.push(label);
                }
            }
            chat.label_ids.sort();
            let added_unread = old.unread_count.saturating_sub(dup_unread);
            chat.unread_count = chat.unread_count.saturating_add(added_unread);
            chat
        }
        None => ChatSummary {
            id: into.clone(),
            last_mentions: old.last_mentions.clone(),
            ..old
        },
    }
}

#[cfg(test)]
mod tests;
