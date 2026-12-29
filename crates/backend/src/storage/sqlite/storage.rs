use std::path::PathBuf;

use rusqlite::params;

use super::SqliteChatStore;
use super::expiry::{not_expired_sql, path_referenced};
use super::sql::to_json;
use crate::domain::{ChatId, ClearedMedia, MediaReference, MediaStatus, MessageId};
use crate::storage::Result;

pub(super) fn media_references(
    store: &SqliteChatStore,
    chat: Option<&ChatId>,
    now: i64,
) -> Result<Vec<MediaReference>> {
    let conn = store.read_conn();
    let filter = not_expired_sql("m.", now);
    let base = format!(
        "SELECT m.chat_id, m.id, m.media_local_path, m.media_thumbnail_path,
                CASE WHEN m.raw_proto IS NULL THEN 1 ELSE 0 END
         FROM messages m
         WHERE m.deleted = 0 AND m.view_once = 0
           AND NOT (m.outgoing = 1 AND m.receipt IN ('\"Pending\"', '\"Failed\"'))
           AND (m.media_local_path IS NOT NULL OR m.media_thumbnail_path IS NOT NULL)
           AND {filter}"
    );
    fn mapper(row: &rusqlite::Row<'_>) -> rusqlite::Result<MediaReference> {
        let local: Option<String> = row.get(2)?;
        let thumbnail: Option<String> = row.get(3)?;
        Ok(MediaReference {
            chat_id: ChatId(row.get(0)?),
            message_id: MessageId(row.get(1)?),
            local_path: local.map(PathBuf::from),
            thumbnail_path: thumbnail.map(PathBuf::from),
            irreplaceable: row.get::<_, i64>(4)? != 0,
        })
    }
    if let Some(chat) = chat {
        let sql = format!("{base} AND m.chat_id = ?1 ORDER BY m.timestamp, m.seq, m.id");
        let mut stmt = conn.prepare_cached(&sql)?;
        let rows = stmt.query_map(params![chat.0], mapper)?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    } else {
        let sql = format!(
            "{base}
             AND NOT EXISTS (
                 SELECT 1 FROM chats c WHERE c.id = m.chat_id AND c.is_locked = 1
             )
             ORDER BY m.chat_id, m.timestamp, m.seq, m.id"
        );
        let mut stmt = conn.prepare_cached(&sql)?;
        let rows = stmt.query_map([], mapper)?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }
}

