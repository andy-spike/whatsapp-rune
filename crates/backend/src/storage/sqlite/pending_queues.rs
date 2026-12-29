use rusqlite::{Connection, OptionalExtension, params};

use super::SqliteChatStore;
use super::sql::{from_json_opt, to_json};
use crate::domain::{ChatId, MessageId, UserId};
use crate::storage::{
    IncomingScheduledEnvelope, OfflineActionKind, OfflineMessageRange, OfflineQueueItem,
    PendingReadReceiptRow, PendingScheduledReveal, Result,
};

pub(super) fn get_app_state_needs_resync(store: &SqliteChatStore) -> Result<bool> {
    Ok(store
        .read_conn()
        .query_row(
            "SELECT app_state_needs_resync FROM account_meta WHERE id = 1",
            [],
            |row| row.get::<_, bool>(0),
        )
        .optional()?
        .unwrap_or(false))
}

pub(super) fn set_app_state_needs_resync(store: &SqliteChatStore, needs: bool) -> Result<()> {
    store.conn().execute(
        "INSERT INTO account_meta (id, app_state_needs_resync) VALUES (1, ?1)
         ON CONFLICT (id) DO UPDATE SET app_state_needs_resync = excluded.app_state_needs_resync",
        params![needs],
    )?;
    Ok(())
}

pub(super) fn get_wipe_pending(store: &SqliteChatStore) -> Result<bool> {
    Ok(store.read_conn().query_row("SELECT wipe_pending FROM account_meta WHERE id = 1", [], |row| row.get::<_, bool>(0)).optional()?.unwrap_or(false))
}

pub(super) fn set_wipe_pending(store: &SqliteChatStore, pending: bool) -> Result<()> {
    store.conn().execute(
        "INSERT INTO account_meta (id, wipe_pending) VALUES (1, ?1)
         ON CONFLICT (id) DO UPDATE SET wipe_pending = excluded.wipe_pending",
        params![pending],
    )?;
    Ok(())
}

pub(super) fn set_contact_disappearing_default(
    store: &SqliteChatStore,
    user: &UserId,
    duration: u32,
    setting_timestamp: i64,
) -> Result<bool> {
    let changed = store.conn().prepare_cached(
        "INSERT INTO contact_disappearing_defaults (user_id, duration, setting_timestamp)
         VALUES (?1, ?2, ?3)
         ON CONFLICT (user_id) DO UPDATE SET
             duration = excluded.duration,
             setting_timestamp = excluded.setting_timestamp
         WHERE excluded.setting_timestamp > contact_disappearing_defaults.setting_timestamp",
    )?.execute(params![&user.0, duration, setting_timestamp])?;
    Ok(changed > 0)
}

pub(super) fn get_contact_disappearing_default(
    store: &SqliteChatStore,
    user: &UserId,
) -> Result<Option<(u32, i64)>> {
    Ok(store
        .read_conn()
        .prepare_cached(
            "SELECT duration, setting_timestamp FROM contact_disappearing_defaults
             WHERE user_id = ?1",
        )?
        .query_row([&user.0], |row| Ok((row.get(0)?, row.get(1)?)))
        .optional()?)
}

