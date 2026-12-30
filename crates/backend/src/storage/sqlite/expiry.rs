use std::collections::HashSet;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::{Connection, OptionalExtension, params};

use super::SqliteChatStore;
use super::message_query::message_from_row;
use super::schema::MESSAGE_COLUMNS;
use super::sql::sql_limit;
use crate::domain::{ChatId, MessageId};
use crate::storage::{ExpiredMessage, Result};

pub(super) fn current_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| duration.as_secs() as i64)
}

pub(super) fn expiry_start_sql(prefix: &str) -> String {
    let p = prefix;
    format!("(CASE WHEN {p}ephemeral_start > 0 THEN {p}ephemeral_start ELSE {p}timestamp END)")
}

pub(super) fn expiry_deadline_sql(prefix: &str) -> String {
    let start = expiry_start_sql(prefix);
    format!("({start} + {prefix}ephemeral_expiration)")
}

pub(super) fn not_expired_sql(prefix: &str, now: i64) -> String {
    let p = prefix;
    format!(
        "NOT ({p}ephemeral_expiration > 0 AND {p}kept = 0 AND (CASE WHEN {p}ephemeral_start > 0 THEN {p}ephemeral_start ELSE {p}timestamp END) > 0 AND ((CASE WHEN {p}ephemeral_start > 0 THEN {p}ephemeral_start ELSE {p}timestamp END) + {p}ephemeral_expiration) <= {now} AND {p}kind_json NOT LIKE '{{\"System\"%' AND {p}kind_json NOT LIKE '{{\"Call\"%')"
    )
}

impl SqliteChatStore {
    #[cfg(test)]
    pub(crate) fn set_test_now(&self, now: i64) {
        self.test_now
            .store(now, std::sync::atomic::Ordering::SeqCst);
    }

    pub(super) fn query_now(&self) -> i64 {
        let override_now = self.test_now.load(std::sync::atomic::Ordering::SeqCst);
        if override_now > 0 {
            override_now
        } else {
            let offset = self
                .clock_offset_secs
                .load(std::sync::atomic::Ordering::SeqCst);
            current_secs().saturating_add(offset).max(0)
        }
    }
}

impl SqliteChatStore {
    pub fn expired_messages(&self, now: i64, limit: usize) -> Result<Vec<ExpiredMessage>> {
        if limit == 0 {
            return Ok(Vec::new());
        }
        let conn = self.read_conn();
        let start = expiry_start_sql("");
        let deadline = expiry_deadline_sql("");
        let system = "{\"System\"%";
        let call = "{\"Call\"%";
        let sql = format!(
            "SELECT {MESSAGE_COLUMNS}, row_id, ephemeral_start FROM messages
             WHERE ephemeral_expiration > 0 AND kept = 0 AND {start} > 0 AND {deadline} <= ?1
               AND kind_json NOT LIKE '{system}' AND kind_json NOT LIKE '{call}'
             ORDER BY timestamp ASC, seq ASC, id ASC LIMIT ?2"
        );
        let mut stmt = conn.prepare_cached(&sql)?;
        let mut rows = stmt.query(params![now, sql_limit(limit)])?;
        let mut out = Vec::new();
        while let Some(row) = rows.next()? {
            let mut message = message_from_row(row)?;
            let row_id: i64 = row.get(23)?;
            message.ephemeral_start = row.get(24)?;
            out.push(ExpiredMessage { row_id, message });
        }
        Ok(out)
    }

    pub fn expired_chat_ids(&self, now: i64) -> Result<Vec<ChatId>> {
        expired_chat_ids_conn(&self.read_conn(), now)
    }

