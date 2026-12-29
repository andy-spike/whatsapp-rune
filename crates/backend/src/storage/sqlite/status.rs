use super::SqliteChatStore;
use std::path::Path;

use rusqlite::{OptionalExtension, params};

use super::sql::to_json;
use crate::domain::{
    MediaStatus, MessageId, StatusAudience, StatusContent, StatusItem, StatusViewerEntry, UserId,
};
use crate::storage::Result;

pub(super) fn upsert_status(
    store: &SqliteChatStore,
    item: &StatusItem,
    raw_proto: Option<&[u8]>,
) -> Result<()> {
    let content = to_json(&item.content)?;
    let audience = item
        .audience
        .as_ref()
        .map(serde_json::to_string)
        .transpose()?;
    let raw = raw_proto.or(item.raw_proto.as_deref());
    store.conn().execute(
        "INSERT INTO status_items
             (id, author_id, author_name, wire_author, outgoing, timestamp,
              content_json, viewed, raw_proto, audience_json)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
         ON CONFLICT(id) DO UPDATE SET
             author_id = excluded.author_id,
             author_name = excluded.author_name,
             wire_author = COALESCE(excluded.wire_author, status_items.wire_author),
             outgoing = excluded.outgoing,
             timestamp = excluded.timestamp,
             content_json = excluded.content_json,
             viewed = MAX(status_items.viewed, excluded.viewed),
             raw_proto = COALESCE(excluded.raw_proto, status_items.raw_proto),
             audience_json = COALESCE(excluded.audience_json, status_items.audience_json)",
        params![
            item.id.0,
            item.author.0,
            item.author_name,
            item.wire_author,
            item.outgoing,
            item.timestamp,
            content,
            item.viewed,
            raw,
            audience,
        ],
    )?;
    Ok(())
}

pub(super) fn delete_status(store: &SqliteChatStore, id: &MessageId) -> Result<bool> {
    store.with_tx(|tx| {
        tx.execute("DELETE FROM status_viewers WHERE status_id = ?1", [&id.0])?;
        let removed = tx.execute("DELETE FROM status_items WHERE id = ?1", [&id.0])?;
        Ok(removed > 0)
    })
}

pub(super) fn list_active_statuses(
    store: &SqliteChatStore,
    since_ts: i64,
) -> Result<Vec<StatusItem>> {
    store.with_tx(|tx| {
        tx.execute(
            "DELETE FROM status_viewers
             WHERE status_id IN (SELECT id FROM status_items WHERE timestamp < ?1 AND outgoing = 0)",
            [since_ts],
        )?;
        tx.execute(
            "DELETE FROM status_items WHERE timestamp < ?1 AND outgoing = 0",
            [since_ts],
        )?;
        let mut stmt = tx.prepare_cached(
            "SELECT id, author_id, author_name, wire_author, outgoing, timestamp,
                    content_json, viewed, audience_json
             FROM status_items
             WHERE timestamp >= ?1
             ORDER BY author_id ASC, timestamp ASC, id ASC",
        )?;
        let mut rows = stmt.query([since_ts])?;
        let mut items = Vec::new();
        while let Some(row) = rows.next()? {
            let content_json: String = row.get(6)?;
            let content: StatusContent = serde_json::from_str(&content_json)?;
            let audience_json: Option<String> = row.get(8)?;
            let audience: Option<StatusAudience> = audience_json
                .as_deref()
                .map(serde_json::from_str)
                .transpose()?;
            items.push(StatusItem {
                id: MessageId(row.get(0)?),
                author: UserId(row.get(1)?),
                author_name: row.get(2)?,
                wire_author: row.get(3)?,
                outgoing: row.get::<_, i64>(4)? != 0,
                timestamp: row.get(5)?,
                content,
                viewed: row.get::<_, i64>(7)? != 0,
                raw_proto: None,
                audience,
            });
        }
        Ok(items)
    })
}

