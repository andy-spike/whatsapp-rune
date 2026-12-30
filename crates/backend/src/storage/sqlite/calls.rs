use super::SqliteChatStore;
use rusqlite::{Row, params};

use super::sql::{query_rows, sql_limit, to_json};
use crate::domain::{
    CallDirection, CallOutcome, CallRecord, ChatId, MessageKind, UserId,
};
use crate::storage::{Result, StorageError};

impl SqliteChatStore {
    pub fn has_nearby_call_message(
        &self,
        chat_id: &ChatId,
        timestamp: i64,
        is_video: bool,
        outgoing: bool,
    ) -> Result<bool> {
        let lower = timestamp.saturating_sub(15);
        let upper = timestamp.saturating_add(15);
        let matches = query_rows(
            &self.read_conn(),
            "SELECT kind_json FROM messages
             WHERE chat_id = ?1 AND deleted = 0 AND outgoing = ?2
               AND timestamp BETWEEN ?3 AND ?4
               AND kind_json LIKE '{\"Call\":%'",
            params![chat_id.0, outgoing, lower, upper],
            |row| Ok(row.get::<_, String>(0)?),
        )?;
        Ok(matches.iter().any(|kind_json| {
            matches!(
                serde_json::from_str::<MessageKind>(kind_json),
                Ok(MessageKind::Call {
                    is_video: existing,
                    ..
                }) if existing == is_video
            )
        }))
    }

    pub fn upsert_call_log(&self, record: &CallRecord) -> Result<()> {
        let participants = to_json(&record.participants)?;
        self.conn().execute(
            "INSERT INTO call_logs
                 (call_id, peer_id, peer_name, chat_id, direction, is_video, is_group,
                  outcome, started_at, duration_secs, participants_json)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)
             ON CONFLICT(call_id) DO UPDATE SET
                 peer_id = excluded.peer_id,
                 peer_name = excluded.peer_name,
                 chat_id = excluded.chat_id,
                 direction = excluded.direction,
                 is_video = excluded.is_video,
                 is_group = excluded.is_group,
                 outcome = excluded.outcome,
                 started_at = excluded.started_at,
                 duration_secs = excluded.duration_secs,
                 participants_json = excluded.participants_json",
            params![
                record.call_id,
                record.peer_id.0,
                record.peer_name,
                record.chat_id.as_ref().map(|chat| chat.0.as_str()),
                record.direction.as_str(),
                record.is_video,
                record.is_group,
                record.outcome.as_str(),
                record.started_at,
                record.duration_secs.map(i64::from),
                participants,
            ],
        )?;
        Ok(())
    }

    pub fn list_call_logs(&self, limit: usize) -> Result<Vec<CallRecord>> {
        if limit == 0 {
            return Ok(Vec::new());
        }
        query_rows(
            &self.read_conn(),
            "SELECT call_id, peer_id, peer_name, chat_id, direction, is_video, is_group,
                    outcome, started_at, duration_secs, participants_json
             FROM call_logs
             ORDER BY started_at DESC, call_id ASC
             LIMIT ?1",
            [sql_limit(limit)],
            call_log_from_row,
        )
    }

    pub fn get_call_log(&self, call_id: &str) -> Result<Option<CallRecord>> {
        let rows = query_rows(
            &self.read_conn(),
            "SELECT call_id, peer_id, peer_name, chat_id, direction, is_video, is_group,
                    outcome, started_at, duration_secs, participants_json
             FROM call_logs
             WHERE call_id = ?1",
            [call_id],
            call_log_from_row,
        )?;
        Ok(rows.into_iter().next())
    }

    pub fn expire_stale_ongoing_calls(&self, older_than_ts: i64) -> Result<usize> {
        let updated = self.conn().execute(
            "UPDATE call_logs SET outcome = 'missed' WHERE outcome = 'ongoing' AND started_at < ?1",
            [older_than_ts],
        )?;
        Ok(updated)
    }

    pub fn delete_call_log(&self, call_id: &str) -> Result<bool> {
        let removed = self
            .conn()
            .execute("DELETE FROM call_logs WHERE call_id = ?1", [call_id])?;
        Ok(removed > 0)
    }

    pub fn clear_call_logs(&self) -> Result<()> {
        self.conn().execute("DELETE FROM call_logs", [])?;
        Ok(())
    }
}

pub(super) fn call_log_from_row(row: &Row<'_>) -> Result<CallRecord> {
    let direction = row.get::<_, String>(4)?;
    let outcome = row.get::<_, String>(7)?;
    let duration = row.get::<_, Option<i64>>(9)?;
    let participants_json: String = row.get(10)?;
    Ok(CallRecord {
        call_id: row.get(0)?,
        peer_id: UserId(row.get(1)?),
        peer_name: row.get(2)?,
        chat_id: row.get::<_, Option<String>>(3)?.map(ChatId),
        direction: CallDirection::parse(&direction)
            .ok_or_else(|| StorageError::Corrupt(format!("unknown call direction {direction}")))?,
        is_video: row.get::<_, i64>(5)? != 0,
        is_group: row.get::<_, i64>(6)? != 0,
        outcome: CallOutcome::parse(&outcome)
            .ok_or_else(|| StorageError::Corrupt(format!("unknown call outcome {outcome}")))?,
        started_at: row.get(8)?,
        duration_secs: duration.and_then(|value| u32::try_from(value).ok()),
        participants: serde_json::from_str(&participants_json)?,
    })
}