    pub fn next_expiration(&self, now: i64) -> Result<Option<i64>> {
        let conn = self.read_conn();
        let start = expiry_start_sql("");
        let deadline = expiry_deadline_sql("");
        let system = "{\"System\"%";
        let call = "{\"Call\"%";
        let sql = format!(
            "SELECT MIN({deadline}) FROM messages
             WHERE ephemeral_expiration > 0 AND kept = 0 AND {start} > 0 AND {deadline} > ?1
               AND kind_json NOT LIKE '{system}' AND kind_json NOT LIKE '{call}'"
        );
        let msg_next: Option<i64> = conn.query_row(&sql, [now], |row| row.get(0))?;
        let comment_sql = format!(
            "SELECT MIN({deadline}) FROM community_comments
             WHERE ephemeral_expiration > 0 AND {start} > 0 AND {deadline} > ?1"
        );
        let comment_next: Option<i64> = conn.query_row(&comment_sql, [now], |row| row.get(0))?;
        Ok(match (msg_next, comment_next) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        })
    }

    pub fn media_path_referenced(&self, chat: &ChatId, id: &MessageId, path: &Path) -> Result<bool> {
        path_referenced(&self.read_conn(), path, Some((chat, id)))
    }

    pub fn media_path_referenced_any(&self, path: &Path) -> Result<bool> {
        path_referenced(&self.read_conn(), path, None)
    }

    pub fn has_expired_message_tombstone(&self, chat: &ChatId, id: &MessageId) -> Result<bool> {
        let found: bool = self
            .read_conn()
            .prepare_cached(
                "SELECT EXISTS(SELECT 1 FROM expired_message_tombstones
                 WHERE chat_id = ?1 AND message_id = ?2)",
            )?
            .query_row([&chat.0, &id.0], |row| row.get(0))?;
        Ok(found)
    }

    pub fn is_message_expired(&self, chat: &ChatId, id: &MessageId, now: i64) -> Result<bool> {
        is_message_expired_conn(&self.read_conn(), chat, id, now)
    }

    pub fn max_message_timestamp(&self) -> Result<i64> {
        let value: Option<i64> = self
            .read_conn()
            .query_row(
                "SELECT timestamp FROM messages WHERE deleted = 0 ORDER BY timestamp DESC LIMIT 1",
                [],
                |row| row.get(0),
            )
            .optional()?;
        Ok(value.unwrap_or(0))
    }
}

pub(super) fn expired_chat_ids_conn(conn: &Connection, now: i64) -> Result<Vec<ChatId>> {
    let start = expiry_start_sql("");
    let deadline = expiry_deadline_sql("");
    let system = "{\"System\"%";
    let call = "{\"Call\"%";
    let sql = format!(
        "SELECT DISTINCT chat_id FROM messages
         WHERE ephemeral_expiration > 0 AND kept = 0 AND {start} > 0 AND {deadline} <= ?1
           AND kind_json NOT LIKE '{system}' AND kind_json NOT LIKE '{call}'"
    );
    let mut stmt = conn.prepare_cached(&sql)?;
    let rows = stmt.query_map([now], |row| Ok(ChatId(row.get(0)?)))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

pub(super) fn path_referenced(
    conn: &Connection,
    path: &Path,
    exclude: Option<(&ChatId, &MessageId)>,
) -> Result<bool> {
    let Some(text) = path.to_str() else {
        return Ok(false);
    };
    let check = |sql: &str, params: &[&dyn rusqlite::ToSql]| -> Result<bool> {
        let found: bool = conn.prepare_cached(sql)?.query_row(params, |row| row.get(0))?;
        Ok(found)
    };
    let (sql_local, sql_thumb, sql_link, sql_order) = match exclude {
        Some(_) => (
            "SELECT EXISTS(SELECT 1 FROM messages WHERE media_local_path = ?1 AND NOT (chat_id = ?2 AND id = ?3))",
            "SELECT EXISTS(SELECT 1 FROM messages WHERE media_thumbnail_path = ?1 AND NOT (chat_id = ?2 AND id = ?3))",
            "SELECT EXISTS(SELECT 1 FROM messages WHERE link_preview_json IS NOT NULL AND json_extract(link_preview_json, '$.thumbnail_path') = ?1 AND NOT (chat_id = ?2 AND id = ?3))",
            "SELECT EXISTS(SELECT 1 FROM messages WHERE kind_json LIKE '%\"Order\"%' AND json_extract(kind_json, '$.Order.thumbnail_path') = ?1 AND NOT (chat_id = ?2 AND id = ?3))",
        ),
        None => (
            "SELECT EXISTS(SELECT 1 FROM messages WHERE media_local_path = ?1)",
            "SELECT EXISTS(SELECT 1 FROM messages WHERE media_thumbnail_path = ?1)",
            "SELECT EXISTS(SELECT 1 FROM messages WHERE link_preview_json IS NOT NULL AND json_extract(link_preview_json, '$.thumbnail_path') = ?1)",
            "SELECT EXISTS(SELECT 1 FROM messages WHERE kind_json LIKE '%\"Order\"%' AND json_extract(kind_json, '$.Order.thumbnail_path') = ?1)",
        ),
    };
    let sql_status = "SELECT EXISTS(
        SELECT 1 FROM status_items
        WHERE json_extract(content_json, '$.Image.media.local_path') = ?1
           OR json_extract(content_json, '$.Image.media.thumbnail_path') = ?1
           OR json_extract(content_json, '$.Video.media.local_path') = ?1
           OR json_extract(content_json, '$.Video.media.thumbnail_path') = ?1
    )";
    match exclude {
        Some((chat, id)) => {
            let chat_id = chat.as_str();
            let msg_id = id.as_str();
            let local_params: [&dyn rusqlite::ToSql; 3] = [&text, &chat_id, &msg_id];
            if check(sql_local, &local_params)? || check(sql_thumb, &local_params)? {
                return Ok(true);
            }
            if check(sql_link, &local_params)? || check(sql_order, &local_params)? {
                return Ok(true);
            }
            let path_params: [&dyn rusqlite::ToSql; 1] = [&text];
            check(sql_status, &path_params)
        }
        None => {
            let link_params: [&dyn rusqlite::ToSql; 1] = [&text];
            if check(sql_local, &link_params)? || check(sql_thumb, &link_params)? {
                return Ok(true);
            }
            if check(sql_link, &link_params)? || check(sql_order, &link_params)? {
                return Ok(true);
            }
            check(sql_status, &link_params)
        }
    }
}

