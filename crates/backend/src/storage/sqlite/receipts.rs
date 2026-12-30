use super::SqliteChatStore;
use rusqlite::{OptionalExtension, Transaction, params};

use super::expiry::not_expired_sql;
use super::sql::{query_rows, to_json};
use crate::domain::{ChatId, MessageId, MessageReceiptEntry, ReceiptState, UserId};
use crate::storage::Result;

impl SqliteChatStore {
    pub fn update_receipt(
        &self,
        chat: &ChatId,
        id: &MessageId,
        receipt: ReceiptState,
    ) -> Result<bool> {
        self.with_tx(|tx| update_receipt_in_tx(tx, chat, id, receipt))
    }

    pub fn record_message_receipt(
        &self,
        chat: &ChatId,
        id: &MessageId,
        user: &UserId,
        receipt: ReceiptState,
        played: bool,
        at: i64,
    ) -> Result<bool> {
        self.with_tx(|tx| {
            let exists = tx
                .prepare_cached("SELECT 1 FROM messages WHERE chat_id = ?1 AND id = ?2")?
                .exists([&chat.0, &id.0])?;
            if !exists {
                return Ok(false);
            }
            let existing: Option<(Option<i64>, Option<i64>, Option<i64>)> = tx
                .prepare_cached(
                    "SELECT delivered_at, read_at, played_at FROM message_receipts
                     WHERE chat_id = ?1 AND message_id = ?2 AND user_id = ?3",
                )?
                .query_row([&chat.0, &id.0, &user.0], |row| {
                    Ok((row.get(0)?, row.get(1)?, row.get(2)?))
                })
                .optional()?;
            let (mut delivered_at, mut read_at, mut played_at) = existing.unwrap_or((None, None, None));
            match receipt {
                ReceiptState::Delivered => {
                    delivered_at = earlier_receipt(delivered_at, at);
                }
                ReceiptState::Read => {
                    read_at = earlier_receipt(read_at, at);
                }
                _ => {}
            }
            if played {
                played_at = earlier_receipt(played_at, at);
            }
            let next = (delivered_at, read_at, played_at);
            if next == (None, None, None) {
                return Ok(false);
            }
            if existing == Some(next) {
                return Ok(true);
            }
            tx.execute(
                "INSERT INTO message_receipts
                     (chat_id, message_id, user_id, delivered_at, read_at, played_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)
                 ON CONFLICT (chat_id, message_id, user_id) DO UPDATE SET
                     delivered_at = excluded.delivered_at,
                     read_at = excluded.read_at,
                     played_at = excluded.played_at",
                params![&chat.0, &id.0, &user.0, delivered_at, read_at, played_at],
            )?;
            Ok(true)
        })
    }

    pub fn list_message_receipts(
        &self,
        chat: &ChatId,
        id: &MessageId,
    ) -> Result<Vec<MessageReceiptEntry>> {
        query_rows(
            &self.read_conn(),
            "SELECT user_id, delivered_at, read_at, played_at FROM message_receipts
             WHERE chat_id = ?1 AND message_id = ?2 ORDER BY user_id",
            [&chat.0, &id.0],
            |row| {
                Ok(MessageReceiptEntry {
                    user_id: UserId(row.get(0)?),
                    user_name: None,
                    delivered_at: row.get(1)?,
                    read_at: row.get(2)?,
                    played_at: row.get(3)?,
                })
            },
        )
    }

    pub fn set_receipt_failed(&self, chat: &ChatId, id: &MessageId) -> Result<bool> {
        let pending_json = to_json(&ReceiptState::Pending)?;
        let sent_json = to_json(&ReceiptState::Sent)?;
        let failed_json = to_json(&ReceiptState::Failed)?;
        let updated = self.conn().execute(
            "UPDATE messages SET receipt = ?3
             WHERE chat_id = ?1 AND id = ?2 AND outgoing = 1 AND receipt IN (?4, ?5)",
            params![&chat.0, &id.0, &failed_json, &pending_json, &sent_json],
        )?;
        Ok(updated > 0)
    }

    pub fn mark_incoming_read(&self, chat: &ChatId) -> Result<usize> {
        let read_json = to_json(&ReceiptState::Read)?;
        let updated = self.conn().execute(
            "UPDATE messages SET receipt = ?2
             WHERE chat_id = ?1 AND outgoing = 0 AND receipt != ?2",
            params![&chat.0, &read_json],
        )?;
        Ok(updated)
    }

