use rusqlite::{OptionalExtension, params};

use super::SqliteChatStore;
use crate::domain::{ChatId, CommentItem, MessageId, UserId};
use crate::storage::Result;

fn not_expired_comment_sql(now: i64) -> String {
    let start = "(CASE WHEN ephemeral_start > 0 THEN ephemeral_start ELSE timestamp END)";
    format!("(ephemeral_expiration = 0 OR {start} <= 0 OR ({start} + ephemeral_expiration) > {now})")
}

pub(super) fn upsert_community_comment(
    store: &SqliteChatStore,
    comment: &CommentItem,
) -> Result<bool> {
    store.with_tx(|tx| {
        let tombstoned: bool = tx
            .prepare_cached(
                "SELECT EXISTS(
                     SELECT 1 FROM deleted_message_tombstones WHERE chat_id = ?1 AND message_id = ?2
                 ) OR EXISTS(
                     SELECT 1 FROM expired_message_tombstones WHERE chat_id = ?1 AND message_id = ?2
                 )",
            )?
            .query_row([&comment.chat_id.0, &comment.id.0], |row| row.get(0))?;
        if tombstoned {
            return Ok(false);
        }
        let changed = tx
            .prepare_cached(
                "INSERT INTO community_comments
                     (chat_id, parent_message_id, id, sender_id, sender_name, outgoing, timestamp, text, ephemeral_expiration, ephemeral_start)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
                 ON CONFLICT (chat_id, parent_message_id, id) DO UPDATE SET
                     sender_name = excluded.sender_name,
                     timestamp = excluded.timestamp,
                     text = excluded.text,
                     ephemeral_expiration = CASE
                         WHEN community_comments.ephemeral_expiration > 0 THEN community_comments.ephemeral_expiration
                         ELSE excluded.ephemeral_expiration
                     END,
                     ephemeral_start = CASE
                         WHEN community_comments.ephemeral_start > 0 THEN community_comments.ephemeral_start
                         WHEN community_comments.ephemeral_expiration = 0 THEN excluded.ephemeral_start
                         WHEN excluded.ephemeral_start > 0
                              AND (community_comments.timestamp <= 0 OR excluded.ephemeral_start <= community_comments.timestamp)
                         THEN excluded.ephemeral_start
                         ELSE community_comments.ephemeral_start
                     END
                 WHERE community_comments.sender_id = excluded.sender_id
                   AND community_comments.outgoing = excluded.outgoing
                   AND (excluded.sender_name != community_comments.sender_name
                        OR excluded.timestamp != community_comments.timestamp
                        OR excluded.text != community_comments.text
                        OR (community_comments.ephemeral_expiration = 0 AND (excluded.ephemeral_expiration > 0 OR (community_comments.ephemeral_start = 0 AND excluded.ephemeral_start > 0)))
                        OR (community_comments.ephemeral_start = 0 AND excluded.ephemeral_start > 0 AND (community_comments.timestamp <= 0 OR excluded.ephemeral_start <= community_comments.timestamp)))",
            )?
            .execute(params![
                &comment.chat_id.0,
                &comment.parent_message_id.0,
                &comment.id.0,
                &comment.sender_id.0,
                &comment.sender_name,
                comment.outgoing,
                comment.timestamp,
                &comment.text,
                comment.ephemeral_expiration,
                comment.ephemeral_start,
            ])?;
        Ok(changed > 0)
    })
}

pub(super) fn update_community_comment_text(
    store: &SqliteChatStore,
    chat: &ChatId,
    id: &MessageId,
    text: &str,
) -> Result<Option<MessageId>> {
    store.with_tx(|tx| {
        let row: Option<(String, String)> = tx
            .prepare_cached(
                "SELECT parent_message_id, text
                 FROM community_comments
                 WHERE chat_id = ?1 AND id = ?2
                 ORDER BY timestamp DESC
                 LIMIT 1",
            )?
            .query_row([&chat.0, &id.0], |row| Ok((row.get(0)?, row.get(1)?)))
            .optional()?;
        let Some((parent_message_id, current_text)) = row else {
            return Ok(None);
        };
        if current_text == text {
            return Ok(None);
        }
        let changed = tx
            .prepare_cached(
                "UPDATE community_comments
                 SET text = ?4
                 WHERE chat_id = ?1 AND parent_message_id = ?2 AND id = ?3",
            )?
            .execute(params![&chat.0, &parent_message_id, &id.0, text])?;
        Ok((changed > 0).then(|| MessageId::new(parent_message_id)))
    })
}

