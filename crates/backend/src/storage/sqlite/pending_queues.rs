use rusqlite::{Connection, OptionalExtension, params};

use super::SqliteChatStore;
use super::sql::{from_json_opt, to_json};
use crate::domain::{ChatId, MessageId, UserId};
use crate::storage::{
    IncomingScheduledEnvelope, OfflineMessageRange, PendingReadReceiptRow,
    PendingScheduledReveal, Result,
};

impl SqliteChatStore {
    pub fn get_app_state_needs_resync(&self) -> Result<bool> {
        Ok(self
            .read_conn()
            .query_row(
                "SELECT app_state_needs_resync FROM account_meta WHERE id = 1",
                [],
                |row| row.get::<_, bool>(0),
            )
            .optional()?
            .unwrap_or(false))
    }

    pub fn set_app_state_needs_resync(&self, needs: bool) -> Result<()> {
        self.conn().execute(
            "INSERT INTO account_meta (id, app_state_needs_resync) VALUES (1, ?1)
             ON CONFLICT (id) DO UPDATE SET app_state_needs_resync = excluded.app_state_needs_resync",
            params![needs],
        )?;
        Ok(())
    }

    pub fn get_wipe_pending(&self) -> Result<bool> {
        Ok(self
            .read_conn()
            .query_row("SELECT wipe_pending FROM account_meta WHERE id = 1", [], |row| row.get::<_, bool>(0))
            .optional()?
            .unwrap_or(false))
    }
}

pub(super) fn set_wipe_pending(store: &SqliteChatStore, pending: bool) -> Result<()> {
    store.conn().execute(
        "INSERT INTO account_meta (id, wipe_pending) VALUES (1, ?1)
         ON CONFLICT (id) DO UPDATE SET wipe_pending = excluded.wipe_pending",
        params![pending],
    )?;
    Ok(())
}

impl SqliteChatStore {
    pub fn set_contact_disappearing_default(&self, user: &UserId, duration: u32, setting_timestamp: i64) -> Result<bool> {
        let changed = self.conn().prepare_cached(
            "INSERT INTO contact_disappearing_defaults (user_id, duration, setting_timestamp)
             VALUES (?1, ?2, ?3)
             ON CONFLICT (user_id) DO UPDATE SET
                 duration = excluded.duration,
                 setting_timestamp = excluded.setting_timestamp
             WHERE excluded.setting_timestamp > contact_disappearing_defaults.setting_timestamp",
        )?.execute(params![&user.0, duration, setting_timestamp])?;
        Ok(changed > 0)
    }

    pub fn get_contact_disappearing_default(&self, user: &UserId) -> Result<Option<(u32, i64)>> {
        Ok(self
            .read_conn()
            .prepare_cached(
                "SELECT duration, setting_timestamp FROM contact_disappearing_defaults
                 WHERE user_id = ?1",
            )?
            .query_row([&user.0], |row| Ok((row.get(0)?, row.get(1)?)))
            .optional()?)
    }

    pub fn save_incoming_scheduled_envelope(&self, env: &IncomingScheduledEnvelope) -> Result<()> {
        self.conn()
            .prepare_cached(
                "INSERT INTO incoming_scheduled_envelopes (
                     reveal_key_id, chat_id, message_id, sender_id, sender_name,
                     wire_sender, outgoing, timestamp, scheduled_at, raw_proto, created_at,
                     ephemeral_expiration
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)
                 ON CONFLICT (chat_id, reveal_key_id) DO UPDATE SET
                     sender_name = excluded.sender_name,
                     wire_sender = excluded.wire_sender,
                     timestamp = excluded.timestamp,
                     scheduled_at = excluded.scheduled_at,
                     raw_proto = excluded.raw_proto,
                     created_at = excluded.created_at,
                     ephemeral_expiration = excluded.ephemeral_expiration
                 WHERE incoming_scheduled_envelopes.sender_id = excluded.sender_id
                   AND incoming_scheduled_envelopes.message_id = excluded.message_id
                   AND incoming_scheduled_envelopes.outgoing = excluded.outgoing",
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
                env.ephemeral_expiration,
            ])?;
        Ok(())
    }
}