pub(super) fn save_incoming_scheduled_envelope(
    store: &SqliteChatStore,
    env: &IncomingScheduledEnvelope,
) -> Result<()> {
    store
        .conn()
        .prepare_cached(
            "INSERT OR REPLACE INTO incoming_scheduled_envelopes
                 (reveal_key_id, chat_id, message_id, sender_id, sender_name, wire_sender,
                  outgoing, timestamp, scheduled_at, raw_proto, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
        )?
        .execute(params![
            &env.reveal_key_id,
            &env.chat_id.0,
            &env.message_id.0,
            &env.sender_id.0,
            &env.sender_name,
            &env.wire_sender,
            env.outgoing,
            env.timestamp,
            env.scheduled_at,
            &env.raw_proto,
            env.created_at,
        ])?;
    Ok(())
}

fn read_incoming_scheduled_envelope(
    conn: &Connection,
    reveal_key_id: &str,
) -> Result<Option<IncomingScheduledEnvelope>> {
    Ok(conn
        .prepare_cached(
            "SELECT reveal_key_id, chat_id, message_id, sender_id, sender_name, wire_sender,
                    outgoing, timestamp, scheduled_at, raw_proto, created_at
             FROM incoming_scheduled_envelopes WHERE reveal_key_id = ?1",
        )?
        .query_row([reveal_key_id], |row| {
            Ok(IncomingScheduledEnvelope {
                reveal_key_id: row.get(0)?,
                chat_id: ChatId::new(row.get::<_, String>(1)?),
                message_id: MessageId::new(row.get::<_, String>(2)?),
                sender_id: UserId::new(row.get::<_, String>(3)?),
                sender_name: row.get(4)?,
                wire_sender: row.get(5)?,
                outgoing: row.get(6)?,
                timestamp: row.get(7)?,
                scheduled_at: row.get(8)?,
                raw_proto: row.get(9)?,
                created_at: row.get(10)?,
            })
        })
        .optional()?)
}

pub(super) fn get_incoming_scheduled_envelope(
    store: &SqliteChatStore,
    reveal_key_id: &str,
) -> Result<Option<IncomingScheduledEnvelope>> {
    read_incoming_scheduled_envelope(&store.read_conn(), reveal_key_id)
}

pub(super) fn delete_incoming_scheduled_envelope(
    store: &SqliteChatStore,
    reveal_key_id: &str,
) -> Result<bool> {
    let changed = store.conn().execute(
        "DELETE FROM incoming_scheduled_envelopes WHERE reveal_key_id = ?1",
        [reveal_key_id],
    )?;
    Ok(changed > 0)
}

pub(super) fn take_incoming_scheduled_envelope(
    store: &SqliteChatStore,
    reveal_key_id: &str,
) -> Result<Option<IncomingScheduledEnvelope>> {
    store.with_tx(|tx| {
        let env = read_incoming_scheduled_envelope(tx, reveal_key_id)?;
        if env.is_some() {
            tx.execute(
                "DELETE FROM incoming_scheduled_envelopes WHERE reveal_key_id = ?1",
                [reveal_key_id],
            )?;
        }
        Ok(env)
    })
}

pub(super) fn save_pending_scheduled_reveal(
    store: &SqliteChatStore,
    reveal: &PendingScheduledReveal,
) -> Result<()> {
    store
        .conn()
        .prepare_cached(
            "INSERT OR REPLACE INTO pending_scheduled_reveals
                 (reveal_key_id, chat_id, reveal_key, scheduled_at, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5)",
        )?
        .execute(params![
            &reveal.reveal_key_id,
            reveal.chat_id.as_ref().map(ChatId::as_str),
            &reveal.reveal_key,
            reveal.scheduled_at,
            reveal.created_at,
        ])?;
    Ok(())
}

fn read_pending_scheduled_reveal(
    conn: &Connection,
    reveal_key_id: &str,
) -> Result<Option<PendingScheduledReveal>> {
    Ok(conn
        .prepare_cached(
            "SELECT reveal_key_id, chat_id, reveal_key, scheduled_at, created_at
             FROM pending_scheduled_reveals WHERE reveal_key_id = ?1",
        )?
        .query_row([reveal_key_id], |row| {
            let chat_id: Option<String> = row.get(1)?;
            Ok(PendingScheduledReveal {
                reveal_key_id: row.get(0)?,
                chat_id: chat_id.map(ChatId::new),
                reveal_key: row.get(2)?,
                scheduled_at: row.get(3)?,
                created_at: row.get(4)?,
            })
        })
        .optional()?)
}

pub(super) fn get_pending_scheduled_reveal(
    store: &SqliteChatStore,
    reveal_key_id: &str,
) -> Result<Option<PendingScheduledReveal>> {
    read_pending_scheduled_reveal(&store.read_conn(), reveal_key_id)
}

pub(super) fn delete_pending_scheduled_reveal(
    store: &SqliteChatStore,
    reveal_key_id: &str,
) -> Result<bool> {
    let changed = store.conn().execute(
        "DELETE FROM pending_scheduled_reveals WHERE reveal_key_id = ?1",
        [reveal_key_id],
    )?;
    Ok(changed > 0)
}

pub(super) fn take_pending_scheduled_reveal(
    store: &SqliteChatStore,
    reveal_key_id: &str,
) -> Result<Option<PendingScheduledReveal>> {
    store.with_tx(|tx| {
        let reveal = read_pending_scheduled_reveal(tx, reveal_key_id)?;
        if reveal.is_some() {
            tx.execute(
                "DELETE FROM pending_scheduled_reveals WHERE reveal_key_id = ?1",
                [reveal_key_id],
            )?;
        }
        Ok(reveal)
    })
}

pub(super) fn add_pending_read_receipt(
    store: &SqliteChatStore,
    chat: &ChatId,
    sender_jid: Option<&str>,
    message_ids: &[String],
    created_at: i64,
) -> Result<()> {
    add_pending_read_receipt_with_range(store, chat, sender_jid, message_ids, None, created_at)?;
    Ok(())
}

pub(super) fn add_pending_read_receipt_with_range(
    store: &SqliteChatStore,
    chat: &ChatId,
    sender_jid: Option<&str>,
    message_ids: &[String],
    message_range: Option<&OfflineMessageRange>,
    created_at: i64,
) -> Result<i64> {
    let ids_json = to_json(&message_ids)?;
    let range_json = message_range.map(to_json).transpose()?;
    let conn = store.conn();
    conn.prepare_cached(
        "INSERT INTO pending_read_receipts
             (chat_id, sender_jid, message_ids, created_at, message_range_json)
         VALUES (?1, ?2, ?3, ?4, ?5)",
    )?
    .execute(params![&chat.0, sender_jid, ids_json, created_at, range_json])?;
    Ok(conn.last_insert_rowid())
}

pub(super) fn list_pending_read_receipts(
    store: &SqliteChatStore,
) -> Result<Vec<PendingReadReceiptRow>> {
    let conn = store.read_conn();
    let mut stmt = conn.prepare_cached(
        "SELECT id, chat_id, sender_jid, message_ids, created_at, message_range_json
         FROM pending_read_receipts ORDER BY id ASC",
    )?;
    let mut rows = stmt.query([])?;
    let mut out = Vec::new();
    while let Some(row) = rows.next()? {
        let ids_json: String = row.get(3)?;
        out.push(PendingReadReceiptRow {
            id: row.get(0)?,
            chat_id: ChatId::new(row.get::<_, String>(1)?),
            sender_jid: row.get(2)?,
            message_ids: serde_json::from_str(&ids_json)?,
            message_range: from_json_opt(row.get(5)?)?,
            created_at: row.get(4)?,
        });
    }
    Ok(out)
}

pub(super) fn delete_pending_read_receipt(store: &SqliteChatStore, id: i64) -> Result<()> {
    store
        .conn()
        .prepare_cached("DELETE FROM pending_read_receipts WHERE id = ?1")?
        .execute([id])?;
    Ok(())
}

pub(super) fn delete_pending_read_receipts_for_chat(
    store: &SqliteChatStore,
    chat: &ChatId,
) -> Result<()> {
    store
        .conn()
        .prepare_cached("DELETE FROM pending_read_receipts WHERE chat_id = ?1")?
        .execute([&chat.0])?;
    Ok(())
}

pub(super) fn add_pending_unread_mark(
    store: &SqliteChatStore,
    chat: &ChatId,
    created_at: i64,
) -> Result<()> {
    store
        .conn()
        .prepare_cached(
            "INSERT INTO pending_unread_marks (chat_id, created_at) VALUES (?1, ?2)
             ON CONFLICT (chat_id) DO UPDATE SET
                 created_at = MIN(pending_unread_marks.created_at, excluded.created_at)",
        )?
        .execute(params![&chat.0, created_at])?;
    Ok(())
}

pub(super) fn list_pending_unread_marks(store: &SqliteChatStore) -> Result<Vec<ChatId>> {
    let conn = store.read_conn();
    let mut stmt = conn.prepare_cached(
        "SELECT chat_id FROM pending_unread_marks ORDER BY created_at ASC, chat_id ASC",
    )?;
    let rows = stmt.query_map([], |row| Ok(ChatId::new(row.get::<_, String>(0)?)))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

pub(super) fn delete_pending_unread_mark(store: &SqliteChatStore, chat: &ChatId) -> Result<()> {
    store
        .conn()
        .prepare_cached("DELETE FROM pending_unread_marks WHERE chat_id = ?1")?
        .execute([&chat.0])?;
    Ok(())
}

pub(super) fn enqueue_offline_action(
    store: &SqliteChatStore,
    chat: &ChatId,
    kind: &OfflineActionKind,
    created_at: i64,
) -> Result<i64> {
    enqueue_offline_action_with_range(store, chat, kind, None, created_at)
}

pub(super) fn enqueue_offline_action_with_range(
    store: &SqliteChatStore,
    chat: &ChatId,
    kind: &OfflineActionKind,
    message_range: Option<&OfflineMessageRange>,
    created_at: i64,
) -> Result<i64> {
    let kind_json = to_json(kind)?;
    let range_json = message_range.map(to_json).transpose()?;
    store.with_tx(|tx| {
        match kind {
            OfflineActionKind::SendMessage { message_id } => {
                let existing: Option<i64> = tx
                    .prepare_cached(
                        "SELECT id FROM offline_queue
                         WHERE chat_id = ?1
                           AND json_extract(kind_json, '$.SendMessage.message_id') = ?2
                         ORDER BY id ASC LIMIT 1",
                    )?
                    .query_row([&chat.0, &message_id.0], |row| row.get(0))
                    .optional()?;
                if let Some(id) = existing {
                    return Ok(id);
                }
            }
            OfflineActionKind::DeleteChat => {
                let existing: Option<i64> = tx
                    .prepare_cached(
                        "SELECT id FROM offline_queue
                         WHERE chat_id = ?1 AND kind_json = '\"DeleteChat\"'
                         ORDER BY id ASC LIMIT 1",
                    )?
                    .query_row([&chat.0], |row| row.get(0))
                    .optional()?;
                if let Some(id) = existing {
                    if let Some(range_json) = &range_json {
                        tx.prepare_cached(
                            "UPDATE offline_queue SET message_range_json = ?2 WHERE id = ?1",
                        )?
                        .execute(params![id, range_json])?;
                    }
                    return Ok(id);
                }
            }
            OfflineActionKind::SetStarred { message_id, .. } => {
                tx.prepare_cached(
                    "DELETE FROM offline_queue
                     WHERE chat_id = ?1
                       AND json_extract(kind_json, '$.SetStarred.message_id') = ?2",
                )?
                .execute([&chat.0, &message_id.0])?;
            }
            OfflineActionKind::DeleteMessageForMe { .. }
            | OfflineActionKind::ClearChat { .. }
            | OfflineActionKind::CancelScheduled { .. } => {}
        }
        tx.prepare_cached(
            "INSERT INTO offline_queue
                 (chat_id, kind_json, attempts, created_at, last_error, message_range_json)
             VALUES (?1, ?2, 0, ?3, NULL, ?4)",
        )?
        .execute(params![&chat.0, &kind_json, created_at, range_json])?;
        Ok(tx.last_insert_rowid())
    })
}

pub(super) fn list_offline_actions(store: &SqliteChatStore) -> Result<Vec<OfflineQueueItem>> {
    let conn = store.read_conn();
    let mut stmt = conn.prepare_cached(
        "SELECT id, chat_id, kind_json, attempts, created_at, last_error, message_range_json
         FROM offline_queue ORDER BY id ASC",
    )?;
    let mut rows = stmt.query([])?;
    let mut out = Vec::new();
    while let Some(row) = rows.next()? {
        let kind_json: String = row.get(2)?;
        out.push(OfflineQueueItem {
            id: row.get(0)?,
            chat_id: ChatId::new(row.get::<_, String>(1)?),
            kind: serde_json::from_str(&kind_json)?,
            message_range: from_json_opt(row.get(6)?)?,
            attempts: row.get(3)?,
            created_at: row.get(4)?,
            last_error: row.get(5)?,
        });
    }
    Ok(out)
}

pub(super) fn delete_offline_action(store: &SqliteChatStore, id: i64) -> Result<bool> {
    let changed = store
        .conn()
        .prepare_cached("DELETE FROM offline_queue WHERE id = ?1")?
        .execute([id])?;
    Ok(changed > 0)
}

pub(super) fn record_offline_action_attempt(
    store: &SqliteChatStore,
    id: i64,
    error: &str,
) -> Result<u32> {
    Ok(store
        .conn()
        .prepare_cached(
            "UPDATE offline_queue SET attempts = attempts + 1, last_error = ?2
             WHERE id = ?1 RETURNING attempts",
        )?
        .query_row(params![id, error], |row| row.get::<_, u32>(0))
        .optional()?
        .unwrap_or(0))
}

pub(super) fn delete_offline_send_for_message(
    store: &SqliteChatStore,
    chat: &ChatId,
    message_id: &MessageId,
) -> Result<usize> {
    let deleted = store
        .conn()
        .prepare_cached(
            "DELETE FROM offline_queue
             WHERE chat_id = ?1
               AND json_extract(kind_json, '$.SendMessage.message_id') = ?2",
        )?
        .execute([&chat.0, &message_id.0])?;
    Ok(deleted)
}

pub(super) fn has_queued_offline_send(
    store: &SqliteChatStore,
    chat: &ChatId,
    message_id: &MessageId,
) -> Result<bool> {
    let exists: bool = store
        .read_conn()
        .prepare_cached(
            "SELECT EXISTS(
                 SELECT 1 FROM offline_queue
                 WHERE chat_id = ?1
                   AND json_extract(kind_json, '$.SendMessage.message_id') = ?2
             )",
        )?
        .query_row([&chat.0, &message_id.0], |row| row.get(0))?;
    Ok(exists)
}

#[cfg(test)]
mod tests {
    use crate::domain::*;
    use crate::storage::sqlite::test_support::*;
    use crate::storage::{IncomingScheduledEnvelope, PendingScheduledReveal};

    #[test]
    fn app_state_resync_and_account_owner_preserve_each_other() {
        let store = store();
        assert!(!store.get_app_state_needs_resync().unwrap());
        store.set_app_state_needs_resync(true).unwrap();
        assert!(store.get_app_state_needs_resync().unwrap());
        let owner = crate::storage::AccountOwner {
            pn: Some("1555@s.whatsapp.net".into()),
            lid: Some("100@lid".into()),
        };
        store.set_account_owner(&owner).unwrap();
        assert!(store.get_app_state_needs_resync().unwrap());
        assert_eq!(store.get_account_owner().unwrap(), Some(owner));
        store.set_app_state_needs_resync(false).unwrap();
        assert!(!store.get_app_state_needs_resync().unwrap());
    }

    #[test]
    fn contact_disappearing_defaults_keep_newer_setting_timestamp() {
        let store = store();
        let user = UserId::new("ana@s.whatsapp.net");
        assert_eq!(store.get_contact_disappearing_default(&user).unwrap(), None);
        assert!(store.set_contact_disappearing_default(&user, 86_400, 200).unwrap());
        assert!(!store.set_contact_disappearing_default(&user, 604_800, 150).unwrap());
        assert!(!store.set_contact_disappearing_default(&user, 604_800, 200).unwrap());
        assert_eq!(
            store.get_contact_disappearing_default(&user).unwrap(),
            Some((86_400, 200))
        );
        assert!(store.set_contact_disappearing_default(&user, 0, 250).unwrap());
        assert_eq!(
            store.get_contact_disappearing_default(&user).unwrap(),
            Some((0, 250))
        );
    }

    #[test]
    fn scheduled_envelopes_reveals_receipts_and_unread_marks_round_trip() {
        let store = store();
        let chat_id = ChatId::new("c1");
        let env = IncomingScheduledEnvelope {
            reveal_key_id: "rk1".into(),
            chat_id: chat_id.clone(),
            message_id: MessageId::new("m1"),
            sender_id: UserId::new("u1"),
            sender_name: "Ana".into(),
            wire_sender: Some("1@lid".into()),
            outgoing: false,
            timestamp: 100,
            scheduled_at: 200,
            raw_proto: vec![1, 2, 3],
            created_at: 101,
        };
        store.save_incoming_scheduled_envelope(&env).unwrap();
        assert_eq!(
            store.take_incoming_scheduled_envelope("rk1").unwrap(),
            Some(env)
        );
        assert_eq!(store.take_incoming_scheduled_envelope("rk1").unwrap(), None);

        let reveal = PendingScheduledReveal {
            reveal_key_id: "rk2".into(),
            chat_id: Some(chat_id.clone()),
            reveal_key: vec![9; 32],
            scheduled_at: Some(300),
            created_at: 102,
        };
        store.save_pending_scheduled_reveal(&reveal).unwrap();
        assert_eq!(
            store.take_pending_scheduled_reveal("rk2").unwrap(),
            Some(reveal)
        );
        assert_eq!(store.take_pending_scheduled_reveal("rk2").unwrap(), None);

        let other = ChatId::new("c2");
        store
            .add_pending_read_receipt(&chat_id, Some("u1@lid"), &["a".into(), "b".into()], 50)
            .unwrap();
        store
            .add_pending_read_receipt(&chat_id, None, &["c".into()], 51)
            .unwrap();
        store
            .add_pending_read_receipt(&other, None, &["d".into()], 52)
            .unwrap();
        let rows = store.list_pending_read_receipts().unwrap();
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0].message_ids, vec!["a", "b"]);
        assert_eq!(rows[0].sender_jid.as_deref(), Some("u1@lid"));
        store.delete_pending_read_receipt(rows[2].id).unwrap();
        assert_eq!(store.list_pending_read_receipts().unwrap().len(), 2);
        store.delete_pending_read_receipts_for_chat(&chat_id).unwrap();
        assert!(store.list_pending_read_receipts().unwrap().is_empty());

        store.add_pending_unread_mark(&chat_id, 20).unwrap();
        store.add_pending_unread_mark(&chat_id, 10).unwrap();
        store.add_pending_unread_mark(&other, 15).unwrap();
        assert_eq!(
            store.list_pending_unread_marks().unwrap(),
            vec![chat_id.clone(), other.clone()]
        );
        assert!(!store.list_pending_unread_marks().unwrap().is_empty());
        store.delete_pending_unread_mark(&chat_id).unwrap();
        assert_eq!(store.list_pending_unread_marks().unwrap(), vec![other]);
    }

    #[test]
    fn non_destructive_scheduled_reads_and_offline_message_ranges_round_trip() {
        use crate::storage::{OfflineActionKind, OfflineMessageRange, OfflineMessageRangeKey};
        let store = store();
        let c1 = ChatId::new("c1");
        let env = IncomingScheduledEnvelope {
            reveal_key_id: "ek1".into(), chat_id: c1.clone(), message_id: MessageId::new("m1"),
            sender_id: UserId::new("u1"), sender_name: "Ana".into(), wire_sender: None,
            outgoing: false, timestamp: 10, scheduled_at: 20, raw_proto: vec![4], created_at: 11,
        };
        store.save_incoming_scheduled_envelope(&env).unwrap();
        assert_eq!(store.get_incoming_scheduled_envelope("ek1").unwrap(), Some(env.clone()));
        assert_eq!(store.get_incoming_scheduled_envelope("ek1").unwrap(), Some(env));
        assert!(store.delete_incoming_scheduled_envelope("ek1").unwrap());
        assert!(!store.delete_incoming_scheduled_envelope("ek1").unwrap());
        let rev = PendingScheduledReveal {
            reveal_key_id: "rv1".into(), chat_id: Some(c1.clone()), reveal_key: vec![5; 32],
            scheduled_at: Some(30), created_at: 12,
        };
        store.save_pending_scheduled_reveal(&rev).unwrap();
        assert_eq!(store.get_pending_scheduled_reveal("rv1").unwrap(), Some(rev.clone()));
        assert_eq!(store.get_pending_scheduled_reveal("rv1").unwrap(), Some(rev));
        assert!(store.delete_pending_scheduled_reveal("rv1").unwrap());
        assert!(!store.delete_pending_scheduled_reveal("rv1").unwrap());
        let r1 = OfflineMessageRange {
            last_message_timestamp: 100, last_system_message_timestamp: Some(90),
            messages: vec![OfflineMessageRangeKey { message_id: MessageId::new("m1"), from_me: false, wire_sender: Some("1@lid".into()), timestamp: 100 }],
        };
        let r2 = OfflineMessageRange { last_message_timestamp: 200, last_system_message_timestamp: None, messages: Vec::new() };
        let rid = store.add_pending_read_receipt_with_range(&c1, None, &["m1".into()], Some(&r1), 50).unwrap();
        assert!(rid > 0);
        assert_eq!(store.list_pending_read_receipts().unwrap()[0].message_range, Some(r1.clone()));
        let q1 = store.enqueue_offline_action_with_range(&c1, &OfflineActionKind::DeleteChat, Some(&r1), 51).unwrap();
        let q2 = store.enqueue_offline_action_with_range(&c1, &OfflineActionKind::DeleteChat, Some(&r2), 52).unwrap();
        assert_eq!(q1, q2);
        assert_eq!(store.list_offline_actions().unwrap()[0].message_range, Some(r2));
    }

    #[test]
    fn offline_queue_crud_dedup_fifo_and_attempts() {
        use crate::storage::OfflineActionKind;
        let store = store();
        let c1 = ChatId::new("c1");
        let c2 = ChatId::new("c2");
        let send1 = OfflineActionKind::SendMessage {
            message_id: MessageId::new("m1"),
        };
        let id1 = store.enqueue_offline_action(&c1, &send1, 100).unwrap();
        let id1_dup = store.enqueue_offline_action(&c1, &send1, 105).unwrap();
        assert_eq!(id1, id1_dup);

        let id_star_old = store
            .enqueue_offline_action(
                &c1,
                &OfflineActionKind::SetStarred {
                    message_id: MessageId::new("m1"),
                    starred: true,
                    from_me: true,
                    wire_sender: None,
                },
                101,
            )
            .unwrap();
        let id_del_chat = store
            .enqueue_offline_action(&c2, &OfflineActionKind::DeleteChat, 102)
            .unwrap();
        let id_del_chat_dup = store
            .enqueue_offline_action(&c2, &OfflineActionKind::DeleteChat, 110)
            .unwrap();
        assert_eq!(id_del_chat, id_del_chat_dup);

        let id_star_new = store
            .enqueue_offline_action(
                &c1,
                &OfflineActionKind::SetStarred {
                    message_id: MessageId::new("m1"),
                    starred: false,
                    from_me: true,
                    wire_sender: Some("1@lid".into()),
                },
                111,
            )
            .unwrap();
        assert_ne!(id_star_old, id_star_new);

        let id_cancel = store
            .enqueue_offline_action(
                &c1,
                &OfflineActionKind::CancelScheduled {
                    message_id: MessageId::new("s1"),
                    reveal_key_id: "rk-1".into(),
                },
                112,
            )
            .unwrap();

        let id_del_msg = store
            .enqueue_offline_action(
                &c1,
                &OfflineActionKind::DeleteMessageForMe {
                    message_id: MessageId::new("m2"),
                    timestamp: 99,
                    from_me: false,
                    wire_sender: Some("2@lid".into()),
                },
                113,
            )
            .unwrap();

        let id_clear = store
            .enqueue_offline_action(
                &c2,
                &OfflineActionKind::ClearChat {
                    delete_starred: true,
                },
                114,
            )
            .unwrap();

        let items = store.list_offline_actions().unwrap();
        assert_eq!(
            items.iter().map(|i| i.id).collect::<Vec<_>>(),
            vec![id1, id_del_chat, id_star_new, id_cancel, id_del_msg, id_clear]
        );
        assert_eq!(
            items[2].kind,
            OfflineActionKind::SetStarred {
                message_id: MessageId::new("m1"),
                starred: false,
                from_me: true,
                wire_sender: Some("1@lid".into()),
            }
        );

        assert!(store.has_queued_offline_send(&c1, &MessageId::new("m1")).unwrap());
        assert!(!store.has_queued_offline_send(&c2, &MessageId::new("m1")).unwrap());

        assert_eq!(store.record_offline_action_attempt(id1, "timeout").unwrap(), 1);
        assert_eq!(store.record_offline_action_attempt(id1, "offline").unwrap(), 2);
        assert_eq!(store.record_offline_action_attempt(99999, "missing").unwrap(), 0);
        let refreshed = store.list_offline_actions().unwrap();
        assert_eq!(refreshed[0].attempts, 2);
        assert_eq!(refreshed[0].last_error.as_deref(), Some("offline"));

        assert_eq!(
            store
                .delete_offline_send_for_message(&c1, &MessageId::new("m1"))
                .unwrap(),
            1
        );
        assert!(!store.has_queued_offline_send(&c1, &MessageId::new("m1")).unwrap());
        assert!(store.delete_offline_action(id_del_chat).unwrap());
        assert!(!store.delete_offline_action(id_del_chat).unwrap());
    }

    #[test]
    fn merge_chat_migrates_offline_queue_rows() {
        use crate::storage::OfflineActionKind;
        let store = store();
        let lid = ChatId::new("100@lid");
        let pn = ChatId::new("15550001111@s.whatsapp.net");
        store.upsert_chat(&chat("100@lid", 10)).unwrap();
        store
            .upsert_chat(&chat("15550001111@s.whatsapp.net", 5))
            .unwrap();
        store
            .enqueue_offline_action(
                &lid,
                &OfflineActionKind::SendMessage {
                    message_id: MessageId::new("m-lid"),
                },
                50,
            )
            .unwrap();
        store
            .enqueue_offline_action(&lid, &OfflineActionKind::DeleteChat, 51)
            .unwrap();
        let _ = store.merge_chat_atomic(&lid, &pn).unwrap();
        let items = store.list_offline_actions().unwrap();
        assert_eq!(items.len(), 2);
        assert!(items.iter().all(|item| item.chat_id == pn));
    }
}