pub(super) fn get_status(
    store: &SqliteChatStore,
    id: &MessageId,
) -> Result<Option<StatusItem>> {
    let conn = store.read_conn();
    let mut stmt = conn.prepare_cached(
        "SELECT id, author_id, author_name, wire_author, outgoing, timestamp,
                content_json, viewed, audience_json
         FROM status_items WHERE id = ?1",
    )?;
    let mut rows = stmt.query([&id.0])?;
    let mut out = None;
    if let Some(row) = rows.next()? {
        let content_json: String = row.get(6)?;
        let audience_json: Option<String> = row.get(8)?;
        out = Some(StatusItem {
            id: MessageId(row.get(0)?),
            author: UserId(row.get(1)?),
            author_name: row.get(2)?,
            wire_author: row.get(3)?,
            outgoing: row.get::<_, i64>(4)? != 0,
            timestamp: row.get(5)?,
            content: serde_json::from_str(&content_json)?,
            viewed: row.get::<_, i64>(7)? != 0,
            raw_proto: None,
            audience: audience_json
                .as_deref()
                .map(serde_json::from_str)
                .transpose()?,
        });
    }
    Ok(out)
}

pub(super) fn list_archived_own_statuses(
    store: &SqliteChatStore,
    before_ts: i64,
) -> Result<Vec<StatusItem>> {
    let conn = store.read_conn();
    let mut stmt = conn.prepare_cached(
        "SELECT id, author_id, author_name, wire_author, outgoing, timestamp,
                content_json, viewed, audience_json
         FROM status_items
         WHERE outgoing = 1 AND timestamp < ?1
         ORDER BY timestamp DESC, id ASC",
    )?;
    let mut rows = stmt.query([before_ts])?;
    let mut items = Vec::new();
    while let Some(row) = rows.next()? {
        let content_json: String = row.get(6)?;
        let audience_json: Option<String> = row.get(8)?;
        items.push(StatusItem {
            id: MessageId(row.get(0)?),
            author: UserId(row.get(1)?),
            author_name: row.get(2)?,
            wire_author: row.get(3)?,
            outgoing: row.get::<_, i64>(4)? != 0,
            timestamp: row.get(5)?,
            content: serde_json::from_str(&content_json)?,
            viewed: row.get::<_, i64>(7)? != 0,
            raw_proto: None,
            audience: audience_json
                .as_deref()
                .map(serde_json::from_str)
                .transpose()?,
        });
    }
    Ok(items)
}

pub(super) fn delete_archived_own_statuses(
    store: &SqliteChatStore,
    before_ts: i64,
) -> Result<usize> {
    store.with_tx(|tx| {
        tx.execute(
            "DELETE FROM status_viewers
             WHERE status_id IN (SELECT id FROM status_items WHERE outgoing = 1 AND timestamp < ?1)",
            [before_ts],
        )?;
        let removed = tx.execute(
            "DELETE FROM status_items WHERE outgoing = 1 AND timestamp < ?1",
            [before_ts],
        )?;
        Ok(removed)
    })
}

pub(super) fn mark_status_viewed(store: &SqliteChatStore, id: &MessageId) -> Result<bool> {
    let changed = store.conn().execute(
        "UPDATE status_items SET viewed = 1 WHERE id = ?1 AND viewed = 0",
        [&id.0],
    )?;
    Ok(changed > 0)
}

fn status_item_owned(store: &SqliteChatStore, status_id: &MessageId) -> Result<bool> {
    let owned: bool = store
        .read_conn()
        .prepare_cached(
            "SELECT EXISTS(SELECT 1 FROM status_items WHERE id = ?1 AND outgoing = 1)",
        )?
        .query_row([&status_id.0], |row| row.get(0))?;
    Ok(owned)
}

pub(super) fn record_status_viewer(
    store: &SqliteChatStore,
    status_id: &MessageId,
    viewer: &UserId,
    at: i64,
) -> Result<bool> {
    if !status_item_owned(store, status_id)? {
        return Ok(false);
    }
    let changed = store.conn().execute(
        "INSERT INTO status_viewers (status_id, viewer_id, viewed_at)
         VALUES (?1, ?2, ?3)
         ON CONFLICT(status_id, viewer_id) DO UPDATE SET
             viewed_at = COALESCE(status_viewers.viewed_at, excluded.viewed_at)",
        params![status_id.0, viewer.0, at],
    )?;
    Ok(changed > 0)
}

