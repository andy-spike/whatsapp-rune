use rusqlite::{OptionalExtension, Transaction, params};

use super::SqliteChatStore;
use super::sql::to_json;
use crate::domain::{ChatId, ChatSummary, ContactInfo, UserId};
use crate::storage::{Result, StoredChatFlags};

pub(super) struct AuxMergeOutcome {
    pub(super) gained_favorite: bool,
    pub(super) gained_labels: bool,
    pub(super) deferred_from: Option<StoredChatFlags>,
}

pub(super) fn clear_last_message(chat: &mut ChatSummary) {
    chat.last_message_preview.clear();
    chat.last_message_ts = 0;
    chat.last_mentions.clear();
    chat.last_sender = None;
    chat.last_media = None;
    chat.last_message_outgoing = false;
    chat.last_receipt = None;
}

const UNMERGED_LID_PAIRS: &str = "SELECT l.lid, l.pn
FROM lid_pn_map l
WHERE l.lid != '' AND l.pn != '' AND (
    EXISTS(SELECT 1 FROM chats WHERE id = l.lid)
    OR EXISTS(SELECT 1 FROM messages WHERE chat_id = l.lid)
    OR EXISTS(SELECT 1 FROM messages WHERE sender_id = l.lid)
    OR EXISTS(SELECT 1 FROM message_reactions WHERE sender_id = l.lid)
    OR EXISTS(SELECT 1 FROM message_receipts WHERE user_id = l.lid)
    OR EXISTS(SELECT 1 FROM contacts WHERE id = l.lid)
    OR EXISTS(SELECT 1 FROM chat_labels WHERE chat_id = l.lid)
    OR EXISTS(SELECT 1 FROM favorite_chats WHERE chat_id = l.lid)
    OR EXISTS(SELECT 1 FROM deferred_chat_flags WHERE chat_id = l.lid)
    OR EXISTS(SELECT 1 FROM drafts WHERE chat_id = l.lid)
    OR EXISTS(SELECT 1 FROM chat_themes WHERE chat_id = l.lid)
    OR EXISTS(SELECT 1 FROM scheduled_messages WHERE chat_id = l.lid)
    OR EXISTS(SELECT 1 FROM pending_mutations WHERE chat_id = l.lid)
    OR EXISTS(SELECT 1 FROM message_secrets WHERE chat_id = l.lid)
    OR EXISTS(SELECT 1 FROM incoming_scheduled_envelopes WHERE chat_id = l.lid)
    OR EXISTS(SELECT 1 FROM pending_scheduled_reveals WHERE chat_id = l.lid)
    OR EXISTS(SELECT 1 FROM pending_read_receipts WHERE chat_id = l.lid)
    OR EXISTS(SELECT 1 FROM pending_unread_marks WHERE chat_id = l.lid)
    OR EXISTS(SELECT 1 FROM chat_history_cutoffs WHERE chat_id = l.lid)
    OR EXISTS(SELECT 1 FROM deleted_message_tombstones WHERE chat_id = l.lid)
    OR EXISTS(SELECT 1 FROM expired_message_tombstones WHERE chat_id = l.lid)
    OR EXISTS(SELECT 1 FROM community_comments WHERE chat_id = l.lid)
    OR EXISTS(SELECT 1 FROM contact_disappearing_defaults WHERE user_id = l.lid)
    OR EXISTS(SELECT 1 FROM offline_queue WHERE chat_id = l.lid)
    OR EXISTS(SELECT 1 FROM status_items WHERE author_id = l.lid)
    OR EXISTS(SELECT 1 FROM status_mutes WHERE user_id = l.lid)
    OR l.lid IN (
        SELECT json_extract(reply_json, '$.remote_jid') FROM messages WHERE reply_json IS NOT NULL
        UNION ALL
        SELECT json_extract(reply_json, '$.remote_jid') FROM drafts WHERE reply_json IS NOT NULL
        UNION ALL
        SELECT chat_id FROM call_logs
        UNION ALL
        SELECT peer_id FROM call_logs
        UNION ALL
        SELECT viewer_id FROM status_viewers
    )
)
ORDER BY l.lid ASC";

