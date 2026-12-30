use super::SqliteChatStore;
use rusqlite::{OptionalExtension, Transaction, params};

use super::chats::{chat_from_row, write_chat};
use super::labels::label_ids_for_chat;
use super::message_query::{query_messages, read_message};
use super::message_write::{reindex, take_media_columns, write_message};
use super::schema::{CHAT_COLUMNS, MESSAGE_COLUMNS};
use super::sql::{path_text, to_json};
use crate::domain::{
    ChatId, ChatSummary, MediaPreview, MessageId, MessageItem, MessageKind, ReceiptState, UserId,
    last_sender_of,
};
use crate::storage::Result;

impl SqliteChatStore {
    pub fn merge_chat_atomic(&self, from: &ChatId, into: &ChatId) -> Result<Option<(ChatSummary, bool)>> {
        if from == into {
            return Ok(None);
        }
        let now = self.query_now();
        self.with_tx(|tx| {
        let chat_sql = format!("SELECT {CHAT_COLUMNS} FROM chats WHERE id = ?1");
        let old_opt = tx
            .prepare_cached(&chat_sql)?
            .query_row([&from.0], |row| Ok(chat_from_row(row)))
            .optional()?
            .transpose()?;
        let mut existing_target = tx
            .prepare_cached(&chat_sql)?
            .query_row([&into.0], |row| Ok(chat_from_row(row)))
            .optional()?
            .transpose()?;
        let Some(mut old) = old_opt else {
            let has_orphan_msgs: bool = tx
                .prepare_cached("SELECT EXISTS(SELECT 1 FROM messages WHERE chat_id = ?1)")?
                .query_row([&from.0], |row| row.get(0))?;
            let (moved_any, _dup_unread) = if has_orphan_msgs {
                migrate_messages_and_metadata(tx, from, into, now)?
            } else {
                (false, 0)
            };
            let outcome = super::chat_merge_aux::merge_aux_tables(
                tx,
                from,
                into,
                existing_target.is_none(),
            )?;
            if has_orphan_msgs {
                cleanup_merged_source_messages(tx, from, now)?;
            }
            super::chat_merge_aux::remap_user_in_group_messages_in_tx(tx, &from.0, &into.0)?;
            let Some(mut target) = existing_target else {
                return Ok(None);
            };
            let gained_deferred = outcome
                .deferred_from
                .is_some_and(|flags| !flags.is_empty());
            if !(has_orphan_msgs
                || outcome.gained_favorite
                || outcome.gained_labels
                || gained_deferred)
            {
                return Ok(None);
            }
            if let Some(flags) = outcome.deferred_from {
                super::chat_merge_aux::apply_deferred_flags(&mut target, flags);
                if flags.favorite == Some(true) {
                    tx.execute(
                        "INSERT OR IGNORE INTO favorite_chats (chat_id) VALUES (?1)",
                        [&into.0],
                    )?;
                } else if flags.favorite == Some(false) {
                    tx.execute("DELETE FROM favorite_chats WHERE chat_id = ?1", [&into.0])?;
                }
            }
            if outcome.gained_favorite && outcome.deferred_from.and_then(|f| f.favorite).is_none() {
                target.favorite = true;
            }
            if has_orphan_msgs {
                let filter = super::expiry::not_expired_sql("", now);
                let latest_sql = format!(
                    "SELECT {MESSAGE_COLUMNS} FROM messages
                     WHERE chat_id = ?1 AND {filter}
                     ORDER BY timestamp DESC, seq DESC, id DESC LIMIT 1"
                );
                if let Some(newest) = query_messages(tx, &latest_sql, [&into.0])?.pop() {
                    apply_last_message(&mut target, &newest);
                } else {
                    super::chat_merge_aux::clear_last_message(&mut target);
                }
            }
            write_chat(tx, &target)?;
            target.label_ids = label_ids_for_chat(tx, &into.0)?;
            return Ok(Some((target, moved_any)));
        };
        let from_marked_unread: bool = tx
            .prepare_cached("SELECT marked_unread FROM chats WHERE id = ?1")?
            .query_row([&from.0], |row| row.get(0))
            .optional()?
            .unwrap_or(false);
        let into_marked_unread: bool = tx
            .prepare_cached("SELECT marked_unread FROM chats WHERE id = ?1")?
            .query_row([&into.0], |row| row.get(0))
            .optional()?
            .unwrap_or(false);
        old.label_ids = label_ids_for_chat(tx, &from.0)?;
        if let Some(chat) = existing_target.as_mut() {
            chat.label_ids = label_ids_for_chat(tx, &into.0)?;
        }
        let (moved_any, dup_unread) = migrate_messages_and_metadata(tx, from, into, now)?;
        let outcome = super::chat_merge_aux::merge_aux_tables(tx, from, into, true)?;
        let mut merged = merge_chat_summaries(old, existing_target, into, dup_unread);
        let deferred_into: Option<crate::storage::StoredChatFlags> = tx
            .prepare_cached("SELECT flags_json FROM deferred_chat_flags WHERE chat_id = ?1")?
            .query_row([&into.0], |row| row.get::<_, String>(0))
            .optional()?
            .map(|json| serde_json::from_str(&json))
            .transpose()?;
        let effective_deferred = deferred_into.or(outcome.deferred_from);
        if let Some(flags) = effective_deferred {
            super::chat_merge_aux::apply_deferred_flags(&mut merged, flags);
            if flags.favorite == Some(true) {
                tx.execute(
                    "INSERT OR IGNORE INTO favorite_chats (chat_id) VALUES (?1)",
                    [&into.0],
                )?;
            } else if flags.favorite == Some(false) {
                tx.execute("DELETE FROM favorite_chats WHERE chat_id = ?1", [&into.0])?;
            }
        }
        if outcome.gained_favorite && effective_deferred.and_then(|f| f.favorite).is_none() {
            merged.favorite = true;
        }
        tx.execute(
            "DELETE FROM deferred_chat_flags WHERE chat_id = ?1 OR chat_id = ?2",
            params![&from.0, &into.0],
        )?;
        let filter = super::expiry::not_expired_sql("", self.query_now());
        let latest_sql = format!(
            "SELECT {MESSAGE_COLUMNS} FROM messages
             WHERE chat_id = ?1 AND {filter}
             ORDER BY timestamp DESC, seq DESC, id DESC LIMIT 1"
        );
        if let Some(newest) = query_messages(tx, &latest_sql, [&into.0])?.pop() {
            apply_last_message(&mut merged, &newest);
        } else {
            super::chat_merge_aux::clear_last_message(&mut merged);
        }
        let merged_marked_unread = from_marked_unread || into_marked_unread;
        if merged_marked_unread {
            merged.unread_count = merged.unread_count.max(1);
        }
        write_chat(tx, &merged)?;
        if merged_marked_unread {
            tx.execute(
                "UPDATE chats SET marked_unread = 1 WHERE id = ?1",
                [&into.0],
            )?;
        }
        cleanup_merged_source_messages(tx, from, now)?;
        tx.execute("DELETE FROM chats WHERE id = ?1", [&from.0])?;
        super::chat_merge_aux::remap_user_in_group_messages_in_tx(tx, &from.0, &into.0)?;
        Ok(Some((merged, moved_any)))
    })
    }
}