pub(super) fn set_status_reaction(
    store: &SqliteChatStore,
    status_id: &MessageId,
    viewer: &UserId,
    emoji: &str,
    at: i64,
) -> Result<bool> {
    if !status_item_owned(store, status_id)? {
        return Ok(false);
    }
    let emoji = emoji.trim();
    if emoji.is_empty() {
        store.conn().execute(
            "UPDATE status_viewers SET reaction = NULL, reacted_at = NULL
             WHERE status_id = ?1 AND viewer_id = ?2",
            params![status_id.0, viewer.0],
        )?;
        return Ok(true);
    }
    store.conn().execute(
        "INSERT INTO status_viewers (status_id, viewer_id, viewed_at, reaction, reacted_at)
         VALUES (?1, ?2, ?3, ?4, ?3)
         ON CONFLICT(status_id, viewer_id) DO UPDATE SET
             viewed_at = COALESCE(status_viewers.viewed_at, excluded.viewed_at),
             reaction = excluded.reaction,
             reacted_at = excluded.reacted_at",
        params![status_id.0, viewer.0, at, emoji],
    )?;
    Ok(true)
}

pub(super) fn list_status_viewers(
    store: &SqliteChatStore,
    status_id: &MessageId,
) -> Result<Vec<StatusViewerEntry>> {
    let conn = store.read_conn();
    let mut stmt = conn.prepare_cached(
        "SELECT viewer_id, viewed_at, reaction, reacted_at
         FROM status_viewers
         WHERE status_id = ?1
         ORDER BY COALESCE(reacted_at, viewed_at) DESC, viewer_id ASC",
    )?;
    let rows = stmt.query_map([&status_id.0], |row| {
        Ok(StatusViewerEntry {
            user_id: UserId(row.get(0)?),
            name: String::new(),
            avatar_path: None,
            viewed_at: row.get(1)?,
            reaction: row.get(2)?,
            reacted_at: row.get(3)?,
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

pub(super) fn set_status_muted(store: &SqliteChatStore, user: &UserId, muted: bool) -> Result<()> {
    let conn = store.conn();
    if muted {
        conn.execute(
            "INSERT INTO status_mutes (user_id, muted) VALUES (?1, 1)
             ON CONFLICT(user_id) DO UPDATE SET muted = 1",
            [&user.0],
        )?;
    } else {
        conn.execute("DELETE FROM status_mutes WHERE user_id = ?1", [&user.0])?;
    }
    Ok(())
}

pub(super) fn list_muted_status_users(store: &SqliteChatStore) -> Result<Vec<UserId>> {
    let conn = store.read_conn();
    let mut stmt = conn
        .prepare_cached("SELECT user_id FROM status_mutes WHERE muted = 1 ORDER BY user_id ASC")?;
    let rows = stmt.query_map([], |row| Ok(UserId(row.get(0)?)))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

pub(super) fn get_status_raw_proto(
    store: &SqliteChatStore,
    id: &MessageId,
) -> Result<Option<Vec<u8>>> {
    let raw: Option<Option<Vec<u8>>> = store
        .read_conn()
        .prepare_cached("SELECT raw_proto FROM status_items WHERE id = ?1")?
        .query_row([&id.0], |row| row.get(0))
        .optional()?;
    Ok(raw.flatten())
}

pub(super) fn update_status_media(
    store: &SqliteChatStore,
    id: &MessageId,
    status: MediaStatus,
    local_path: Option<&Path>,
) -> Result<bool> {
    let conn = store.conn();
    let existing: Option<String> = conn
        .prepare_cached("SELECT content_json FROM status_items WHERE id = ?1")?
        .query_row([&id.0], |row| row.get(0))
        .optional()?;
    let Some(json) = existing else {
        return Ok(false);
    };
    let mut content: StatusContent = serde_json::from_str(&json)?;
    let Some(media) = content.media_mut() else {
        return Ok(false);
    };
    media.status = status;
    if let Some(path) = local_path {
        media.local_path = Some(path.to_path_buf());
        let thumbnail = path.with_extension("thumb.jpg");
        if thumbnail.is_file() {
            media.thumbnail_path = Some(thumbnail);
        }
    }
    let updated = conn.execute(
        "UPDATE status_items SET content_json = ?2 WHERE id = ?1",
        params![id.0, to_json(&content)?],
    )?;
    Ok(updated > 0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::*;
    use crate::storage::sqlite::test_support::*;
    #[test]
    fn status_items_prune_ttl_and_persist_views_mutes_and_media() {
        let dir = std::env::temp_dir().join(format!("wr-status-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("app.db");
        let now = 1_700_000_000i64;
        let author_a = "15550001111@s.whatsapp.net";
        let author_b = "15550002222@s.whatsapp.net";
        let old = status_item(
            "old",
            author_a,
            now - STATUS_TTL_SECS - 1,
            StatusContent::Text {
                text: "expired".into(),
                background_argb: 0xFF1E6E4F,
                font: 0,
            },
        );
        let recent = status_item(
            "recent",
            author_a,
            now - 1_000,
            StatusContent::Image {
                media: MediaMeta {
                    mime_type: "image/jpeg".into(),
                    ..MediaMeta::default()
                },
                caption: Some("photo".into()),
            },
        );
        let other = status_item(
            "other",
            author_b,
            now - 200,
            StatusContent::Text {
                text: "hi".into(),
                background_argb: 0xFF1E6E4F,
                font: 2,
            },
        );
        {
            let store = SqliteChatStore::open(&path).unwrap();
            store.upsert_status(&old, Some(&[9])).unwrap();
            store.upsert_status(&recent, Some(&[7, 8])).unwrap();
            store.upsert_status(&other, None).unwrap();
            let active = store.list_active_statuses(now - STATUS_TTL_SECS).unwrap();
            assert_eq!(
                active
                    .iter()
                    .map(|item| item.id.as_str())
                    .collect::<Vec<_>>(),
                ["recent".to_owned(), "other".to_owned()]
            );
            assert!(store.get_status_raw_proto(&old.id).unwrap().is_none());
            assert_eq!(
                store.get_status_raw_proto(&recent.id).unwrap(),
                Some(vec![7, 8])
            );
            assert!(store.mark_status_viewed(&recent.id).unwrap());
            assert!(!store.mark_status_viewed(&recent.id).unwrap());
            store.set_status_muted(&other.author, true).unwrap();
            assert_eq!(
                store.list_muted_status_users().unwrap(),
                vec![other.author.clone()]
            );
            assert!(
                store
                    .update_status_media(&recent.id, MediaStatus::Downloading(0.0), None)
                    .unwrap()
            );
            assert!(
                store
                    .update_status_media(
                        &recent.id,
                        MediaStatus::Ready,
                        Some(Path::new("/tmp/status.jpg"))
                    )
                    .unwrap()
            );
        }
        let reopened = SqliteChatStore::open(&path).unwrap();
        let active = reopened.list_active_statuses(0).unwrap();
        assert_eq!(active.len(), 2);
        let recent = active
            .iter()
            .find(|item| item.id.as_str() == "recent")
            .unwrap();
        assert!(recent.viewed);
        let media = recent.content.media().unwrap();
        assert_eq!(media.status, MediaStatus::Ready);
        assert_eq!(
            media.local_path.as_deref(),
            Some(Path::new("/tmp/status.jpg"))
        );
        assert_eq!(
            reopened.get_status_raw_proto(&recent.id).unwrap(),
            Some(vec![7, 8])
        );
        assert_eq!(
            reopened.list_muted_status_users().unwrap(),
            vec![UserId::new(author_b)]
        );
        reopened
            .set_status_muted(&UserId::new(author_b), false)
            .unwrap();
        assert!(reopened.list_muted_status_users().unwrap().is_empty());
        reopened.clear_account_data().unwrap();
        assert!(reopened.list_active_statuses(0).unwrap().is_empty());
        drop(reopened);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