pub(super) fn get_community_comment(
    store: &SqliteChatStore,
    chat: &ChatId,
    id: &MessageId,
) -> Result<Option<CommentItem>> {
    let conn = store.read_conn();
    let filter = not_expired_comment_sql(store.query_now());
    let sql = format!(
        "SELECT chat_id, parent_message_id, id, sender_id, sender_name, outgoing, timestamp, text, ephemeral_expiration, ephemeral_start
         FROM community_comments
         WHERE chat_id = ?1 AND id = ?2 AND {filter}
         ORDER BY timestamp DESC
         LIMIT 1"
    );
    let mut stmt = conn.prepare_cached(&sql)?;
    Ok(stmt
        .query_row([&chat.0, &id.0], |row| {
            Ok(CommentItem {
                chat_id: ChatId::new(row.get::<_, String>(0)?),
                parent_message_id: MessageId::new(row.get::<_, String>(1)?),
                id: MessageId::new(row.get::<_, String>(2)?),
                sender_id: UserId::new(row.get::<_, String>(3)?),
                sender_name: row.get(4)?,
                outgoing: row.get(5)?,
                timestamp: row.get(6)?,
                text: row.get(7)?,
                ephemeral_expiration: row.get(8)?,
                ephemeral_start: row.get(9)?,
            })
        })
        .optional()?)
}

pub(super) fn delete_community_comment(
    store: &SqliteChatStore,
    chat: &ChatId,
    id: &MessageId,
    deleted_at: i64,
) -> Result<Option<MessageId>> {
    store.with_tx(|tx| {
        let parent: Option<String> = tx
            .prepare_cached(
                "SELECT parent_message_id FROM community_comments WHERE chat_id = ?1 AND id = ?2 LIMIT 1",
            )?
            .query_row([&chat.0, &id.0], |row| row.get(0))
            .optional()?;
        tx.execute(
            "DELETE FROM community_comments WHERE chat_id = ?1 AND id = ?2",
            [&chat.0, &id.0],
        )?;
        tx.execute(
            "INSERT OR REPLACE INTO deleted_message_tombstones (chat_id, message_id, deleted_at)
             VALUES (?1, ?2, ?3)",
            params![&chat.0, &id.0, deleted_at],
        )?;
        Ok(parent.map(MessageId::new))
    })
}