fn incoming_envelope_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<IncomingScheduledEnvelope> {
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
        ephemeral_expiration: row.get(11)?,
    })
}

fn read_incoming_scheduled_envelopes_by_key(
    conn: &Connection,
    reveal_key_id: &str,
    limit: Option<i64>,
) -> Result<Vec<IncomingScheduledEnvelope>> {
    let sql = if limit.is_some() {
        "SELECT reveal_key_id, chat_id, message_id, sender_id, sender_name, wire_sender,
                outgoing, timestamp, scheduled_at, raw_proto, created_at, ephemeral_expiration
         FROM incoming_scheduled_envelopes
         WHERE reveal_key_id = ?1
         ORDER BY created_at ASC, chat_id ASC
         LIMIT ?2"
    } else {
        "SELECT reveal_key_id, chat_id, message_id, sender_id, sender_name, wire_sender,
                outgoing, timestamp, scheduled_at, raw_proto, created_at, ephemeral_expiration
         FROM incoming_scheduled_envelopes
         WHERE reveal_key_id = ?1
         ORDER BY created_at ASC, chat_id ASC"
    };
    let mut stmt = conn.prepare_cached(sql)?;
    let rows = match limit {
        Some(limit) => stmt.query_map(params![reveal_key_id, limit], incoming_envelope_from_row)?,
        None => stmt.query_map([reveal_key_id], incoming_envelope_from_row)?,
    };
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

impl SqliteChatStore {
    pub fn get_incoming_scheduled_envelope(&self, reveal_key_id: &str) -> Result<Option<IncomingScheduledEnvelope>> {
        let mut matches = read_incoming_scheduled_envelopes_by_key(&self.read_conn(), reveal_key_id, Some(2))?;
        Ok((matches.len() == 1).then(|| matches.pop()).flatten())
    }

    pub fn get_incoming_scheduled_envelope_for_chat(&self, chat: &ChatId, reveal_key_id: &str) -> Result<Option<IncomingScheduledEnvelope>> {
        Ok(self
            .read_conn()
            .prepare_cached(
                "SELECT reveal_key_id, chat_id, message_id, sender_id, sender_name, wire_sender,
                        outgoing, timestamp, scheduled_at, raw_proto, created_at, ephemeral_expiration
                 FROM incoming_scheduled_envelopes
                 WHERE chat_id = ?1 AND reveal_key_id = ?2",
            )?
            .query_row(params![&chat.0, reveal_key_id], incoming_envelope_from_row)
            .optional()?)
    }

    pub fn list_incoming_scheduled_envelopes_by_key(&self, reveal_key_id: &str) -> Result<Vec<IncomingScheduledEnvelope>> {
        read_incoming_scheduled_envelopes_by_key(&self.read_conn(), reveal_key_id, None)
    }

    pub fn delete_incoming_scheduled_envelope(&self, reveal_key_id: &str) -> Result<bool> {
        self.with_tx(|tx| {
            let mut matches = read_incoming_scheduled_envelopes_by_key(tx, reveal_key_id, Some(2))?;
            if matches.len() != 1 {
                return Ok(false);
            }
            let env = matches.pop().unwrap();
            let changed = tx.execute(
                "DELETE FROM incoming_scheduled_envelopes WHERE chat_id = ?1 AND reveal_key_id = ?2",
                params![&env.chat_id.0, reveal_key_id],
            )?;
            Ok(changed > 0)
        })
    }

    pub fn delete_incoming_scheduled_envelope_for_chat(&self, chat: &ChatId, reveal_key_id: &str) -> Result<bool> {
        let changed = self.conn().execute(
            "DELETE FROM incoming_scheduled_envelopes WHERE chat_id = ?1 AND reveal_key_id = ?2",
            params![&chat.0, reveal_key_id],
        )?;
        Ok(changed > 0)
    }

    pub fn take_incoming_scheduled_envelope(&self, reveal_key_id: &str) -> Result<Option<IncomingScheduledEnvelope>> {
        self.with_tx(|tx| {
            let mut matches = read_incoming_scheduled_envelopes_by_key(tx, reveal_key_id, Some(2))?;
            if matches.len() != 1 {
                return Ok(None);
            }
            let env = matches.pop().unwrap();
            tx.execute(
                "DELETE FROM incoming_scheduled_envelopes WHERE chat_id = ?1 AND reveal_key_id = ?2",
                params![&env.chat_id.0, reveal_key_id],
            )?;
            Ok(Some(env))
        })
    }

    pub fn save_pending_scheduled_reveal(&self, reveal: &PendingScheduledReveal) -> Result<()> {
        let chat_key = reveal.chat_id.as_ref().map_or("", ChatId::as_str);
        self.conn()
            .prepare_cached(
                "INSERT INTO pending_scheduled_reveals
                     (reveal_key_id, chat_id, reveal_key, scheduled_at, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5)
                 ON CONFLICT (chat_id, reveal_key_id) DO UPDATE SET
                     reveal_key = excluded.reveal_key,
                     scheduled_at = excluded.scheduled_at,
                     created_at = excluded.created_at",
            )?
            .execute(params![
                &reveal.reveal_key_id,
                chat_key,
                &reveal.reveal_key,
                reveal.scheduled_at,
                reveal.created_at,
            ])?;
        Ok(())
    }
}

fn pending_reveal_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<PendingScheduledReveal> {
    let chat_id: String = row.get(1)?;
    Ok(PendingScheduledReveal {
        reveal_key_id: row.get(0)?,
        chat_id: (!chat_id.is_empty()).then(|| ChatId::new(chat_id)),
        reveal_key: row.get(2)?,
        scheduled_at: row.get(3)?,
        created_at: row.get(4)?,
    })
}

fn read_pending_scheduled_reveals_by_key(
    conn: &Connection,
    reveal_key_id: &str,
    limit: i64,
) -> Result<Vec<PendingScheduledReveal>> {
    let mut stmt = conn.prepare_cached(
        "SELECT reveal_key_id, chat_id, reveal_key, scheduled_at, created_at
         FROM pending_scheduled_reveals
         WHERE reveal_key_id = ?1
         LIMIT ?2",
    )?;
    let rows = stmt.query_map(params![reveal_key_id, limit], pending_reveal_from_row)?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

impl SqliteChatStore {
    pub fn get_pending_scheduled_reveal(&self, reveal_key_id: &str) -> Result<Option<PendingScheduledReveal>> {
        let mut matches = read_pending_scheduled_reveals_by_key(&self.read_conn(), reveal_key_id, 2)?;
        Ok((matches.len() == 1).then(|| matches.pop()).flatten())
    }

    pub fn get_pending_scheduled_reveal_for_chat(&self, chat: &ChatId, reveal_key_id: &str) -> Result<Option<PendingScheduledReveal>> {
        Ok(self
            .read_conn()
            .prepare_cached(
                "SELECT reveal_key_id, chat_id, reveal_key, scheduled_at, created_at
                 FROM pending_scheduled_reveals
                 WHERE reveal_key_id = ?2 AND (chat_id = ?1 OR chat_id = '')
                 ORDER BY CASE WHEN chat_id = ?1 THEN 0 ELSE 1 END
                 LIMIT 1",
            )?
            .query_row(params![&chat.0, reveal_key_id], pending_reveal_from_row)
            .optional()?)
    }

    pub fn delete_pending_scheduled_reveal(&self, reveal_key_id: &str) -> Result<bool> {
        self.with_tx(|tx| {
            let mut matches = read_pending_scheduled_reveals_by_key(tx, reveal_key_id, 2)?;
            if matches.len() != 1 {
                return Ok(false);
            }
            let reveal = matches.pop().unwrap();
            let chat_key = reveal.chat_id.as_ref().map_or("", ChatId::as_str);
            let changed = tx.execute(
                "DELETE FROM pending_scheduled_reveals WHERE chat_id = ?1 AND reveal_key_id = ?2",
                params![chat_key, reveal_key_id],
            )?;
            Ok(changed > 0)
        })
    }

    pub fn delete_pending_scheduled_reveal_for_chat(&self, chat: Option<&ChatId>, reveal_key_id: &str) -> Result<bool> {
        let chat_key = chat.map_or("", ChatId::as_str);
        let changed = self.conn().execute(
            "DELETE FROM pending_scheduled_reveals WHERE chat_id = ?1 AND reveal_key_id = ?2",
            params![chat_key, reveal_key_id],
        )?;
        Ok(changed > 0)
    }

    pub fn take_pending_scheduled_reveal(&self, reveal_key_id: &str) -> Result<Option<PendingScheduledReveal>> {
        self.with_tx(|tx| {
            let mut matches = read_pending_scheduled_reveals_by_key(tx, reveal_key_id, 2)?;
            if matches.len() != 1 {
                return Ok(None);
            }
            let reveal = matches.pop().unwrap();
            let chat_key = reveal.chat_id.as_ref().map_or("", ChatId::as_str);
            tx.execute(
                "DELETE FROM pending_scheduled_reveals WHERE chat_id = ?1 AND reveal_key_id = ?2",
                params![chat_key, reveal_key_id],
            )?;
            Ok(Some(reveal))
        })
    }

    pub fn add_pending_read_receipt(&self, chat: &ChatId, sender_jid: Option<&str>, message_ids: &[String], created_at: i64) -> Result<()> {
        self.add_pending_read_receipt_with_range(chat, sender_jid, message_ids, None, created_at)?;
        Ok(())
    }

    pub fn add_pending_read_receipt_with_range(
        &self,
        chat: &ChatId,
        sender_jid: Option<&str>,
        message_ids: &[String],
        message_range: Option<&OfflineMessageRange>,
        created_at: i64,
    ) -> Result<i64> {
        let ids_json = to_json(&message_ids)?;
        let range_json = message_range.map(to_json).transpose()?;
        let conn = self.conn();
        conn.prepare_cached(
            "INSERT INTO pending_read_receipts
                 (chat_id, sender_jid, message_ids, created_at, message_range_json)
             VALUES (?1, ?2, ?3, ?4, ?5)",
        )?
        .execute(params![&chat.0, sender_jid, ids_json, created_at, range_json])?;
        Ok(conn.last_insert_rowid())
    }

    pub fn list_pending_read_receipts(&self) -> Result<Vec<PendingReadReceiptRow>> {
        let conn = self.read_conn();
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

    pub fn delete_pending_read_receipt(&self, id: i64) -> Result<()> {
        self.conn()
            .prepare_cached("DELETE FROM pending_read_receipts WHERE id = ?1")?
            .execute([id])?;
        Ok(())
    }

    pub fn delete_pending_read_receipts_for_chat(&self, chat: &ChatId) -> Result<()> {
        self.conn()
            .prepare_cached("DELETE FROM pending_read_receipts WHERE chat_id = ?1")?
            .execute([&chat.0])?;
        Ok(())
    }

    pub fn add_pending_unread_mark(&self, chat: &ChatId, created_at: i64) -> Result<()> {
        self.conn()
            .prepare_cached(
                "INSERT INTO pending_unread_marks (chat_id, created_at) VALUES (?1, ?2)
                 ON CONFLICT (chat_id) DO UPDATE SET
                     created_at = MIN(pending_unread_marks.created_at, excluded.created_at)",
            )?
            .execute(params![&chat.0, created_at])?;
        Ok(())
    }

    pub fn list_pending_unread_marks(&self) -> Result<Vec<ChatId>> {
        let conn = self.read_conn();
        let mut stmt = conn.prepare_cached(
            "SELECT chat_id FROM pending_unread_marks ORDER BY created_at ASC, chat_id ASC",
        )?;
        let rows = stmt.query_map([], |row| Ok(ChatId::new(row.get::<_, String>(0)?)))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn delete_pending_unread_mark(&self, chat: &ChatId) -> Result<()> {
        self.conn()
            .prepare_cached("DELETE FROM pending_unread_marks WHERE chat_id = ?1")?
            .execute([&chat.0])?;
        Ok(())
    }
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
            ephemeral_expiration: 0,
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
            outgoing: false, timestamp: 10, scheduled_at: 20, raw_proto: vec![4], created_at: 11, ephemeral_expiration: 0,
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
    fn incoming_scheduled_envelope_rejects_cross_sender_and_cross_chat_overwrite() {
        let store = store();
        let c1 = ChatId::new("c1");
        let c2 = ChatId::new("c2");
        let ana = IncomingScheduledEnvelope {
            reveal_key_id: "shared-rk".into(),
            chat_id: c1.clone(),
            message_id: MessageId::new("m-ana"),
            sender_id: UserId::new("ana@s.whatsapp.net"),
            sender_name: "Ana".into(),
            wire_sender: Some("10@lid".into()),
            outgoing: false,
            timestamp: 100,
            scheduled_at: 200,
            raw_proto: vec![1, 1],
            created_at: 101,
            ephemeral_expiration: 0,
        };
        store.save_incoming_scheduled_envelope(&ana).unwrap();

        let bob = IncomingScheduledEnvelope {
            sender_id: UserId::new("bob@s.whatsapp.net"),
            sender_name: "Bob".into(),
            raw_proto: vec![2, 2],
            ..ana.clone()
        };
        let other_chat = IncomingScheduledEnvelope {
            chat_id: c2.clone(),
            raw_proto: vec![3, 3],
            ..ana.clone()
        };
        let other_msg = IncomingScheduledEnvelope {
            message_id: MessageId::new("m-other"),
            raw_proto: vec![4, 4],
            ..ana.clone()
        };
        let other_dir = IncomingScheduledEnvelope {
            outgoing: true,
            raw_proto: vec![5, 5],
            ..ana.clone()
        };
        for spoof in [bob, other_msg, other_dir] {
            store.save_incoming_scheduled_envelope(&spoof).unwrap();
            assert_eq!(
                store
                    .get_incoming_scheduled_envelope_for_chat(&c1, "shared-rk")
                    .unwrap(),
                Some(ana.clone())
            );
        }
        store.save_incoming_scheduled_envelope(&other_chat).unwrap();
        assert_eq!(
            store
                .get_incoming_scheduled_envelope_for_chat(&c1, "shared-rk")
                .unwrap(),
            Some(ana.clone())
        );
        assert_eq!(
            store
                .get_incoming_scheduled_envelope_for_chat(&c2, "shared-rk")
                .unwrap(),
            Some(other_chat)
        );
        assert_eq!(
            store.get_incoming_scheduled_envelope("shared-rk").unwrap(),
            None
        );

        let ana_update = IncomingScheduledEnvelope {
            sender_name: "Ana Updated".into(),
            wire_sender: Some("11@lid".into()),
            timestamp: 105,
            scheduled_at: 250,
            raw_proto: vec![9, 9],
            created_at: 106,
            ..ana
        };
        store.save_incoming_scheduled_envelope(&ana_update).unwrap();
        assert_eq!(
            store
                .get_incoming_scheduled_envelope_for_chat(&c1, "shared-rk")
                .unwrap(),
            Some(ana_update)
        );
    }
}