impl SqliteChatStore {
    pub fn list_unmerged_lid_pairs(&self) -> Result<Vec<(String, String)>> {
        let conn = self.read_conn();
        let mut stmt = conn.prepare_cached(UNMERGED_LID_PAIRS)?;
        let rows = stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn remap_user_in_group_messages(&self, from_lid: &UserId, into_pn: &UserId) -> Result<()> {
        if from_lid == into_pn {
            return Ok(());
        }
        self.with_tx(|tx| remap_user_in_group_messages_in_tx(tx, &from_lid.0, &into_pn.0))
    }
}

pub(super) fn remap_user_in_group_messages_in_tx(
    tx: &Transaction<'_>,
    from: &str,
    into: &str,
) -> Result<()> {
    if from == into {
        return Ok(());
    }
    tx.execute(
        "INSERT INTO message_reactions
             (chat_id, message_id, sender_id, emoji, sender_name, timestamp)
         SELECT chat_id, message_id, ?2, emoji, sender_name, timestamp
         FROM message_reactions WHERE sender_id = ?1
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
        params![from, into],
    )?;
    tx.execute("DELETE FROM message_reactions WHERE sender_id = ?1", [from])?;
    tx.execute(
        "INSERT INTO message_receipts
             (chat_id, message_id, user_id, delivered_at, read_at, played_at)
         SELECT chat_id, message_id, ?2, delivered_at, read_at, played_at
         FROM message_receipts WHERE user_id = ?1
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
        params![from, into],
    )?;
    tx.execute("DELETE FROM message_receipts WHERE user_id = ?1", [from])?;
    tx.execute(
        "UPDATE messages SET sender_id = ?2 WHERE sender_id = ?1",
        params![from, into],
    )?;
    remap_user_in_groups_in_tx(tx, from, into)?;
    Ok(())
}

fn remap_user_in_groups_in_tx(tx: &Transaction<'_>, from: &str, into: &str) -> Result<()> {
    let rows: Vec<(String, String)> = {
        let mut stmt =
            tx.prepare_cached("SELECT id, json FROM groups WHERE instr(json, ?1) > 0")?;
        let mapped = stmt.query_map([from], |row| Ok((row.get(0)?, row.get(1)?)))?;
        mapped.collect::<rusqlite::Result<_>>()?
    };
    if rows.is_empty() {
        return Ok(());
    }
    let mut update = tx.prepare_cached("UPDATE groups SET json = ?2 WHERE id = ?1")?;
    for (group_id, json) in rows {
        let Ok(mut group) = serde_json::from_str::<crate::domain::GroupInfo>(&json) else {
            continue;
        };
        let mut changed = false;
        if group.owner.as_ref().is_some_and(|owner| owner.0 == from) {
            group.owner = Some(UserId::new(into));
            changed = true;
        }
        let mut merged_participants: Vec<crate::domain::GroupParticipant> =
            Vec::with_capacity(group.participants.len());
        for mut participant in group.participants {
            if participant.id.0 == from {
                participant.id = UserId::new(into);
                changed = true;
            }
            if let Some(existing) = merged_participants
                .iter_mut()
                .find(|p| p.id == participant.id)
            {
                existing.is_admin |= participant.is_admin;
                existing.is_super_admin |= participant.is_super_admin;
                fill_text(&mut existing.name, participant.name);
                fill_text(&mut existing.wire, participant.wire);
                fill_text(&mut existing.label, participant.label);
                changed = true;
            } else {
                merged_participants.push(participant);
            }
        }
        if changed {
            group.participants = merged_participants;
            update.execute(params![group_id, to_json(&group)?])?;
        }
    }
    Ok(())
}

pub(super) fn merge_cutoffs_and_tombstones(
    tx: &Transaction<'_>,
    from: &ChatId,
    into: &ChatId,
) -> Result<i64> {
    tx.execute(
        "INSERT INTO chat_history_cutoffs (chat_id, cleared_before, deleted_at)
         SELECT ?2, cleared_before, deleted_at
         FROM chat_history_cutoffs WHERE chat_id = ?1
         ON CONFLICT (chat_id) DO UPDATE SET
             cleared_before = MAX(chat_history_cutoffs.cleared_before, excluded.cleared_before),
             deleted_at = MAX(chat_history_cutoffs.deleted_at, excluded.deleted_at)",
        params![&from.0, &into.0],
    )?;
    tx.execute(
        "DELETE FROM chat_history_cutoffs WHERE chat_id = ?1",
        [&from.0],
    )?;
    tx.execute(
        "INSERT INTO deleted_message_tombstones (chat_id, message_id, deleted_at)
         SELECT ?2, message_id, deleted_at FROM deleted_message_tombstones WHERE chat_id = ?1
         ON CONFLICT(chat_id, message_id) DO UPDATE SET
             deleted_at = MAX(deleted_message_tombstones.deleted_at, excluded.deleted_at)",
        params![&from.0, &into.0],
    )?;
    tx.execute(
        "DELETE FROM deleted_message_tombstones WHERE chat_id = ?1",
        [&from.0],
    )?;
    tx.execute(
        "INSERT INTO expired_message_tombstones (chat_id, message_id, expired_at)
         SELECT ?2, message_id, expired_at FROM expired_message_tombstones WHERE chat_id = ?1
         ON CONFLICT(chat_id, message_id) DO UPDATE SET
             expired_at = MAX(expired_message_tombstones.expired_at, excluded.expired_at)",
        params![&from.0, &into.0],
    )?;
    tx.execute(
        "DELETE FROM expired_message_tombstones WHERE chat_id = ?1",
        [&from.0],
    )?;
    let cutoff: i64 = tx
        .prepare_cached(
            "SELECT MAX(cleared_before, deleted_at) FROM chat_history_cutoffs WHERE chat_id = ?1",
        )?
        .query_row([&into.0], |row| row.get(0))
        .optional()?
        .unwrap_or(0);
    Ok(cutoff)
}

pub(super) fn apply_deferred_flags(chat: &mut ChatSummary, flags: StoredChatFlags) {
    if let Some(pinned) = flags.pinned {
        chat.pinned = pinned;
    }
    if let Some(muted_until) = flags.muted_until {
        chat.muted_until = muted_until;
    }
    if let Some(archived) = flags.archived {
        chat.archived = archived;
    }
    if let Some(favorite) = flags.favorite {
        chat.favorite = favorite;
    }
    if let Some(locked) = flags.locked {
        chat.locked = locked;
    }
}

fn fill_text(target: &mut Option<String>, source: Option<String>) {
    if target.as_deref().is_none_or(str::is_empty) {
        *target = source.filter(|value| !value.is_empty());
    }
}

fn merge_contacts(tx: &Transaction<'_>, from: &str, into: &str) -> Result<()> {
    let from_json: Option<String> = tx
        .prepare_cached("SELECT json FROM contacts WHERE id = ?1")?
        .query_row([from], |row| row.get(0))
        .optional()?;
    let Some(from_json) = from_json else {
        return Ok(());
    };
    let source: ContactInfo = serde_json::from_str(&from_json)?;
    let into_json: Option<String> = tx
        .prepare_cached("SELECT json FROM contacts WHERE id = ?1")?
        .query_row([into], |row| row.get(0))
        .optional()?;
    let merged = match into_json {
        Some(json) => {
            let mut target: ContactInfo = serde_json::from_str(&json)?;
            fill_text(&mut target.name, source.name);
            fill_text(&mut target.push_name, source.push_name);
            fill_text(&mut target.phone, source.phone);
            fill_text(&mut target.about, source.about);
            if target.avatar_path.is_none() {
                target.avatar_path = source.avatar_path;
            }
            fill_text(&mut target.username, source.username);
            target
        }
        None => ContactInfo {
            id: UserId::new(into),
            ..source
        },
    };
    tx.execute(
        "INSERT INTO contacts (id, json) VALUES (?1, ?2)
         ON CONFLICT (id) DO UPDATE SET json = excluded.json",
        params![into, to_json(&merged)?],
    )?;
    tx.execute("DELETE FROM contacts WHERE id = ?1", [from])?;
    Ok(())
}

pub(super) fn merge_aux_tables(
    tx: &Transaction<'_>,
    from: &ChatId,
    into: &ChatId,
    keep_deferred_merged: bool,
) -> Result<AuxMergeOutcome> {
    let inserted_labels = tx.execute(
        "INSERT OR IGNORE INTO chat_labels (chat_id, label_id)
         SELECT ?2, label_id FROM chat_labels WHERE chat_id = ?1",
        params![&from.0, &into.0],
    )?;
    tx.execute("DELETE FROM chat_labels WHERE chat_id = ?1", [&from.0])?;
    let had_favorite: bool = tx
        .prepare_cached("SELECT EXISTS(SELECT 1 FROM favorite_chats WHERE chat_id = ?1)")?
        .query_row([&from.0], |row| row.get(0))?;
    tx.execute(
        "INSERT OR IGNORE INTO favorite_chats (chat_id)
         SELECT ?2 FROM favorite_chats WHERE chat_id = ?1",
        params![&from.0, &into.0],
    )?;
    tx.execute("DELETE FROM favorite_chats WHERE chat_id = ?1", [&from.0])?;
    let deferred_from: Option<StoredChatFlags> = tx
        .prepare_cached("SELECT flags_json FROM deferred_chat_flags WHERE chat_id = ?1")?
        .query_row([&from.0], |row| row.get::<_, String>(0))
        .optional()?
        .map(|json| serde_json::from_str(&json))
        .transpose()?;
    if keep_deferred_merged {
        super::deferred_flags::merge_deferred_chat_flags(tx, from, into)?;
    } else if deferred_from.is_some() {
        tx.execute(
            "DELETE FROM deferred_chat_flags WHERE chat_id = ?1",
            [&from.0],
        )?;
    }
    super::drafts::merge_drafts(tx, from, into)?;
    remap_remote_quotes_in_tx(tx, from, into)?;
    let source_theme: Option<(String, i64)> = tx
        .prepare_cached("SELECT theme_json, updated_ms FROM chat_themes WHERE chat_id = ?1")?
        .query_row([&from.0], |row| Ok((row.get(0)?, row.get(1)?)))
        .optional()?;
    if let Some((theme_json, updated_ms)) = source_theme {
        let target_updated_ms: Option<i64> = tx
            .prepare_cached("SELECT updated_ms FROM chat_themes WHERE chat_id = ?1")?
            .query_row([&into.0], |row| row.get(0))
            .optional()?;
        if target_updated_ms.is_none_or(|target_ms| updated_ms > target_ms) {
            tx.execute(
                "INSERT INTO chat_themes (chat_id, theme_json, updated_ms)
                 VALUES (?1, ?2, ?3)
                 ON CONFLICT (chat_id) DO UPDATE SET
                     theme_json = excluded.theme_json,
                     updated_ms = excluded.updated_ms",
                params![&into.0, theme_json, updated_ms],
            )?;
        }
        tx.execute("DELETE FROM chat_themes WHERE chat_id = ?1", [&from.0])?;
    }
    tx.execute(
        "UPDATE scheduled_messages SET chat_id = ?2 WHERE chat_id = ?1",
        params![&from.0, &into.0],
    )?;
    tx.execute(
        "UPDATE call_logs SET chat_id = ?2 WHERE chat_id = ?1",
        params![&from.0, &into.0],
    )?;
    tx.execute(
        "UPDATE call_logs SET peer_id = ?2 WHERE peer_id = ?1",
        params![&from.0, &into.0],
    )?;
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
        "DELETE FROM message_secrets WHERE chat_id = ?1",
        [&from.0],
    )?;
    tx.execute(
        "DELETE FROM incoming_scheduled_envelopes
         WHERE chat_id = ?1
           AND reveal_key_id IN (
               SELECT reveal_key_id FROM incoming_scheduled_envelopes WHERE chat_id = ?2
           )",
        params![&from.0, &into.0],
    )?;
    tx.execute(
        "UPDATE incoming_scheduled_envelopes SET chat_id = ?2 WHERE chat_id = ?1",
        params![&from.0, &into.0],
    )?;
    tx.execute(
        "UPDATE incoming_scheduled_envelopes SET sender_id = ?2 WHERE sender_id = ?1",
        params![&from.0, &into.0],
    )?;
    tx.execute(
        "DELETE FROM pending_scheduled_reveals
         WHERE chat_id = ?1
           AND reveal_key_id IN (
               SELECT reveal_key_id FROM pending_scheduled_reveals WHERE chat_id = ?2
           )",
        params![&from.0, &into.0],
    )?;
    tx.execute(
        "UPDATE pending_scheduled_reveals SET chat_id = ?2 WHERE chat_id = ?1",
        params![&from.0, &into.0],
    )?;
    tx.execute(
        "UPDATE pending_read_receipts SET chat_id = ?2 WHERE chat_id = ?1",
        params![&from.0, &into.0],
    )?;
    tx.execute(
        "UPDATE pending_read_receipts SET sender_jid = ?2 WHERE sender_jid = ?1",
        params![&from.0, &into.0],
    )?;
    tx.execute(
        "UPDATE offline_queue SET chat_id = ?2 WHERE chat_id = ?1",
        params![&from.0, &into.0],
    )?;
    tx.execute(
        "INSERT INTO pending_unread_marks (chat_id, created_at)
         SELECT ?2, created_at FROM pending_unread_marks WHERE chat_id = ?1
         ON CONFLICT (chat_id) DO UPDATE SET
             created_at = MIN(pending_unread_marks.created_at, excluded.created_at)",
        params![&from.0, &into.0],
    )?;
    tx.execute(
        "DELETE FROM pending_unread_marks WHERE chat_id = ?1",
        [&from.0],
    )?;
    let _ = merge_cutoffs_and_tombstones(tx, from, into)?;
    tx.execute(
        "INSERT OR IGNORE INTO community_comments
             (chat_id, parent_message_id, id, sender_id, sender_name, outgoing, timestamp, text, ephemeral_expiration, ephemeral_start)
         SELECT ?2, parent_message_id, id,
                CASE WHEN sender_id = ?1 THEN ?2 ELSE sender_id END,
                sender_name, outgoing, timestamp, text, ephemeral_expiration, ephemeral_start
         FROM community_comments WHERE chat_id = ?1",
        params![&from.0, &into.0],
    )?;
    tx.execute(
        "DELETE FROM community_comments WHERE chat_id = ?1",
        [&from.0],
    )?;
    tx.execute(
        "UPDATE community_comments SET sender_id = ?2 WHERE sender_id = ?1",
        params![&from.0, &into.0],
    )?;
    tx.execute(
        "INSERT INTO contact_disappearing_defaults (user_id, duration, setting_timestamp)
         SELECT ?2, duration, setting_timestamp
         FROM contact_disappearing_defaults WHERE user_id = ?1
         ON CONFLICT (user_id) DO UPDATE SET
             duration = CASE
                 WHEN excluded.setting_timestamp > contact_disappearing_defaults.setting_timestamp
                 THEN excluded.duration
                 ELSE contact_disappearing_defaults.duration
             END,
             setting_timestamp = MAX(
                 contact_disappearing_defaults.setting_timestamp,
                 excluded.setting_timestamp
             )",
        params![&from.0, &into.0],
    )?;
    tx.execute(
        "DELETE FROM contact_disappearing_defaults WHERE user_id = ?1",
        [&from.0],
    )?;
    merge_contacts(tx, &from.0, &into.0)?;
    tx.execute(
        "UPDATE status_items SET author_id = ?2 WHERE author_id = ?1",
        params![&from.0, &into.0],
    )?;
    tx.execute(
        "INSERT OR IGNORE INTO status_mutes (user_id, muted)
         SELECT ?2, muted FROM status_mutes WHERE user_id = ?1",
        params![&from.0, &into.0],
    )?;
    tx.execute("DELETE FROM status_mutes WHERE user_id = ?1", [&from.0])?;
    tx.execute(
        "INSERT INTO status_viewers (status_id, viewer_id, viewed_at, reaction, reacted_at)
         SELECT status_id, ?2, viewed_at, reaction, reacted_at
         FROM status_viewers WHERE viewer_id = ?1
         ON CONFLICT (status_id, viewer_id) DO UPDATE SET
             viewed_at = CASE
                 WHEN status_viewers.viewed_at IS NULL THEN excluded.viewed_at
                 WHEN excluded.viewed_at IS NULL THEN status_viewers.viewed_at
                 ELSE MIN(status_viewers.viewed_at, excluded.viewed_at)
             END,
             reaction = CASE
                 WHEN status_viewers.reaction IS NULL THEN excluded.reaction
                 WHEN excluded.reacted_at IS NOT NULL
                      AND (status_viewers.reacted_at IS NULL OR excluded.reacted_at > status_viewers.reacted_at)
                 THEN excluded.reaction
                 ELSE status_viewers.reaction
             END,
             reacted_at = CASE
                 WHEN status_viewers.reacted_at IS NULL THEN excluded.reacted_at
                 WHEN excluded.reacted_at IS NULL THEN status_viewers.reacted_at
                 ELSE MAX(status_viewers.reacted_at, excluded.reacted_at)
             END",
        params![&from.0, &into.0],
    )?;
    tx.execute("DELETE FROM status_viewers WHERE viewer_id = ?1", [&from.0])?;
    Ok(AuxMergeOutcome {
        gained_favorite: had_favorite,
        gained_labels: inserted_labels > 0,
        deferred_from,
    })
}

