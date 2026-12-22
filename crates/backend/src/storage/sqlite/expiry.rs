use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::{OptionalExtension, params};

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

pub(super) fn not_expired_sql(prefix: &str, now: i64) -> String {
    let p = prefix;
    let start = format!(
        "(CASE WHEN {p}ephemeral_start > 0 THEN {p}ephemeral_start ELSE {p}timestamp END)"
    );
    let effective = format!(
        "MAX({now}, COALESCE((SELECT MAX(timestamp) FROM messages WHERE deleted = 0), 0))"
    );
    let system = "{\"System\"%";
    let call = "{\"Call\"%";
    format!(
        "NOT ({p}ephemeral_expiration > 0 AND {p}kept = 0 AND {start} > 0 AND {start} + {p}ephemeral_expiration <= {effective} AND {p}kind_json NOT LIKE '{system}' AND {p}kind_json NOT LIKE '{call}')"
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
            current_secs()
        }
    }
}

pub(super) fn expired_messages(
    store: &SqliteChatStore,
    now: i64,
    limit: usize,
) -> Result<Vec<ExpiredMessage>> {
    if limit == 0 {
        return Ok(Vec::new());
    }
    let conn = store.read_conn();
    let expiry = not_expired_sql("m.", now);
    let sql = format!(
        "SELECT {MESSAGE_COLUMNS}, m.row_id FROM messages m
         WHERE NOT ({expiry})
         ORDER BY m.timestamp ASC, m.row_id ASC LIMIT ?1"
    );
    let mut stmt = conn.prepare(&sql)?;
    let mut rows = stmt.query([sql_limit(limit)])?;
    let mut out = Vec::new();
    while let Some(row) = rows.next()? {
        let message = message_from_row(row)?;
        let row_id: i64 = row.get(23)?;
        out.push(ExpiredMessage { row_id, message });
    }
    Ok(out)
}

pub(super) fn next_expiration(store: &SqliteChatStore, now: i64) -> Result<Option<i64>> {
    let conn = store.read_conn();
    let effective = format!(
        "MAX({now}, COALESCE((SELECT MAX(timestamp) FROM messages WHERE deleted = 0), 0))"
    );
    let sql = format!(
        "SELECT MIN((CASE WHEN ephemeral_start > 0 THEN ephemeral_start ELSE timestamp END) + ephemeral_expiration) FROM messages
         WHERE ephemeral_expiration > 0 AND kept = 0
           AND (CASE WHEN ephemeral_start > 0 THEN ephemeral_start ELSE timestamp END) > 0
           AND kind_json NOT LIKE '{{\"System\"%'
           AND kind_json NOT LIKE '{{\"Call\"%'
           AND (CASE WHEN ephemeral_start > 0 THEN ephemeral_start ELSE timestamp END) + ephemeral_expiration > {effective}"
    );
    let next: Option<i64> = conn.query_row(&sql, [], |row| row.get(0))?;
    Ok(next)
}

pub(super) fn media_path_referenced(
    store: &SqliteChatStore,
    chat: &ChatId,
    id: &MessageId,
    path: &Path,
) -> Result<bool> {
    let Some(text) = path.to_str() else {
        return Ok(false);
    };
    let conn = store.read_conn();
    let count: i64 = conn.query_row(
        "SELECT COUNT(*) FROM messages
         WHERE NOT (chat_id = ?1 AND id = ?2)
           AND (media_local_path = ?3 OR media_thumbnail_path = ?3
                OR (link_preview_json IS NOT NULL AND instr(link_preview_json, ?3) > 0))",
        params![chat.0, id.0, text],
        |row| row.get(0),
    )?;
    Ok(count > 0)
}

pub(super) fn is_message_expired(
    store: &SqliteChatStore,
    chat: &ChatId,
    id: &MessageId,
    now: i64,
) -> Result<bool> {
    let filter = not_expired_sql("", now);
    let sql = format!(
        "SELECT EXISTS(SELECT 1 FROM messages
         WHERE chat_id = ?1 AND id = ?2 AND NOT ({filter}))"
    );
    let found: bool = store
        .read_conn()
        .query_row(&sql, params![chat.0, id.0], |row| row.get(0))?;
    Ok(found)
}

pub(super) fn refresh_chat_previews(
    conn: &rusqlite::Connection,
    chats: &mut [crate::domain::ChatSummary],
    now: i64,
) -> Result<()> {
    use super::message_query::query_messages;
    use super::schema::MESSAGE_COLUMNS;
    use crate::domain::{MediaPreview, ReceiptState, last_sender_of};
    let read_json = serde_json::to_string(&ReceiptState::Read)?;
    for chat in chats.iter_mut() {
        let filter = not_expired_sql("", now);
        let near_sql = format!(
            "SELECT EXISTS(SELECT 1 FROM messages
             WHERE chat_id = ?1 AND timestamp >= ?2 AND NOT ({filter}))"
        );
        let stale: bool = conn.query_row(
            &near_sql,
            params![chat.id.0, chat.last_message_ts],
            |row| row.get(0),
        )?;
        if !stale {
            continue;
        }
        let latest_sql = format!(
            "SELECT {MESSAGE_COLUMNS} FROM messages
             WHERE chat_id = ?1 AND {filter}
             ORDER BY timestamp DESC, id DESC LIMIT 1"
        );
        let latest = query_messages(conn, &latest_sql, params![chat.id.0])?.pop();
        match latest {
            Some(message) => {
                chat.last_message_preview = if message.deleted {
                    "This message was deleted".to_owned()
                } else {
                    message.kind.preview()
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
        chat.unread_count = unread.max(0).min(i64::from(u32::MAX)) as u32;
    }
    Ok(())
}

pub(super) fn max_message_timestamp(store: &SqliteChatStore) -> Result<i64> {
    let value: Option<i64> = store
        .read_conn()
        .query_row(
            "SELECT MAX(timestamp) FROM messages WHERE deleted = 0",
            [],
            |row| row.get(0),
        )
        .optional()?
        .flatten();
    Ok(value.unwrap_or(0))
}

#[cfg(test)]
mod tests {
    use crate::domain::*;
    use crate::storage::ChatStore;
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
    fn clock_before_newest_message_does_not_resurrect_expired_rows() {
        let store = store();
        store.upsert_chat(&chat("c", 10)).unwrap();
        let expired = expiring("expired", 100, 100);
        let newer = expiring("newer", 2_000, 100);
        store.upsert_messages(&[expired, newer]).unwrap();
        store.set_test_now(50);
        assert!(store.get_message(&c(), &m("expired")).unwrap().is_none());
        assert!(store.get_message(&c(), &m("newer")).unwrap().is_some());
        let batch = store.expired_messages(50, 10).unwrap();
        assert_eq!(batch.len(), 1);
        assert_eq!(batch[0].message.id, m("expired"));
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
}