pub(super) fn prune_expired_message_tombstones(
    tx: &rusqlite::Transaction<'_>,
    now: i64,
) -> Result<usize> {
    let cutoff = now.saturating_sub(180 * 86_400);
    Ok(tx
        .prepare_cached("DELETE FROM expired_message_tombstones WHERE expired_at < ?1")?
        .execute([cutoff])?)
}

pub(super) fn is_message_expired_conn(
    conn: &Connection,
    chat: &ChatId,
    id: &MessageId,
    now: i64,
) -> Result<bool> {
    let sql = "SELECT EXISTS(SELECT 1 FROM messages
         WHERE chat_id = ?1 AND id = ?2
           AND ephemeral_expiration > 0 AND kept = 0
           AND (CASE WHEN ephemeral_start > 0 THEN ephemeral_start ELSE timestamp END) > 0
           AND ((CASE WHEN ephemeral_start > 0 THEN ephemeral_start ELSE timestamp END) + ephemeral_expiration) <= ?3
           AND kind_json NOT LIKE '{\"System\"%'
           AND kind_json NOT LIKE '{\"Call\"%')
         OR EXISTS(SELECT 1 FROM expired_message_tombstones
         WHERE chat_id = ?1 AND message_id = ?2)";
    let found: bool = conn
        .prepare_cached(sql)?
        .query_row(params![&chat.0, &id.0, now], |row| row.get(0))?;
    Ok(found)
}