pub(super) fn list_community_comments(
    store: &SqliteChatStore,
    chat: &ChatId,
    parent_message_id: &MessageId,
) -> Result<Vec<CommentItem>> {
    let conn = store.read_conn();
    let filter = not_expired_comment_sql(store.query_now());
    let sql = format!(
        "SELECT chat_id, parent_message_id, id, sender_id, sender_name, outgoing, timestamp, text, ephemeral_expiration, ephemeral_start
         FROM community_comments
         WHERE chat_id = ?1 AND parent_message_id = ?2 AND {filter}
         ORDER BY timestamp ASC, id ASC"
    );
    let mut stmt = conn.prepare_cached(&sql)?;
    let rows = stmt.query_map([&chat.0, &parent_message_id.0], |row| {
        Ok(CommentItem {
            chat_id: ChatId::new(row.get::<_, String>(0)?),
            parent_message_id: MessageId::new(row.get::<_, String>(1)?),
            id: MessageId::new(row.get::<_, String>(2)?),
            sender_id: UserId::new(row.get::<_, String>(3)?),
            sender_name: row.get(4)?,
            outgoing: row.get(5)?,
            timestamp: row.get(6)?,
            text: row.get(7)?,
            ephemeral_expiration: row.get(8)?,
            ephemeral_start: row.get(9)?,
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

pub(super) fn count_community_comments(
    store: &SqliteChatStore,
    chat: &ChatId,
) -> Result<Vec<(MessageId, usize)>> {
    let conn = store.read_conn();
    let filter = not_expired_comment_sql(store.query_now());
    let sql = format!(
        "SELECT parent_message_id, COUNT(*)
         FROM community_comments
         WHERE chat_id = ?1 AND {filter}
         GROUP BY parent_message_id
         ORDER BY parent_message_id ASC"
    );
    let mut stmt = conn.prepare_cached(&sql)?;
    let rows = stmt.query_map([&chat.0], |row| {
        let count: i64 = row.get(1)?;
        Ok((MessageId::new(row.get::<_, String>(0)?), count.max(0) as usize))
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

pub(super) fn delete_expired_community_comments(
    store: &SqliteChatStore,
    now: i64,
) -> Result<Vec<(ChatId, MessageId)>> {
    store.with_tx(|tx| {
        let deleted: Vec<(String, String, String)> = {
            let mut stmt = tx.prepare_cached(
                "DELETE FROM community_comments
                 WHERE ephemeral_expiration > 0
                   AND (CASE WHEN ephemeral_start > 0 THEN ephemeral_start ELSE timestamp END) > 0
                   AND (CASE WHEN ephemeral_start > 0 THEN ephemeral_start ELSE timestamp END) + ephemeral_expiration <= ?1
                 RETURNING chat_id, parent_message_id, id",
            )?;
            let rows = stmt.query_map([now], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                ))
            })?;
            rows.collect::<rusqlite::Result<_>>()?
        };
        let mut parents = std::collections::BTreeSet::new();
        if !deleted.is_empty() {
            let mut insert_tombstone = tx.prepare_cached(
                "INSERT INTO expired_message_tombstones (chat_id, message_id, expired_at)
                 VALUES (?1, ?2, ?3)
                 ON CONFLICT (chat_id, message_id) DO UPDATE SET
                     expired_at = MAX(expired_message_tombstones.expired_at, excluded.expired_at)",
            )?;
            for (chat_id, parent_id, id) in deleted {
                insert_tombstone.execute(params![&chat_id, &id, now])?;
                parents.insert((chat_id, parent_id));
            }
        }
        Ok(parents
            .into_iter()
            .map(|(chat_id, parent_id)| (ChatId::new(chat_id), MessageId::new(parent_id)))
            .collect())
    })
}

pub(super) fn delete_community_comments_for_chat(
    store: &SqliteChatStore,
    chat: &ChatId,
) -> Result<usize> {
    let changed = store
        .conn()
        .prepare_cached("DELETE FROM community_comments WHERE chat_id = ?1")?
        .execute([&chat.0])?;
    Ok(changed)
}

#[cfg(test)]
mod tests {
    use crate::domain::*;
    use crate::storage::sqlite::test_support::*;

    fn comment(chat: &str, parent: &str, id: &str, ts: i64, text: &str) -> CommentItem {
        CommentItem {
            id: MessageId::new(id),
            chat_id: ChatId::new(chat),
            parent_message_id: MessageId::new(parent),
            sender_id: UserId::new("u1"),
            sender_name: "Ana".into(),
            outgoing: false,
            timestamp: ts,
            text: text.into(),
            ephemeral_expiration: 0,
            ephemeral_start: 0,
        }
    }

    #[test]
    fn community_comments_upsert_list_count_and_delete() {
        let store = store();
        let chat_id = ChatId::new("comm@g.us");
        let p1 = MessageId::new("p1");
        let p2 = MessageId::new("p2");
        let c1 = comment("comm@g.us", "p1", "c1", 200, "second");
        let c2 = comment("comm@g.us", "p1", "c2", 100, "first");
        let c3 = comment("comm@g.us", "p2", "c3", 150, "other thread");

        assert!(store.upsert_community_comment(&c1).unwrap());
        assert!(!store.upsert_community_comment(&c1).unwrap());
        assert!(store.upsert_community_comment(&c2).unwrap());
        assert!(store.upsert_community_comment(&c3).unwrap());

        let mut edited = c1.clone();
        edited.text = "updated".into();
        assert!(store.upsert_community_comment(&edited).unwrap());

        let listed = store.list_community_comments(&chat_id, &p1).unwrap();
        assert_eq!(listed, vec![c2, edited]);
        assert_eq!(
            store.count_community_comments(&chat_id).unwrap(),
            vec![(p1.clone(), 2), (p2, 1)]
        );
        assert_eq!(store.delete_community_comments_for_chat(&chat_id).unwrap(), 3);
        assert!(store.list_community_comments(&chat_id, &p1).unwrap().is_empty());
        assert!(store.count_community_comments(&chat_id).unwrap().is_empty());
    }

    #[test]
    fn community_comments_reject_cross_sender_overwrite() {
        let store = store();
        let chat_id = ChatId::new("comm@g.us");
        let parent = MessageId::new("p1");
        let original = comment("comm@g.us", "p1", "c1", 100, "original");
        assert!(store.upsert_community_comment(&original).unwrap());

        let mut spoofed_sender = original.clone();
        spoofed_sender.sender_id = UserId::new("u2");
        spoofed_sender.sender_name = "Mallory".into();
        spoofed_sender.timestamp = 200;
        spoofed_sender.text = "spoofed".into();
        assert!(!store.upsert_community_comment(&spoofed_sender).unwrap());

        let mut flipped_outgoing = original.clone();
        flipped_outgoing.outgoing = true;
        flipped_outgoing.text = "flipped".into();
        assert!(!store.upsert_community_comment(&flipped_outgoing).unwrap());

        assert_eq!(
            store.list_community_comments(&chat_id, &parent).unwrap(),
            vec![original.clone()]
        );

        let mut edited = original;
        edited.text = "edited by author".into();
        assert!(store.upsert_community_comment(&edited).unwrap());
        assert_eq!(
            store.list_community_comments(&chat_id, &parent).unwrap(),
            vec![edited]
        );
    }
}