fn migrate_messages_and_metadata(
    tx: &Transaction<'_>,
    from: &ChatId,
    into: &ChatId,
    now: i64,
) -> Result<(bool, u32)> {
    let _ = super::chat_merge_aux::merge_cutoffs_and_tombstones(tx, from, into)?;
    let (cleared_before, deleted_at): (i64, i64) = tx
        .prepare_cached(
            "SELECT cleared_before, deleted_at FROM chat_history_cutoffs WHERE chat_id = ?1",
        )?
        .query_row([&into.0], |row| Ok((row.get(0)?, row.get(1)?)))
        .optional()?
        .unwrap_or((0, 0));
    let into_tombstones: std::collections::HashSet<String> = {
        let mut stmt = tx.prepare_cached(
            "SELECT message_id FROM deleted_message_tombstones WHERE chat_id = ?1
             UNION
             SELECT message_id FROM expired_message_tombstones WHERE chat_id = ?1",
        )?;
        let rows = stmt.query_map([&into.0], |row| row.get(0))?;
        rows.collect::<rusqlite::Result<_>>()?
    };
    let msgs_sql = format!(
        "SELECT {MESSAGE_COLUMNS} FROM messages WHERE chat_id = ?1 ORDER BY timestamp, seq, id"
    );
    let source_msgs = query_messages(tx, &msgs_sql, [&from.0])?;
    let mut moved_any = false;
    let mut dup_unread: u32 = 0;
    type ExtraColumns = (Option<Vec<u8>>, Option<String>, Option<Vec<u8>>, i64);
    for mut message in source_msgs {
        let deleted_by_cutoff =
            deleted_at > 0 && message.timestamp > 0 && message.timestamp <= deleted_at;
        let cleared_by_cutoff = !message.starred
            && cleared_before > 0
            && message.timestamp > 0
            && message.timestamp <= cleared_before;
        let base = if message.ephemeral_start > 0 { message.ephemeral_start } else { message.timestamp };
        let already_expired = !message.kept
            && !matches!(message.kind, MessageKind::System(_) | MessageKind::Call { .. })
            && message.ephemeral_expiration > 0
            && base > 0
            && base.saturating_add(i64::from(message.ephemeral_expiration)) <= now;
        if into_tombstones.contains(&message.id.0) || deleted_by_cutoff || cleared_by_cutoff || already_expired {
            continue;
        }
        let extra: Option<ExtraColumns> = tx
            .prepare_cached(
                "SELECT raw_proto, wire_sender, media_sha256, edited_at
                 FROM messages WHERE chat_id = ?1 AND id = ?2",
            )?
            .query_row([&from.0, &message.id.0], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
            })
            .optional()?;
        let (raw, wire, sha256, edited_at) = extra.unwrap_or((None, None, None, 0));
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
            reconcile_duplicate_message(
                tx,
                into,
                &message,
                &existing,
                DuplicateSource {
                    raw: raw.as_deref(),
                    wire: wire.as_deref(),
                    edited_at,
                    now,
                },
            )?;
            backfill_media_from(tx, from, into, &message.id)?;
            continue;
        }
        message.reactions.clear();
        let sanitized = super::messages::sanitize_message_for_storage(&message);
        write_message(tx, &sanitized)?;
        if message.seq > 0 {
            tx.execute(
                "UPDATE messages SET seq = ?3 WHERE chat_id = ?1 AND id = ?2",
                params![&into.0, &message.id.0, message.seq],
            )?;
        }
        moved_any = true;
        if let Some(raw) = raw {
            tx.execute(
                "UPDATE messages SET raw_proto = ?3
                 WHERE chat_id = ?1 AND id = ?2 AND deleted = 0 AND view_once_opened = 0",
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
        if edited_at > 0 {
            tx.execute(
                "UPDATE messages SET edited_at = ?3 WHERE chat_id = ?1 AND id = ?2",
                params![&into.0, &message.id.0, edited_at],
            )?;
        }
    }
    tx.execute(
        "INSERT INTO message_reactions
             (chat_id, message_id, sender_id, emoji, sender_name, timestamp)
         SELECT ?2, r.message_id, CASE WHEN r.sender_id = ?1 THEN ?2 ELSE r.sender_id END,
                r.emoji, r.sender_name, r.timestamp
         FROM message_reactions r
         WHERE r.chat_id = ?1
           AND EXISTS (SELECT 1 FROM messages m WHERE m.chat_id = ?2 AND m.id = r.message_id)
         ON CONFLICT (chat_id, message_id, sender_id) DO UPDATE SET
             emoji = CASE
                 WHEN excluded.timestamp > message_reactions.timestamp
                 THEN excluded.emoji
                 ELSE message_reactions.emoji
             END,
             sender_name = CASE
                 WHEN excluded.timestamp > message_reactions.timestamp
                 THEN COALESCE(excluded.sender_name, message_reactions.sender_name)
                 ELSE COALESCE(message_reactions.sender_name, excluded.sender_name)
             END,
             timestamp = MAX(message_reactions.timestamp, excluded.timestamp)",
        params![&from.0, &into.0],
    )?;
    tx.execute(
        "INSERT OR IGNORE INTO message_labels (chat_id, message_id, label_id)
         SELECT ?2, l.message_id, l.label_id
         FROM message_labels l
         WHERE l.chat_id = ?1
           AND EXISTS (SELECT 1 FROM messages m WHERE m.chat_id = ?2 AND m.id = l.message_id)",
        params![&from.0, &into.0],
    )?;
    tx.execute("DELETE FROM message_labels WHERE chat_id = ?1", [&from.0])?;
    tx.execute(
        "INSERT INTO message_receipts
             (chat_id, message_id, user_id, delivered_at, read_at, played_at)
         SELECT ?2, r.message_id, CASE WHEN r.user_id = ?1 THEN ?2 ELSE r.user_id END,
                r.delivered_at, r.read_at, r.played_at
         FROM message_receipts r
         WHERE r.chat_id = ?1
           AND EXISTS (SELECT 1 FROM messages m WHERE m.chat_id = ?2 AND m.id = r.message_id)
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
    Ok((moved_any, dup_unread))
}

fn collect_paths_for_chat(
    tx: &Transaction<'_>,
    chat: &ChatId,
) -> Result<Vec<crate::storage::PendingDeleteFile>> {
    let mut stmt = tx.prepare_cached(
        "SELECT kind_json, media_local_path, media_thumbnail_path, link_preview_json
         FROM messages WHERE chat_id = ?1",
    )?;
    let mut rows = stmt.query([&chat.0])?;
    let mut files = Vec::new();
    while let Some(row) = rows.next()? {
        let kind_json: String = row.get(0)?;
        let local: Option<String> = row.get(1)?;
        let thumb: Option<String> = row.get(2)?;
        let link: Option<String> = row.get(3)?;
        files.extend(super::pending_files::collect_message_delete_files(
            &kind_json,
            local.as_deref(),
            thumb.as_deref(),
            link.as_deref(),
        ));
    }
    Ok(files)
}

fn cleanup_merged_source_messages(tx: &Transaction<'_>, from: &ChatId, now: i64) -> Result<()> {
    let files = collect_paths_for_chat(tx, from)?;
    tx.execute(
        "DELETE FROM message_reactions WHERE chat_id = ?1",
        [&from.0],
    )?;
    tx.execute("DELETE FROM message_receipts WHERE chat_id = ?1", [&from.0])?;
    tx.execute("DELETE FROM messages_fts WHERE chat_id = ?1", [&from.0])?;
    tx.execute("DELETE FROM messages WHERE chat_id = ?1", [&from.0])?;
    if !files.is_empty() {
        super::pending_files::queue_unreferenced_files(tx, &files, now)?;
    }
    Ok(())
}

pub(super) struct DuplicateSource<'a> {
    raw: Option<&'a [u8]>,
    wire: Option<&'a str>,
    edited_at: i64,
    now: i64,
}