pub(super) fn refresh_chat_previews(
    conn: &Connection,
    chats: &mut [crate::domain::ChatSummary],
    now: i64,
) -> Result<()> {
    use super::message_query::query_messages;
    use super::schema::MESSAGE_COLUMNS;
    use crate::domain::{MediaPreview, ReceiptState, last_sender_of};
    if chats.is_empty() {
        return Ok(());
    }
    let affected: HashSet<ChatId> = expired_chat_ids_conn(conn, now)?.into_iter().collect();
    if affected.is_empty() {
        return Ok(());
    }
    let read_json = serde_json::to_string(&ReceiptState::Read)?;
    let filter = not_expired_sql("", now);
    for chat in chats
        .iter_mut()
        .filter(|chat| affected.contains(&chat.id))
    {
        let latest_sql = format!(
            "SELECT {MESSAGE_COLUMNS} FROM messages
             WHERE chat_id = ?1 AND {filter}
             ORDER BY timestamp DESC, seq DESC, id DESC LIMIT 1"
        );
        let latest = query_messages(conn, &latest_sql, params![chat.id.0])?.pop();
        match latest {
            Some(message) => {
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
                chat.last_sender = last_sender_of(&message);
                chat.last_media = MediaPreview::of(&message);
                chat.last_message_ts = message.timestamp;
                chat.last_message_outgoing = message.outgoing;
                chat.last_receipt = message.outgoing.then_some(message.receipt);
            }
            None => {
                chat.last_message_ts = 0;
                chat.last_message_preview.clear();
                chat.last_mentions.clear();
                chat.last_sender = None;
                chat.last_media = None;
                chat.last_message_outgoing = false;
                chat.last_receipt = None;
            }
        }
        let unread_sql = format!(
            "SELECT COUNT(*) FROM messages
             WHERE chat_id = ?1 AND outgoing = 0 AND deleted = 0
               AND receipt != ?2 AND {filter}"
        );
        let unread: i64 = conn.query_row(
            &unread_sql,
            params![chat.id.0, &read_json],
            |row| row.get(0),
        )?;
        let marked_unread: bool = conn
            .prepare_cached("SELECT marked_unread FROM chats WHERE id = ?1")?
            .query_row([&chat.id.0], |row| row.get(0))
            .optional()?
            .unwrap_or(false);
        let unread = unread.max(0).min(i64::from(u32::MAX)) as u32;
        chat.unread_count = if marked_unread { unread.max(1) } else { unread };
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{expiry_deadline_sql, expiry_start_sql, not_expired_sql};
    use crate::domain::*;
    use crate::storage::sqlite::test_support::*;

    fn expiring(id: &str, ts: i64, secs: u32) -> MessageItem {
        let mut item = text(id, ts, id);
        item.ephemeral_expiration = secs;
        item
    }

    #[test]
    fn reads_hide_expired_boundary_and_respect_keep_and_exemptions() {
        let store = store();
        store.upsert_chat(&chat("c", 10)).unwrap();
        let expired = expiring("expired", 100, 100);
        let active = expiring("active", 150, 500);
        let mut kept = expiring("kept", 100, 100);
        kept.kept = true;
        let mut system = text("system", 100, "joined");
        system.kind = MessageKind::System("joined".into());
        system.ephemeral_expiration = 100;
        let mut call = text("call", 100, "call");
        call.kind = MessageKind::Call {
            call_id: None,
            is_video: false,
            is_group: false,
            outcome: CallOutcome::Missed,
            duration_secs: None,
        };
        call.ephemeral_expiration = 100;
        let mut image = image("img", "cat");
        image.timestamp = 100;
        image.ephemeral_expiration = 100;
        let mut starred = expiring("starred", 100, 100);
        starred.starred = true;
        let mut incoming = expiring("incoming", 100, 100);
        incoming.outgoing = false;
        incoming.receipt = ReceiptState::Pending;
        store
            .upsert_messages(&[
                expired.clone(),
                active.clone(),
                kept.clone(),
                system.clone(),
                call.clone(),
                image.clone(),
                starred.clone(),
                incoming.clone(),
            ])
            .unwrap();
        store.set_test_now(200);

        let page = store.list_messages(&c(), None, 50).unwrap();
        let listed = ids(&page);
        assert!(!listed.contains(&"expired"));
        assert!(!listed.contains(&"img"));
        assert!(!listed.contains(&"starred"));
        assert!(!listed.contains(&"incoming"));
        assert!(listed.contains(&"active"));
        assert!(listed.contains(&"kept"));
        assert!(listed.contains(&"system"));
        assert!(listed.contains(&"call"));

        assert!(store.get_message(&c(), &m("expired")).unwrap().is_none());
        assert!(store.get_message(&c(), &m("active")).unwrap().is_some());
        assert_eq!(store.get_messages_by_ids(&c(), &[m("expired"), m("active")]).unwrap().len(), 1);
        assert_eq!(store.search_messages("expired", None, 10).unwrap().len(), 0);
        assert_eq!(store.search_messages("active", None, 10).unwrap().len(), 1);
        assert_eq!(store.search_messages_filtered("", Some(&c()), Some(SearchMediaFilter::Photos), 10).unwrap().len(), 0);
        assert!(ids(&store.list_starred_messages(None, 10).unwrap()).is_empty());
        assert!(store.list_chat_gallery(&c(), 10).unwrap().is_empty());
        assert_ne!(
            store.find_message_on_or_after(&c(), 100).unwrap(),
            Some(m("expired"))
        );
        assert_eq!(store.count_unread_incoming_after(&c(), 0).unwrap(), 0);

        store.set_test_now(199);
        assert!(store.get_message(&c(), &m("expired")).unwrap().is_some());
        store.set_test_now(200);
        assert!(store.get_message(&c(), &m("expired")).unwrap().is_none());
    }

    #[test]
    fn unkeep_makes_message_eligible_and_batch_reports_expired() {
        let store = store();
        store.upsert_chat(&chat("c", 10)).unwrap();
        let mut kept = expiring("kept", 100, 100);
        kept.kept = true;
        let active = expiring("active", 250, 100);
        store.upsert_messages(&[kept, active]).unwrap();
        store.set_test_now(200);
        assert!(store.list_messages(&c(), None, 10).unwrap().len() == 2);
        assert!(store.expired_messages(200, 10).unwrap().is_empty());
        assert!(store.set_message_kept(&c(), &m("kept"), false).unwrap());
        let batch = store.expired_messages(200, 10).unwrap();
        assert_eq!(batch.len(), 1);
        assert_eq!(batch[0].message.id, m("kept"));
        assert_eq!(store.next_expiration(200).unwrap(), Some(350));
    }

    #[test]
    fn future_dated_row_does_not_expire_others_and_reads_use_plain_clock() {
        let store = store();
        store.upsert_chat(&chat("c", 10)).unwrap();
        let mut normal = expiring("normal", 100, 100);
        normal.outgoing = false;
        let mut future = expiring("future", 10_000_000_000, 100);
        future.timestamp = 10_000_000_000;
        store.upsert_messages(&[normal, future]).unwrap();
        store.set_test_now(199);
        assert!(store.get_message(&c(), &m("normal")).unwrap().is_some());
        assert_eq!(store.expired_messages(199, 10).unwrap().len(), 0);
        store.set_test_now(200);
        assert!(store.get_message(&c(), &m("normal")).unwrap().is_none());
        assert!(store.get_message(&c(), &m("future")).unwrap().is_some());
        let batch = store.expired_messages(200, 10).unwrap();
        assert_eq!(batch.len(), 1);
        assert_eq!(batch[0].message.id, m("normal"));
    }

    #[test]
    fn ephemeral_start_overrides_message_timestamp_for_deadline() {
        let store = store();
        store.upsert_chat(&chat("c", 10)).unwrap();
        let mut delayed = expiring("delayed", 100, 100);
        delayed.ephemeral_start = 500;
        store.upsert_message(&delayed).unwrap();
        store.set_test_now(199);
        assert!(store.get_message(&c(), &m("delayed")).unwrap().is_some());
        store.set_test_now(599);
        assert!(store.get_message(&c(), &m("delayed")).unwrap().is_some());
        assert_eq!(store.next_expiration(599).unwrap(), Some(600));
        store.set_test_now(600);
        assert!(store.get_message(&c(), &m("delayed")).unwrap().is_none());
        assert_eq!(store.expired_messages(600, 10).unwrap().len(), 1);
    }

    #[test]
    fn expiry_query_plans_use_indexes_without_scanning_messages() {
        use super::super::schema::{CHAT_COLUMNS, MESSAGE_COLUMNS};
        let store = store();
        let now = 1_000i64;
        let conn = store.conn();
        fn plan(conn: &rusqlite::Connection, sql: &str) -> Vec<String> {
            let mut stmt = conn.prepare(&format!("EXPLAIN QUERY PLAN {sql}")).unwrap();
            let rows = stmt
                .query_map([], |row| row.get::<_, String>(3))
                .unwrap();
            rows.map(Result::unwrap).collect()
        }
        let filter = not_expired_sql("", now);
        let timeline = format!(
            "SELECT {MESSAGE_COLUMNS} FROM messages WHERE chat_id = 'c' AND {filter} ORDER BY timestamp DESC, seq DESC, id DESC LIMIT 50"
        );
        let chat_list = format!(
            "SELECT {CHAT_COLUMNS} FROM chats WHERE archived = 0 AND is_locked = 0 ORDER BY pinned DESC, last_message_ts DESC, id"
        );
        let expired_chats = {
            let start = expiry_start_sql("");
            let deadline = expiry_deadline_sql("");
            let system = "{\"System\"%";
            let call = "{\"Call\"%";
            format!(
                "SELECT DISTINCT chat_id FROM messages WHERE ephemeral_expiration > 0 AND kept = 0 AND {start} > 0 AND {deadline} <= {now} AND kind_json NOT LIKE '{system}' AND kind_json NOT LIKE '{call}'"
            )
        };
        let purge = format!(
            "SELECT {MESSAGE_COLUMNS}, row_id FROM messages WHERE ephemeral_expiration > 0 AND kept = 0 AND {start} > 0 AND {deadline} <= {now} AND kind_json NOT LIKE '{system}' AND kind_json NOT LIKE '{call}' ORDER BY timestamp ASC, seq ASC, id ASC LIMIT 200",
            start = expiry_start_sql(""),
            deadline = expiry_deadline_sql(""),
            system = "{\"System\"%",
            call = "{\"Call\"%",
            now = now,
        );
        let search_filter = not_expired_sql("m.", now);
        let search = format!(
            "SELECT m.chat_id, m.id FROM messages_fts JOIN messages m ON m.row_id = messages_fts.rowid WHERE messages_fts MATCH 'hello' AND {search_filter} ORDER BY m.timestamp DESC, m.seq DESC, m.id DESC LIMIT 20"
        );
        for (name, sql) in [
            ("timeline", timeline),
            ("chat list", chat_list),
            ("expired chats", expired_chats),
            ("purge", purge),
            ("search", search),
        ] {
            let lines = plan(&conn, &sql);
            let scans_messages = lines.iter().any(|line| {
                let mut words = line.split_whitespace();
                words.next() == Some("SCAN")
                    && matches!(words.next(), Some("messages" | "m"))
            });
            assert!(!scans_messages, "{name} scans messages: {lines:?}");
        }
    }

    #[test]
    fn chat_preview_and_unread_drop_expired_last_message_immediately() {
        let store = store();
        let mut summary = chat("c", 100);
        summary.last_message_preview = "secret".into();
        summary.unread_count = 1;
        summary.last_message_outgoing = false;
        store.upsert_chat(&summary).unwrap();
        let mut incoming = expiring("last", 100, 100);
        incoming.outgoing = false;
        store.upsert_message(&incoming).unwrap();
        store.set_test_now(199);
        let before = store.get_chat(&c()).unwrap().unwrap();
        assert_eq!(before.last_message_preview, "secret");
        assert_eq!(before.unread_count, 1);
        store.set_test_now(200);
        let after = store.get_chat(&c()).unwrap().unwrap();
        assert!(after.last_message_preview.is_empty());
        assert_eq!(after.unread_count, 0);
        assert!(store.list_chats(ChatFilter::Unread).unwrap().is_empty());
    }

    #[test]
    fn expiring_last_message_keeps_unread_for_manually_marked_unread_chat() {
        let store = store();
        let mut summary = chat("c", 100);
        summary.unread_count = 1;
        store.upsert_chat(&summary).unwrap();
        assert!(store.set_marked_unread(&c(), true).unwrap());
        assert!(store.is_marked_unread(&c()).unwrap());
        store.upsert_chat(&summary).unwrap();
        assert!(store.is_marked_unread(&c()).unwrap());

        let mut incoming = expiring("last", 100, 100);
        incoming.outgoing = false;
        store.upsert_message(&incoming).unwrap();
        store.set_test_now(200);
        let after = store.get_chat(&c()).unwrap().unwrap();
        assert_eq!(after.unread_count, 1);
        assert_eq!(store.list_chats(ChatFilter::Unread).unwrap().len(), 1);

        assert!(store.set_unread_count(&c(), 0).unwrap());
        assert!(!store.is_marked_unread(&c()).unwrap());
        assert_eq!(store.get_chat(&c()).unwrap().unwrap().unread_count, 0);
    }

    #[test]
    fn media_reference_check_detects_other_local_thumbnail_and_link_users() {
        let store = store();
        let path = std::path::Path::new("/cache/media/a.jpg");
        let mut first = image("first", "a");
        first.chat_id = c();
        let mut second = image("second", "b");
        second.chat_id = c();
        store.upsert_messages(&[first, second]).unwrap();
        assert!(!store.media_path_referenced(&c(), &m("first"), path).unwrap());
        store
            .update_media(&c(), &m("second"), &MediaStatus::Ready, Some(path), None)
            .unwrap();
        assert!(store.media_path_referenced(&c(), &m("first"), path).unwrap());
        assert!(!store.media_path_referenced(&c(), &m("second"), path).unwrap());

        let thumb = std::path::Path::new("/cache/media/t.jpg");
        store
            .update_media(&c(), &m("first"), &MediaStatus::Ready, None, Some(thumb))
            .unwrap();
        assert!(store.media_path_referenced(&c(), &m("second"), thumb).unwrap());

        let mut link = text("third", 3, "https://example.com");
        link.chat_id = c();
        link.link_preview = Some(LinkPreview {
            url: "https://example.com".into(),
            title: None,
            description: None,
            canonical_url: None,
            thumbnail_path: Some("/cache/media/link.jpg".into()),
        });
        store.upsert_message(&link).unwrap();
        assert!(store
            .media_path_referenced(
                &c(),
                &m("first"),
                std::path::Path::new("/cache/media/link.jpg")
            )
            .unwrap());
    }

    #[test]
    fn media_reference_check_detects_status_item_local_and_thumbnail_paths() {
        let store = store();
        let status = |id: &str, content: StatusContent| StatusItem {
            id: MessageId::new(id),
            author: UserId::new("15550001111@s.whatsapp.net"),
            author_name: "Ana".into(),
            wire_author: None,
            outgoing: true,
            timestamp: 100,
            content,
            viewed: false,
            raw_proto: None,
            audience: None,
        };
        let image_path = std::path::Path::new("/cache/status/image.jpg");
        let image_thumb = std::path::Path::new("/cache/status/image.thumb.jpg");
        let video_path = std::path::Path::new("/cache/status/video.mp4");
        let video_thumb = std::path::Path::new("/cache/status/video.thumb.jpg");
        store
            .upsert_status(
                &status(
                    "image",
                    StatusContent::Image {
                        media: MediaMeta {
                            local_path: Some(image_path.to_path_buf()),
                            thumbnail_path: Some(image_thumb.to_path_buf()),
                            status: MediaStatus::Ready,
                            ..MediaMeta::default()
                        },
                        caption: None,
                    },
                ),
                None,
            )
            .unwrap();
        store
            .upsert_status(
                &status(
                    "video",
                    StatusContent::Video {
                        media: MediaMeta {
                            local_path: Some(video_path.to_path_buf()),
                            thumbnail_path: Some(video_thumb.to_path_buf()),
                            status: MediaStatus::Ready,
                            ..MediaMeta::default()
                        },
                        caption: None,
                        duration_secs: None,
                    },
                ),
                None,
            )
            .unwrap();
        for path in [image_path, image_thumb, video_path, video_thumb] {
            assert!(store.media_path_referenced_any(path).unwrap());
            assert!(store.media_path_referenced(&c(), &m("other"), path).unwrap());
        }
        assert!(!store
            .media_path_referenced_any(std::path::Path::new("/cache/status/none.jpg"))
            .unwrap());
    }

    #[test]
    fn media_reference_check_detects_order_thumbnail_path() {
        let store = store();
        let order_thumb = std::path::Path::new("/cache/media/order.thumb.jpg");
        let order = message(
            "ord1",
            10,
            MessageKind::Order(OrderCard {
                order_id: "o1".into(),
                thumbnail_path: Some(order_thumb.to_path_buf()),
                ..Default::default()
            }),
        );
        store.upsert_message(&order).unwrap();
        assert!(store.media_path_referenced_any(order_thumb).unwrap());
        assert!(store.media_path_referenced(&c(), &m("other"), order_thumb).unwrap());
        assert!(!store.media_path_referenced(&c(), &m("ord1"), order_thumb).unwrap());
    }
}