pub(super) fn clear_media_for_paths(
    store: &SqliteChatStore,
    chat: &ChatId,
    paths: &[PathBuf],
    now: i64,
) -> Result<ClearedMedia> {
    store.with_tx(|tx| {
        let mut updated: Vec<MessageId> = Vec::new();
        let mut to_queue: Vec<PathBuf> = Vec::new();
        for path in paths {
            let Some(text) = path.to_str() else {
                continue;
            };
            let rows: Vec<(String, Option<String>, Option<String>, bool)> = {
                let mut stmt = tx.prepare_cached(
                    "SELECT id, media_local_path, media_thumbnail_path, raw_proto IS NULL
                     FROM messages
                     WHERE chat_id = ?1
                       AND (media_local_path = ?2 OR media_thumbnail_path = ?2)
                       AND NOT (outgoing = 1 AND receipt IN ('\"Pending\"', '\"Failed\"'))",
                )?;
                let mapped = stmt.query_map(params![chat.0, text], |row| {
                    Ok((
                        row.get(0)?,
                        row.get(1)?,
                        row.get(2)?,
                        row.get::<_, i64>(3)? != 0,
                    ))
                })?;
                mapped.collect::<rusqlite::Result<_>>()?
            };
            for (id, local, thumbnail, raw_missing) in rows {
                if local.as_deref() == Some(text) {
                    let status = if raw_missing {
                        MediaStatus::DeletedPermanently
                    } else {
                        MediaStatus::Deleted
                    };
                    let status_json = to_json(&status)?;
                    tx.execute(
                        "UPDATE messages
                         SET media_local_path = NULL, media_thumbnail_path = NULL,
                             media_status_json = ?3
                         WHERE chat_id = ?1 AND id = ?2",
                        params![chat.0, id, status_json],
                    )?;
                    if let Some(thumbnail) = thumbnail {
                        to_queue.push(PathBuf::from(thumbnail));
                    }
                    updated.push(MessageId(id));
                } else if thumbnail.as_deref() == Some(text) {
                    tx.execute(
                        "UPDATE messages SET media_thumbnail_path = NULL
                         WHERE chat_id = ?1 AND id = ?2",
                        params![chat.0, id],
                    )?;
                }
            }
            to_queue.push(path.clone());
        }
        updated.sort();
        updated.dedup();
        to_queue.sort();
        to_queue.dedup();
        let mut queued_paths = Vec::new();
        for path in to_queue {
            if path_referenced(tx, &path, None)? {
                continue;
            }
            let Some(text) = path.to_str() else {
                continue;
            };
            tx.execute(
                "INSERT INTO pending_file_deletes (path, queued_at) VALUES (?1, ?2)
                 ON CONFLICT(path) DO NOTHING",
                params![text, now],
            )?;
            queued_paths.push(path);
        }
        Ok(ClearedMedia {
            messages: updated,
            queued_paths,
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::*;
    use crate::storage::sqlite::test_support::*;

    #[test]
    fn media_references_and_clear_protect_unsent_outgoing_and_queue_orphaned_thumbs() {
        let store = store();
        store.upsert_chat(&chat("c", 10)).unwrap();

        let mut pending = image("pending", "p");
        pending.outgoing = true;
        pending.receipt = ReceiptState::Pending;
        pending.kind.media_mut().unwrap().local_path = Some("/m/pending.jpg".into());
        pending.kind.media_mut().unwrap().thumbnail_path = Some("/m/pending.thumb.jpg".into());

        let mut failed = image("failed", "f");
        failed.outgoing = true;
        failed.receipt = ReceiptState::Failed;
        failed.kind.media_mut().unwrap().local_path = Some("/m/failed.jpg".into());
        failed.kind.media_mut().unwrap().thumbnail_path = Some("/m/failed.thumb.jpg".into());

        let mut sent = image("sent", "s");
        sent.outgoing = true;
        sent.receipt = ReceiptState::Sent;
        sent.kind.media_mut().unwrap().local_path = Some("/m/sent.jpg".into());
        sent.kind.media_mut().unwrap().thumbnail_path = Some("/m/sent.thumb.jpg".into());

        let mut shared_src = image("shared1", "sh1");
        shared_src.outgoing = false;
        shared_src.kind.media_mut().unwrap().local_path = Some("/m/shared1.jpg".into());
        shared_src.kind.media_mut().unwrap().thumbnail_path = Some("/m/shared.thumb.jpg".into());

        let mut shared_other = image("shared2", "sh2");
        shared_other.outgoing = false;
        shared_other.kind.media_mut().unwrap().local_path = Some("/m/shared2.jpg".into());
        shared_other.kind.media_mut().unwrap().thumbnail_path = Some("/m/shared.thumb.jpg".into());

        store
            .upsert_messages(&[pending, failed, sent, shared_src, shared_other])
            .unwrap();
        for id in ["pending", "failed", "sent", "shared1", "shared2"] {
            store.set_raw_message(&c(), &m(id), b"raw").unwrap();
        }

        let refs = store.media_references(Some(&c()), 100).unwrap();
        let ref_ids: Vec<&str> = refs.iter().map(|r| r.message_id.as_str()).collect();
        assert_eq!(ref_ids, ["sent", "shared1", "shared2"]);

        let cleared_unsent = store
            .clear_media_for_paths(
                &c(),
                &[PathBuf::from("/m/pending.jpg"), PathBuf::from("/m/failed.jpg")],
                200,
            )
            .unwrap();
        assert!(cleared_unsent.messages.is_empty());
        assert!(cleared_unsent.queued_paths.is_empty());
        assert_eq!(
            store.get_message(&c(), &m("pending")).unwrap().unwrap().kind.media().unwrap().local_path,
            Some(PathBuf::from("/m/pending.jpg"))
        );
        assert_eq!(
            store.get_message(&c(), &m("failed")).unwrap().unwrap().kind.media().unwrap().local_path,
            Some(PathBuf::from("/m/failed.jpg"))
        );

        let cleared_sent = store
            .clear_media_for_paths(
                &c(),
                &[PathBuf::from("/m/sent.jpg"), PathBuf::from("/m/shared1.jpg")],
                200,
            )
            .unwrap();
        assert_eq!(cleared_sent.messages, vec![m("sent"), m("shared1")]);
        assert!(cleared_sent.queued_paths.contains(&PathBuf::from("/m/sent.jpg")));
        assert!(cleared_sent.queued_paths.contains(&PathBuf::from("/m/sent.thumb.jpg")));
        assert!(cleared_sent.queued_paths.contains(&PathBuf::from("/m/shared1.jpg")));
        assert!(!cleared_sent.queued_paths.contains(&PathBuf::from("/m/shared.thumb.jpg")));
        let saved_sent = store.get_message(&c(), &m("sent")).unwrap().unwrap();
        assert_eq!(saved_sent.kind.media().unwrap().local_path, None);
        assert_eq!(saved_sent.kind.media().unwrap().thumbnail_path, None);
        let pending_deletes: Vec<PathBuf> = store
            .pending_file_deletes()
            .unwrap()
            .into_iter()
            .map(|p| p.path)
            .collect();
        assert!(pending_deletes.contains(&PathBuf::from("/m/sent.thumb.jpg")));
        assert!(!pending_deletes.contains(&PathBuf::from("/m/shared.thumb.jpg")));
    }

    #[test]
    fn mark_view_once_opened_and_scrub_opened_view_once_erase_media_keys_and_queue_files() {
        let store = store();
        store.upsert_chat(&chat("c", 10)).unwrap();

        let mut vo = image("vo1", "once");
        vo.view_once = true;
        vo.kind.media_mut().unwrap().local_path = Some("/m/vo1.jpg".into());
        vo.kind.media_mut().unwrap().thumbnail_path = Some("/m/vo1.thumb.jpg".into());
        vo.kind.media_mut().unwrap().status = MediaStatus::Ready;
        vo.link_preview = Some(LinkPreview {
            url: "https://example.com".into(),
            title: None,
            description: None,
            canonical_url: None,
            thumbnail_path: Some("/m/vo1.link.jpg".into()),
        });

        let mut legacy = image("vo-legacy", "legacy");
        legacy.view_once = true;
        legacy.view_once_opened = true;
        legacy.kind.media_mut().unwrap().local_path = Some("/m/vo-legacy.jpg".into());
        legacy.kind.media_mut().unwrap().thumbnail_path = Some("/m/vo-legacy.thumb.jpg".into());
        legacy.kind.media_mut().unwrap().status = MediaStatus::Ready;

        let mut shared = image("shared", "keep");
        shared.kind.media_mut().unwrap().local_path = Some("/m/shared-vo.jpg".into());
        let mut vo_shared = image("vo-shared", "once-shared");
        vo_shared.view_once = true;
        vo_shared.kind.media_mut().unwrap().local_path = Some("/m/shared-vo.jpg".into());

        store.upsert_messages(&[vo, legacy, shared, vo_shared]).unwrap();
        for id in ["vo1", "vo-legacy", "vo-shared"] {
            store.set_raw_message(&c(), &m(id), b"secret-raw").unwrap();
            store.set_media_sha256(&c(), &m(id), &[0xAB; 32]).unwrap();
        }

        assert!(store.mark_view_once_opened(&c(), &m("vo1")).unwrap());
        let opened = store.get_message(&c(), &m("vo1")).unwrap().unwrap();
        assert!(opened.view_once_opened);
        assert!(opened.link_preview.is_none());
        let opened_media = opened.kind.media().unwrap();
        assert_eq!(opened_media.local_path, Some("/m/vo1.jpg".into()));
        assert_eq!(opened_media.thumbnail_path, None);
        assert_eq!(opened_media.status, MediaStatus::Ready);
        assert!(store.get_raw_message(&c(), &m("vo1")).unwrap().is_none());
        let vo1_sha: Option<Vec<u8>> = store
            .conn()
            .query_row(
                "SELECT media_sha256 FROM messages WHERE chat_id = 'c' AND id = 'vo1'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert!(vo1_sha.is_none());

        assert!(store.scrub_view_once_media(&c(), &m("vo1")).unwrap());
        let scrubbed = store.get_message(&c(), &m("vo1")).unwrap().unwrap();
        let scrubbed_media = scrubbed.kind.media().unwrap();
        assert_eq!(scrubbed_media.local_path, None);
        assert_eq!(scrubbed_media.thumbnail_path, None);
        assert_eq!(scrubbed_media.status, MediaStatus::DeletedPermanently);

        assert!(store.mark_view_once_opened(&c(), &m("vo-shared")).unwrap());
        assert!(store.scrub_view_once_media(&c(), &m("vo-shared")).unwrap());
        assert_eq!(store.scrub_opened_view_once_messages().unwrap(), 1);
        assert_eq!(store.scrub_opened_view_once_messages().unwrap(), 0);
        assert!(store.get_raw_message(&c(), &m("vo-legacy")).unwrap().is_none());
        let legacy_msg = store.get_message(&c(), &m("vo-legacy")).unwrap().unwrap();
        assert_eq!(
            legacy_msg.kind.media().unwrap().status,
            MediaStatus::DeletedPermanently
        );
        assert_eq!(legacy_msg.kind.media().unwrap().local_path, None);

        let queued: Vec<String> = store
            .pending_file_deletes()
            .unwrap()
            .into_iter()
            .map(|p| p.path.to_string_lossy().into_owned())
            .collect();
        for expected in [
            "/m/vo1.jpg",
            "/m/vo1.thumb.jpg",
            "/m/vo1.link.jpg",
            "/m/vo-legacy.jpg",
            "/m/vo-legacy.thumb.jpg",
        ] {
            assert!(queued.contains(&expected.to_owned()), "missing {expected}");
        }
        assert!(!queued.contains(&"/m/shared-vo.jpg".to_owned()));
    }
}