pub(super) fn reconcile_duplicate_message(
    tx: &Transaction<'_>,
    into: &ChatId,
    message: &MessageItem,
    existing: &MessageItem,
    source: DuplicateSource<'_>,
) -> Result<()> {
    let DuplicateSource {
        raw,
        wire,
        edited_at: source_edited_at,
        now,
    } = source;
    let final_deleted = existing.deleted || message.deleted;
    let final_opened = existing.view_once_opened || message.view_once_opened;
    let final_view_once = existing.view_once || message.view_once;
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
        let upgrade_row: Option<(i64, Option<String>)> = tx
            .prepare_cached(
                "SELECT row_id, media_thumbnail_path FROM messages WHERE chat_id = ?1 AND id = ?2",
            )?
            .query_row([&into.0, &message.id.0], |row| {
                Ok((row.get(0)?, row.get(1)?))
            })
            .optional()?;
        tx.execute(
            "UPDATE messages
             SET view_once = 1, media_sha256 = NULL, media_thumbnail_path = NULL
             WHERE chat_id = ?1 AND id = ?2",
            [&into.0, &message.id.0],
        )?;
        if let Some((upgrade_row_id, thumb)) = upgrade_row {
            tx.execute("DELETE FROM messages_fts WHERE rowid = ?1", [upgrade_row_id])?;
            if let Some(thumb) = thumb {
                let files = vec![crate::storage::PendingDeleteFile {
                    path: std::path::PathBuf::from(thumb),
                    owner: None,
                }];
                super::pending_files::queue_unreferenced_files(tx, &files, now)?;
            }
        }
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
    if !final_deleted
        && !final_opened
        && existing.link_preview.is_none()
        && message.link_preview.is_some()
    {
        tx.execute(
            "UPDATE messages SET link_preview_json = ?3 WHERE chat_id = ?1 AND id = ?2",
            params![
                &into.0,
                &message.id.0,
                message.link_preview.as_ref().map(to_json).transpose()?,
            ],
        )?;
    }
    let meta: Option<(i64, i64)> = tx
        .prepare_cached("SELECT row_id, edited_at FROM messages WHERE chat_id = ?1 AND id = ?2")?
        .query_row([&into.0, &message.id.0], |r| Ok((r.get(0)?, r.get(1)?)))
        .optional()?;
    let (row_id, existing_edited_at) = meta.map_or((None, 0), |(r, e)| (Some(r), e));
    if final_deleted {
        super::messages::scrub_deleted_in_tx(tx, into, &message.id, now)?;
    } else if final_opened {
        let _ = super::message_state::scrub_view_once_in_tx(tx, into, &message.id, now)?;
    } else if existing.kind == MessageKind::Unavailable
        && message.kind != MessageKind::Unavailable
    {
        let mut kind = super::messages::sanitize_kind_for_storage(&message.kind).into_owned();
        let media = take_media_columns(&mut kind);
        let kind_json = super::messages::encode_kind_for_storage(&kind)?;
        if kind_json == "\"Unsupported\"" && !matches!(kind, MessageKind::Unsupported) {
            kind = MessageKind::Unsupported;
        }
        let next_timestamp = if message.timestamp > 0 {
            placeholder_timestamp(existing.timestamp, message.timestamp)
        } else {
            existing.timestamp
        };
        let reply_json = message.reply_to.as_ref().map(to_json).transpose()?;
        let mentions_json = (!message.mentions.is_empty())
            .then(|| to_json(&message.mentions))
            .transpose()?;
        let status_json = media.status.as_ref().map(to_json).transpose()?;
        tx.execute(
            "UPDATE messages SET
                 timestamp = ?3,
                 kind_json = ?4,
                 reply_json = COALESCE(?5, reply_json),
                 mentions_json = COALESCE(?6, mentions_json),
                 edited = MAX(edited, ?7),
                 edited_at = MAX(edited_at, ?11),
                 media_local_path = COALESCE(?8, media_local_path),
                 media_thumbnail_path = COALESCE(?9, media_thumbnail_path),
                 media_status_json = COALESCE(?10, media_status_json)
             WHERE chat_id = ?1 AND id = ?2",
            params![
                &into.0,
                &message.id.0,
                next_timestamp,
                &kind_json,
                reply_json,
                mentions_json,
                message.edited,
                path_text(media.local_path.as_deref())?,
                path_text(media.thumbnail_path.as_deref())?,
                status_json,
                source_edited_at,
            ],
        )?;
        if let Some(raw) = raw {
            tx.execute(
                "UPDATE messages SET raw_proto = ?3
                 WHERE chat_id = ?1 AND id = ?2 AND deleted = 0 AND view_once_opened = 0",
                params![&into.0, &message.id.0, raw],
            )?;
        }
        if let Some(wire) = wire {
            tx.execute(
                "UPDATE messages SET wire_sender = COALESCE(?3, wire_sender)
                 WHERE chat_id = ?1 AND id = ?2",
                params![&into.0, &message.id.0, wire],
            )?;
        }
        if let Some(row_id) = row_id {
            reindex(
                tx,
                row_id,
                into,
                &message.id,
                &kind,
                false,
                final_view_once,
            )?;
        }
    } else if !final_view_once
        && message.edited
        && (!existing.edited || source_edited_at > existing_edited_at)
    {
        let mut kind = super::messages::sanitize_kind_for_storage(&message.kind).into_owned();
        let _ = take_media_columns(&mut kind);
        let kind_json = super::messages::encode_kind_for_storage(&kind)?;
        if kind_json == "\"Unsupported\"" && !matches!(kind, MessageKind::Unsupported) {
            kind = MessageKind::Unsupported;
        }
        tx.execute(
            "UPDATE messages SET kind_json = ?3, edited = 1, edited_at = MAX(edited_at, ?4)
             WHERE chat_id = ?1 AND id = ?2",
            params![
                &into.0,
                &message.id.0,
                kind_json,
                source_edited_at,
            ],
        )?;
        if let Some(raw) = raw {
            tx.execute(
                "UPDATE messages SET raw_proto = ?3
                 WHERE chat_id = ?1 AND id = ?2 AND deleted = 0 AND view_once_opened = 0",
                params![&into.0, &message.id.0, raw],
            )?;
        }
        if let Some(row_id) = row_id {
            reindex(
                tx,
                row_id,
                into,
                &message.id,
                &kind,
                false,
                final_view_once,
            )?;
        }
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
             media_thumbnail_path = CASE
                 WHEN view_once = 0 THEN COALESCE(media_thumbnail_path,
                     (SELECT media_thumbnail_path FROM messages WHERE chat_id = ?1 AND id = ?3))
                 ELSE NULL END,
             media_sha256 = CASE
                 WHEN view_once = 0 THEN COALESCE(media_sha256,
                     (SELECT media_sha256 FROM messages WHERE chat_id = ?1 AND id = ?3))
                 ELSE NULL END
         WHERE chat_id = ?2 AND id = ?3 AND deleted = 0 AND view_once_opened = 0",
        params![&from.0, &into.0, &id.0],
    )?;
    Ok(())
}