    pub fn mark_incoming_read_up_to(&self, chat: &ChatId, up_to_ts: i64) -> Result<usize> {
        let read_json = to_json(&ReceiptState::Read)?;
        let updated = self.conn().execute(
            "UPDATE messages SET receipt = ?3
             WHERE chat_id = ?1 AND outgoing = 0 AND receipt != ?3 AND timestamp <= ?2",
            params![&chat.0, up_to_ts, &read_json],
        )?;
        Ok(updated)
    }

    pub fn count_unread_incoming_after(&self, chat: &ChatId, after_ts: i64) -> Result<u32> {
        let read_json = to_json(&ReceiptState::Read)?;
        let filter = not_expired_sql("", self.query_now());
        let count: i64 = self
            .read_conn()
            .prepare_cached(&format!(
                "SELECT COUNT(*) FROM messages
                 WHERE chat_id = ?1 AND outgoing = 0 AND deleted = 0
                   AND receipt != ?3 AND timestamp > ?2 AND {filter}"
            ))?
            .query_row(params![&chat.0, after_ts, &read_json], |row| row.get(0))?;
        Ok(count.max(0) as u32)
    }

    pub fn fail_all_pending_outgoing(&self) -> Result<usize> {
        let pending_json = to_json(&ReceiptState::Pending)?;
        let failed_json = to_json(&ReceiptState::Failed)?;
        self.with_tx(|tx| {
            let updated = tx.execute(
                "UPDATE messages SET receipt = ?2
                 WHERE outgoing = 1 AND receipt = ?1
                   AND NOT EXISTS (
                       SELECT 1 FROM offline_queue q
                       WHERE q.chat_id = messages.chat_id
                         AND json_extract(q.kind_json, '$.SendMessage.message_id') = messages.id
                   )",
                params![&pending_json, &failed_json],
            )?;
            tx.execute(
                "UPDATE chats SET last_receipt = ?2
                 WHERE last_message_outgoing = 1 AND last_receipt = ?1
                   AND COALESCE((
                       SELECT m.receipt FROM messages m
                       WHERE m.chat_id = chats.id
                       ORDER BY m.timestamp DESC, m.seq DESC, m.id DESC
                       LIMIT 1
                   ), '') != ?1",
                params![&pending_json, &failed_json],
            )?;
            Ok(updated)
        })
    }
}

pub(super) fn earlier_receipt(existing: Option<i64>, at: i64) -> Option<i64> {
    Some(existing.map_or(at, |previous| previous.min(at)))
}