#[cfg(test)]
mod tests {
    use crate::domain::*;
    use crate::storage::sqlite::test_support::*;
    #[test]
    fn call_logs_upsert_list_delete_clear_and_wipe() {
        let store = store();
        let mut newest = call_record("newest", "ana@s.whatsapp.net", 300);
        newest.outcome = CallOutcome::Missed;
        newest.is_video = false;
        newest.participants = vec![
            UserId::new("ana@s.whatsapp.net"),
            UserId::new("bob@s.whatsapp.net"),
        ];
        let middle = CallRecord {
            call_id: "middle".into(),
            peer_id: UserId::new("bob@s.whatsapp.net"),
            peer_name: "Bob".into(),
            chat_id: Some(ChatId::new("group@g.us")),
            direction: CallDirection::Outgoing,
            is_video: true,
            is_group: true,
            outcome: CallOutcome::Connected,
            started_at: 200,
            duration_secs: Some(125),
            participants: vec![UserId::new("bob@s.whatsapp.net")],
        };
        let oldest = call_record("oldest", "mia@s.whatsapp.net", 100);
        for record in [&oldest, &middle, &newest] {
            store.upsert_call_log(record).unwrap();
        }
        let listed = store.list_call_logs(10).unwrap();
        assert_eq!(
            listed
                .iter()
                .map(|record| record.call_id.as_str())
                .collect::<Vec<_>>(),
            ["newest", "middle", "oldest"]
        );
        assert_eq!(listed[0], newest);
        assert_eq!(listed[1], middle);
        assert_eq!(
            store
                .list_call_logs(2)
                .unwrap()
                .iter()
                .map(|record| record.call_id.as_str())
                .collect::<Vec<_>>(),
            ["newest", "middle"]
        );
        assert!(store.list_call_logs(0).unwrap().is_empty());

        newest.peer_name = "Ana Updated".into();
        newest.outcome = CallOutcome::Connected;
        newest.duration_secs = Some(42);
        store.upsert_call_log(&newest).unwrap();
        let updated = store.list_call_logs(1).unwrap();
        assert_eq!(updated[0].peer_name, "Ana Updated");
        assert_eq!(updated[0].outcome, CallOutcome::Connected);
        assert_eq!(updated[0].duration_secs, Some(42));
        assert_eq!(updated[0].participants, newest.participants);

        assert!(store.delete_call_log("middle").unwrap());
        assert!(!store.delete_call_log("middle").unwrap());
        assert_eq!(
            store
                .list_call_logs(10)
                .unwrap()
                .iter()
                .map(|record| record.call_id.as_str())
                .collect::<Vec<_>>(),
            ["newest", "oldest"]
        );
        store.clear_call_logs().unwrap();
        assert!(store.list_call_logs(10).unwrap().is_empty());

        store.upsert_call_log(&newest).unwrap();
        store.clear_account_data().unwrap();
        assert!(store.list_call_logs(10).unwrap().is_empty());
    }

    #[test]
    fn nearby_call_message_matches_window_direction_and_video() {
        let store = store();
        let chat = c();
        let mut call = message(
            "call-1",
            1_000,
            MessageKind::Call {
                call_id: Some("call-1".into()),
                is_video: true,
                is_group: false,
                outcome: CallOutcome::Connected,
                duration_secs: Some(30),
            },
        );
        call.outgoing = false;
        call.receipt = ReceiptState::Read;
        store.upsert_message(&call).unwrap();
        assert!(
            store
                .has_nearby_call_message(&chat, 985, true, false)
                .unwrap()
        );
        assert!(
            store
                .has_nearby_call_message(&chat, 1_015, true, false)
                .unwrap()
        );
        assert!(
            !store
                .has_nearby_call_message(&chat, 984, true, false)
                .unwrap()
        );
        assert!(
            !store
                .has_nearby_call_message(&chat, 1_016, true, false)
                .unwrap()
        );
        assert!(
            !store
                .has_nearby_call_message(&chat, 1_000, false, false)
                .unwrap()
        );
        assert!(
            !store
                .has_nearby_call_message(&chat, 1_000, true, true)
                .unwrap()
        );
    }

    #[test]
    fn call_logs_get_single_and_expire_stale_ongoing() {
        let store = store();
        let mut stale = call_record("stale", "ana@s.whatsapp.net", 100);
        stale.outcome = CallOutcome::Ongoing;
        let mut fresh = call_record("fresh", "bob@s.whatsapp.net", 500);
        fresh.outcome = CallOutcome::Ongoing;
        let done = call_record("done", "mia@s.whatsapp.net", 50);
        for record in [&stale, &fresh, &done] {
            store.upsert_call_log(record).unwrap();
        }
        assert_eq!(
            store.get_call_log("stale").unwrap().unwrap().call_id,
            "stale"
        );
        assert!(store.get_call_log("missing").unwrap().is_none());
        assert_eq!(store.expire_stale_ongoing_calls(200).unwrap(), 1);
        assert_eq!(
            store.get_call_log("stale").unwrap().unwrap().outcome,
            CallOutcome::Missed
        );
        assert_eq!(
            store.get_call_log("fresh").unwrap().unwrap().outcome,
            CallOutcome::Ongoing
        );
        assert_eq!(
            store.get_call_log("done").unwrap().unwrap().outcome,
            CallOutcome::Connected
        );
    }
}