fn remap_remote_quotes_in_tx(tx: &Transaction<'_>, from: &ChatId, into: &ChatId) -> Result<()> {
    if from == into {
        return Ok(());
    }
    let message_rows: Vec<(i64, String, String)> = {
        let mut stmt = tx.prepare_cached(
            "SELECT row_id, chat_id, reply_json FROM messages
             WHERE reply_json IS NOT NULL AND json_extract(reply_json, '$.remote_jid') = ?1",
        )?;
        let mapped = stmt.query_map([&from.0], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?))
        })?;
        mapped.collect::<rusqlite::Result<_>>()?
    };
    if !message_rows.is_empty() {
        let mut update = tx.prepare_cached("UPDATE messages SET reply_json = ?2 WHERE row_id = ?1")?;
        for (row_id, row_chat_id, reply_json) in message_rows {
            let Ok(mut quote) = serde_json::from_str::<crate::domain::QuotedMessage>(&reply_json)
            else {
                continue;
            };
            quote.remote_jid = (row_chat_id != into.0).then(|| into.clone());
            update.execute(params![row_id, to_json(&quote)?])?;
        }
    }
    let draft_rows: Vec<(String, String)> = {
        let mut stmt = tx.prepare_cached(
            "SELECT chat_id, reply_json FROM drafts
             WHERE reply_json IS NOT NULL AND json_extract(reply_json, '$.remote_jid') = ?1",
        )?;
        let mapped = stmt.query_map([&from.0], |row| Ok((row.get(0)?, row.get(1)?)))?;
        mapped.collect::<rusqlite::Result<_>>()?
    };
    if !draft_rows.is_empty() {
        let mut update = tx.prepare_cached("UPDATE drafts SET reply_json = ?2 WHERE chat_id = ?1")?;
        for (draft_chat_id, reply_json) in draft_rows {
            let Ok(mut quote) = serde_json::from_str::<crate::domain::QuotedMessage>(&reply_json)
            else {
                continue;
            };
            quote.remote_jid = (draft_chat_id != into.0).then(|| into.clone());
            update.execute(params![draft_chat_id, to_json(&quote)?])?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::UNMERGED_LID_PAIRS;
    use crate::domain::{ChatId, QuotedMessage};
    use crate::storage::sqlite::test_support::{m, store, text};
    use rusqlite::StatementStatus;

    #[test]
    fn lid_reconciliation_scans_replies_once_across_all_mappings() {
        let store = store();
        let mut messages = Vec::new();
        for i in 0..128 {
            store
                .upsert_lid_pn(&format!("{i}@lid"), &format!("{i}@s.whatsapp.net"))
                .unwrap();
            let mut message = text(&format!("reply-{i}"), i, "reply");
            message.reply_to = Some(QuotedMessage {
                message_id: m("original"),
                sender_name: "Ana".into(),
                preview: "hi".into(),
                thumbnail_path: None,
                remote_jid: Some(ChatId::new("42@lid")),
                from_me: false,
            });
            messages.push(message);
        }
        store.upsert_messages(&messages).unwrap();

        let conn = store.read_conn();
        let mut stmt = conn.prepare(UNMERGED_LID_PAIRS).unwrap();
        let lids = stmt
            .query_map([], |row| row.get::<_, String>(0))
            .unwrap()
            .collect::<rusqlite::Result<Vec<_>>>()
            .unwrap();
        assert_eq!(lids, ["42@lid"]);
        let scans = stmt.get_status(StatementStatus::FullscanStep);
        assert!(scans <= 2 * 128, "scanned {scans} rows for 128 mappings and replies");
    }
}