pub(super) fn update_receipt_in_tx(
    tx: &Transaction<'_>,
    chat: &ChatId,
    id: &MessageId,
    receipt: ReceiptState,
) -> Result<bool> {
    let stored: Option<String> = tx
        .prepare_cached("SELECT receipt FROM messages WHERE chat_id = ?1 AND id = ?2")?
        .query_row([&chat.0, &id.0], |row| row.get(0))
        .optional()?;
    let Some(stored) = stored else {
        return Ok(false);
    };
    let next = serde_json::from_str::<ReceiptState>(&stored)?.advance(receipt);
    tx.execute(
        "UPDATE messages SET receipt = ?3 WHERE chat_id = ?1 AND id = ?2",
        params![chat.0, id.0, to_json(&next)?],
    )?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use crate::domain::*;
    use crate::storage::sqlite::test_support::*;
    #[test]
    fn receipts_only_move_forward() {
        let store = store();
        let mut item = text("1", 1, "hi");
        item.receipt = ReceiptState::Read;
        store.upsert_message(&item).unwrap();
        item.receipt = ReceiptState::Sent;
        store.upsert_message(&item).unwrap();
        assert!(
            store
                .update_receipt(&c(), &m("1"), ReceiptState::Delivered)
                .unwrap()
        );
        let saved = store.get_message(&c(), &m("1")).unwrap().unwrap();
        assert_eq!(saved.receipt, ReceiptState::Read);

        store.upsert_message(&text("2", 2, "hi")).unwrap();
        store
            .update_receipt(&c(), &m("2"), ReceiptState::Delivered)
            .unwrap();
        let saved = store.get_message(&c(), &m("2")).unwrap().unwrap();
        assert_eq!(saved.receipt, ReceiptState::Delivered);
        assert!(
            !store
                .update_receipt(&c(), &m("none"), ReceiptState::Read)
                .unwrap()
        );
    }
    #[test]
    fn message_receipts_preserve_earliest_timestamps_and_require_message() {
        let store = store();
        store.upsert_chat(&chat("c", 9)).unwrap();
        store.upsert_message(&text("m1", 9, "hello")).unwrap();
        let user = UserId::new("bob@s.whatsapp.net");
        assert!(
            store
                .record_message_receipt(&c(), &m("m1"), &user, ReceiptState::Delivered, false, 200)
                .unwrap()
        );
        assert!(
            store
                .record_message_receipt(&c(), &m("m1"), &user, ReceiptState::Delivered, false, 150)
                .unwrap()
        );
        assert!(
            store
                .record_message_receipt(&c(), &m("m1"), &user, ReceiptState::Delivered, false, 180)
                .unwrap()
        );
        assert!(
            store
                .record_message_receipt(&c(), &m("m1"), &user, ReceiptState::Read, false, 220)
                .unwrap()
        );
        assert!(
            store
                .record_message_receipt(&c(), &m("m1"), &user, ReceiptState::Read, true, 205)
                .unwrap()
        );
        let receipts = store.list_message_receipts(&c(), &m("m1")).unwrap();
        assert_eq!(receipts.len(), 1);
        assert_eq!(receipts[0].delivered_at, Some(150));
        assert_eq!(receipts[0].read_at, Some(205));
        assert_eq!(receipts[0].played_at, Some(205));

        assert!(
            !store
                .record_message_receipt(
                    &c(),
                    &m("missing"),
                    &user,
                    ReceiptState::Delivered,
                    false,
                    100,
                )
                .unwrap()
        );
        assert!(
            store
                .list_message_receipts(&c(), &m("missing"))
                .unwrap()
                .is_empty()
        );
        assert_eq!(count(&store, "message_receipts"), 1);
    }
    #[test]
    fn clearing_and_deleting_messages_removes_their_receipts() {
        let store = store();
        store.upsert_chat(&chat("c", 9)).unwrap();
        store
            .upsert_messages(&[text("old", 10, "old"), text("new", 20, "new")])
            .unwrap();
        let user = UserId::new("ana@s.whatsapp.net");
        for id in ["old", "new"] {
            store
                .record_message_receipt(&c(), &m(id), &user, ReceiptState::Delivered, false, 100)
                .unwrap();
        }
        assert_eq!(store.clear_messages_before(&c(), 10, true).unwrap().0, 1);
        assert_eq!(count(&store, "message_receipts"), 1);
        assert!(store.delete_message(&c(), &m("new")).unwrap().0);
        assert_eq!(count(&store, "message_receipts"), 0);
    }
    #[test]
    fn fail_all_pending_outgoing_skips_queued_offline_sends() {
        use crate::storage::OfflineActionKind;
        let store = store();
        let queued_chat = ChatId::new("queued-chat");
        let failed_chat = ChatId::new("failed-chat");
        let mut s_queued = chat("queued-chat", 20);
        s_queued.last_receipt = Some(ReceiptState::Pending);
        let mut s_failed = chat("failed-chat", 20);
        s_failed.last_receipt = Some(ReceiptState::Pending);
        store.upsert_chat(&s_queued).unwrap();
        store.upsert_chat(&s_failed).unwrap();

        let mut queued_msg = text("q1", 20, "queued");
        queued_msg.chat_id = queued_chat.clone();
        queued_msg.receipt = ReceiptState::Pending;
        let mut unqueued_msg = text("u1", 20, "unqueued");
        unqueued_msg.chat_id = failed_chat.clone();
        unqueued_msg.receipt = ReceiptState::Pending;
        store.upsert_messages(&[queued_msg, unqueued_msg]).unwrap();

        store
            .enqueue_offline_action(
                &queued_chat,
                &OfflineActionKind::SendMessage {
                    message_id: m("q1"),
                    handed_to_socket: false,
                },
                20,
            )
            .unwrap();

        assert_eq!(store.fail_all_pending_outgoing().unwrap(), 1);
        assert_eq!(
            store.get_message(&queued_chat, &m("q1")).unwrap().unwrap().receipt,
            ReceiptState::Pending
        );
        assert_eq!(
            store.get_chat(&queued_chat).unwrap().unwrap().last_receipt,
            Some(ReceiptState::Pending)
        );
        assert_eq!(
            store.get_message(&failed_chat, &m("u1")).unwrap().unwrap().receipt,
            ReceiptState::Failed
        );
        assert_eq!(
            store.get_chat(&failed_chat).unwrap().unwrap().last_receipt,
            Some(ReceiptState::Failed)
        );
    }
}