fn apply_last_message(chat: &mut ChatSummary, message: &MessageItem) {
    chat.last_message_preview = if message.deleted {
        "This message was deleted".to_owned()
    } else {
        message.preview()
    };
    chat.last_mentions = if message.deleted {
        Vec::new()
    } else {
        message.mentions.clone()
    };
    chat.last_sender = last_sender_of(message);
    chat.last_media = MediaPreview::of(message);
    chat.last_message_ts = message.timestamp;
    chat.last_message_outgoing = message.outgoing;
    chat.last_receipt = message.outgoing.then_some(message.receipt);
}

fn placeholder_timestamp(placeholder_ts: i64, new_ts: i64) -> i64 {
    if placeholder_ts > 0 && placeholder_ts <= new_ts {
        placeholder_ts
    } else {
        new_ts
    }
}

fn fallback_name(jid: &str) -> String {
    if let Some(phone) = jid
        .strip_suffix("@s.whatsapp.net")
        .filter(|user| !user.is_empty() && user.bytes().all(|b| b.is_ascii_digit()))
    {
        format!("+{phone}")
    } else if jid.ends_with("@g.us") {
        "Group".to_owned()
    } else {
        jid.split('@').next().unwrap_or(jid).to_owned()
    }
}

fn is_fallback_title(title: &str, chat_id: &ChatId, other_id: &ChatId) -> bool {
    let trimmed = title.trim();
    if trimmed.is_empty() {
        return true;
    }
    let local = chat_id.0.split('@').next().unwrap_or(&chat_id.0);
    let other_local = other_id.0.split('@').next().unwrap_or(&other_id.0);
    let is_plus_digits = trimmed
        .strip_prefix('+')
        .is_some_and(|digits| !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()));
    trimmed == fallback_name(&chat_id.0)
        || trimmed == chat_id.0
        || trimmed == local
        || trimmed == other_local
        || is_plus_digits
}

pub(super) fn merge_chat_summaries(
    old: ChatSummary,
    existing_target: Option<ChatSummary>,
    into: &ChatId,
    dup_unread: u32,
) -> ChatSummary {
    match existing_target {
        Some(mut chat) => {
            if is_fallback_title(&chat.title, into, &old.id)
                && !is_fallback_title(&old.title, &old.id, into)
            {
                chat.title = old.title.clone();
                chat.initials = old.initials.clone();
            }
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
            chat.archived |= old.archived;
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
#[cfg(test)]
mod tests_hardening;
