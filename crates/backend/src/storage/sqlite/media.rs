use super::SqliteChatStore;
use std::path::{Path, PathBuf};

use rusqlite::params;

use super::sql::{path_text, sql_limit, to_json};
use crate::domain::{ChatId, MediaStatus, MessageId, MessageItem, MessageKind, message_urls};
use crate::storage::{MediaShaSibling, Result, UnindexedMediaRawRow};

impl SqliteChatStore {
    pub fn update_media(
        &self,
        chat: &ChatId,
        id: &MessageId,
        status: &MediaStatus,
        local_path: Option<&Path>,
        thumbnail_path: Option<&Path>,
    ) -> Result<bool> {
        let changed = self.conn().execute(
            "UPDATE messages SET media_status_json = ?3,
                 media_local_path = COALESCE(?4, media_local_path),
                 media_thumbnail_path = COALESCE(?5, media_thumbnail_path)
             WHERE chat_id = ?1 AND id = ?2 AND deleted = 0 AND view_once_opened = 0",
            params![
                chat.0,
                id.0,
                to_json(status)?,
                path_text(local_path)?,
                path_text(thumbnail_path)?,
            ],
        )?;
        Ok(changed > 0)
    }

    pub fn clear_media_path(&self, path: &Path) -> Result<usize> {
        Ok(self.clear_media_path_returning(path)?.len())
    }

    pub fn clear_media_path_returning(&self, path: &Path) -> Result<Vec<(ChatId, MessageId)>> {
        let Some(text) = path_text(Some(path))? else {
            return Ok(Vec::new());
        };
        let status = to_json(&MediaStatus::NotDownloaded)?;
        self.with_tx(|tx| {
            let affected: Vec<(ChatId, MessageId)> = {
                let mut stmt = tx.prepare_cached(
                    "SELECT chat_id, id FROM messages WHERE media_local_path = ?1",
                )?;
                let mapped = stmt.query_map([text], |row| {
                    Ok((ChatId(row.get(0)?), MessageId(row.get(1)?)))
                })?;
                mapped.collect::<rusqlite::Result<_>>()?
            };
            if !affected.is_empty() {
                tx.execute(
                    "UPDATE messages
                     SET media_local_path = NULL, media_status_json = ?2
                     WHERE media_local_path = ?1",
                    params![text, status],
                )?;
            }
            Ok(affected)
        })
    }

    pub fn set_media_sha256(&self, chat: &ChatId, id: &MessageId, sha256: &[u8]) -> Result<bool> {
        let changed = self.conn().execute(
            "UPDATE messages SET media_sha256 = ?3 WHERE chat_id = ?1 AND id = ?2 AND view_once = 0",
            params![chat.0, id.0, sha256],
        )?;
        Ok(changed > 0)
    }

    pub fn set_media_sha256_batch(&self, entries: &[(ChatId, MessageId, Vec<u8>)]) -> Result<usize> {
        if entries.is_empty() {
            return Ok(0);
        }
        self.with_tx(|tx| {
            let mut updated = 0usize;
            let mut stmt = tx.prepare_cached(
                "UPDATE messages SET media_sha256 = ?3 WHERE chat_id = ?1 AND id = ?2 AND view_once = 0",
            )?;
            for (chat, id, sha256) in entries {
                updated += stmt.execute(params![chat.0, id.0, sha256])?;
            }
            Ok(updated)
        })
    }

    pub fn find_media_by_sha256(
        &self,
        sha256: &[u8],
        exclude_chat: &ChatId,
        exclude_id: &MessageId,
        limit: usize,
    ) -> Result<Vec<MediaShaSibling>> {
        if limit == 0 {
            return Ok(Vec::new());
        }
        let now = self.query_now();
        let not_expired = super::expiry::not_expired_sql("", now);
        let sql = format!(
            "SELECT chat_id, id, media_local_path, raw_proto, timestamp FROM messages
             WHERE media_sha256 = ?1
               AND NOT (chat_id = ?2 AND id = ?3)
               AND view_once = 0
               AND deleted = 0
               AND ({not_expired})
               AND (media_local_path IS NOT NULL OR raw_proto IS NOT NULL)
               AND (chat_id = ?2 OR NOT EXISTS (
                   SELECT 1 FROM chats c WHERE c.id = messages.chat_id AND c.is_locked = 1
               ))
             ORDER BY (media_local_path IS NOT NULL) DESC, timestamp DESC, seq DESC, id DESC
             LIMIT ?4"
        );
        let conn = self.read_conn();
        let mut stmt = conn.prepare_cached(&sql)?;
        let rows = stmt.query_map(
            params![sha256, exclude_chat.0, exclude_id.0, sql_limit(limit)],
            |row| {
                let path: Option<String> = row.get(2)?;
                Ok(MediaShaSibling {
                    chat_id: ChatId(row.get(0)?),
                    message_id: MessageId(row.get(1)?),
                    local_path: path.map(PathBuf::from),
                    raw_proto: row.get(3)?,
                    timestamp: row.get(4)?,
                })
            },
        )?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn list_unindexed_media_raw(&self, limit: usize) -> Result<Vec<(ChatId, MessageId, Vec<u8>)>> {
        if limit == 0 {
            return Ok(Vec::new());
        }
        let conn = self.read_conn();
        let mut stmt = conn.prepare_cached(
            "SELECT chat_id, id, raw_proto FROM messages
             WHERE raw_proto IS NOT NULL
               AND media_status_json IS NOT NULL
               AND media_sha256 IS NULL
               AND view_once = 0
             ORDER BY timestamp DESC, seq DESC, id DESC
             LIMIT ?1",
        )?;
        let rows = stmt.query_map([sql_limit(limit)], |row| {
            Ok((
                ChatId(row.get(0)?),
                MessageId(row.get(1)?),
                row.get::<_, Vec<u8>>(2)?,
            ))
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn list_unindexed_media_raw_after(
        &self,
        after_row_id: i64,
        limit: usize,
    ) -> Result<Vec<UnindexedMediaRawRow>> {
        if limit == 0 {
            return Ok(Vec::new());
        }
        let conn = self.read_conn();
        let mut stmt = conn.prepare_cached(
            "SELECT row_id, chat_id, id, raw_proto FROM messages
             WHERE row_id > ?1
               AND raw_proto IS NOT NULL
               AND media_status_json IS NOT NULL
               AND media_sha256 IS NULL
               AND view_once = 0
             ORDER BY row_id ASC
             LIMIT ?2",
        )?;
        let rows = stmt.query_map(params![after_row_id, sql_limit(limit)], |row| {
            Ok((
                row.get(0)?,
                ChatId(row.get(1)?),
                MessageId(row.get(2)?),
                row.get::<_, Vec<u8>>(3)?,
            ))
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn irreplaceable_media_paths(&self) -> Result<Vec<PathBuf>> {
        let conn = self.read_conn();
        let mut out = Vec::new();
        {
            let mut stmt = conn.prepare_cached(
                "SELECT media_local_path FROM messages
                 WHERE media_local_path IS NOT NULL
                   AND (raw_proto IS NULL OR (outgoing = 1 AND receipt IN ('\"Pending\"', '\"Failed\"')))",
            )?;
            let rows = stmt.query_map([], |row| row.get::<_, String>(0))?;
            for row in rows {
                out.push(PathBuf::from(row?));
            }
        }
        {
            let mut stmt = conn.prepare_cached(
                "SELECT media_thumbnail_path FROM messages
                 WHERE media_thumbnail_path IS NOT NULL",
            )?;
            let rows = stmt.query_map([], |row| row.get::<_, String>(0))?;
            for row in rows {
                out.push(PathBuf::from(row?));
            }
        }
        {
            let mut stmt = conn.prepare_cached(
                "SELECT json_extract(content_json, '$.Image.media.thumbnail_path') FROM status_items
                 WHERE json_extract(content_json, '$.Image.media.thumbnail_path') IS NOT NULL
                 UNION ALL
                 SELECT json_extract(content_json, '$.Video.media.thumbnail_path') FROM status_items
                 WHERE json_extract(content_json, '$.Video.media.thumbnail_path') IS NOT NULL",
            )?;
            let rows = stmt.query_map([], |row| row.get::<_, String>(0))?;
            for row in rows {
                out.push(PathBuf::from(row?));
            }
        }
        {
            let mut stmt = conn.prepare_cached(
                "SELECT json_extract(link_preview_json, '$.thumbnail_path') FROM messages
                 WHERE link_preview_json IS NOT NULL
                   AND json_extract(link_preview_json, '$.thumbnail_path') IS NOT NULL",
            )?;
            let rows = stmt.query_map([], |row| row.get::<_, String>(0))?;
            for row in rows {
                out.push(PathBuf::from(row?));
            }
        }
        {
            let mut stmt = conn.prepare_cached(
                "SELECT json_extract(kind_json, '$.Order.thumbnail_path') FROM messages
                 WHERE kind_json LIKE '{\"Order\"%'
                   AND json_extract(kind_json, '$.Order.thumbnail_path') IS NOT NULL",
            )?;
            let rows = stmt.query_map([], |row| row.get::<_, String>(0))?;
            for row in rows {
                out.push(PathBuf::from(row?));
            }
        }
        {
            let mut stmt = conn.prepare_cached(
                "SELECT kind_json, media_local_path FROM messages
                 WHERE media_local_path IS NOT NULL AND kind_json LIKE '{\"Sticker\"%'",
            )?;
            let rows = stmt.query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })?;
            for row in rows {
                let (kind_json, local_path) = row?;
                if let Some(sound) = super::pending_files::sticker_sound_path(&kind_json, &local_path) {
                    out.push(sound);
                }
            }
        }
        out.sort();
        out.dedup();
        Ok(out)
    }
}

pub(super) fn message_in_gallery(message: &MessageItem) -> bool {
    if message.deleted || message.view_once {
        return false;
    }
    matches!(
        message.kind,
        MessageKind::Image { .. } | MessageKind::Video { .. } | MessageKind::Document { .. }
    ) || message.link_preview.is_some()
        || !message_urls(message).is_empty()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::sqlite::test_support::*;
    #[test]
    fn media_paths_survive_replacement_and_update() {
        let store = store();
        let original = image("1", "cat");
        store.upsert_message(&original).unwrap();
        let (local, thumb) = (Path::new("/m/f.jpg"), Path::new("/m/t.jpg"));
        assert!(
            store
                .update_media(&c(), &m("1"), &MediaStatus::Ready, Some(local), Some(thumb))
                .unwrap()
        );
        store
            .upsert_messages(std::slice::from_ref(&original))
            .unwrap();

        let media = |store: &SqliteChatStore| {
            let item = store.get_message(&c(), &m("1")).unwrap().unwrap();
            item.kind.media().unwrap().clone()
        };
        let saved = media(&store);
        assert_eq!(saved.local_path, Some(PathBuf::from(local)));
        assert_eq!(saved.thumbnail_path, Some(PathBuf::from(thumb)));
        assert_eq!(saved.status, MediaStatus::Ready);

        let failed = MediaStatus::Failed("nope".into());
        store
            .update_media(&c(), &m("1"), &failed, None, None)
            .unwrap();
        assert_eq!(media(&store).status, failed);
        assert_eq!(media(&store).local_path, Some(PathBuf::from(local)));

        let mut replaced = original;
        replaced.kind.media_mut().unwrap().local_path = Some("/m/new.jpg".into());
        store.upsert_message(&replaced).unwrap();
        assert_eq!(media(&store).local_path, Some("/m/new.jpg".into()));
        assert!(
            !store
                .update_media(&c(), &m("none"), &MediaStatus::Ready, None, None)
                .unwrap()
        );
    }

    #[test]
    fn media_sha256_index_set_batch_find_and_cursor_pagination() {
        let store = store();
        store.upsert_chat(&chat("c", 100)).unwrap();
        let digest_a = vec![0xAA; 32];
        let digest_b = vec![0xBB; 32];
        let media = |id: &str, ts: i64| {
            let mut item = image(id, id);
            item.timestamp = ts;
            item
        };
        let mut text_raw = text("text-raw", 36, "hi");
        text_raw.chat_id = c();
        store
            .upsert_messages(&[
                media("unindexed-a", 30),
                media("unindexed-b", 32),
                media("unindexed-c", 34),
                text_raw,
                media("self", 100),
                media("local-old", 5),
                media("local-new", 8),
                media("raw-new", 50),
                media("raw-old", 20),
                media("empty", 60),
                media("other-1", 40),
                media("other-2", 45),
            ])
            .unwrap();
        for id in [
            "unindexed-a",
            "unindexed-b",
            "unindexed-c",
            "text-raw",
            "other-1",
            "other-2",
        ] {
            store.set_raw_message(&c(), &m(id), id.as_bytes()).unwrap();
        }
        store
            .update_media(
                &c(),
                &m("self"),
                &MediaStatus::Ready,
                Some(Path::new("/m/self.jpg")),
                None,
            )
            .unwrap();
        store
            .update_media(
                &c(),
                &m("local-old"),
                &MediaStatus::Ready,
                Some(Path::new("/m/old.jpg")),
                None,
            )
            .unwrap();
        store
            .update_media(
                &c(),
                &m("local-new"),
                &MediaStatus::Ready,
                Some(Path::new("/m/new.jpg")),
                None,
            )
            .unwrap();
        store
            .set_raw_message(&c(), &m("raw-new"), b"raw-new")
            .unwrap();
        store
            .set_raw_message(&c(), &m("raw-old"), b"raw-old")
            .unwrap();
        for id in [
            "self",
            "local-old",
            "local-new",
            "raw-new",
            "raw-old",
            "empty",
        ] {
            assert!(store.set_media_sha256(&c(), &m(id), &digest_a).unwrap());
        }
        assert!(
            !store
                .set_media_sha256(&c(), &m("missing"), &digest_a)
                .unwrap()
        );
        let batch_updated = store
            .set_media_sha256_batch(&[
                (c(), m("other-1"), digest_b.clone()),
                (c(), m("other-2"), digest_b.clone()),
                (c(), m("missing"), digest_b.clone()),
            ])
            .unwrap();
        assert_eq!(batch_updated, 2);

        let siblings = store
            .find_media_by_sha256(&digest_a, &c(), &m("self"), 10)
            .unwrap();
        let ids: Vec<&str> = siblings.iter().map(|s| s.message_id.as_str()).collect();
        assert_eq!(ids, ["local-new", "local-old", "raw-new", "raw-old"]);
        assert!(siblings[0].local_path.is_some());
        assert_eq!(siblings[2].raw_proto.as_deref(), Some(&b"raw-new"[..]));
        let limited = store
            .find_media_by_sha256(&digest_a, &c(), &m("self"), 2)
            .unwrap();
        assert_eq!(limited.len(), 2);
        assert_eq!(limited[0].message_id, m("local-new"));
        let other = store
            .find_media_by_sha256(&digest_b, &c(), &m("self"), 10)
            .unwrap();
        assert_eq!(other.len(), 2);

        let mut after = 0i64;
        let mut seen = Vec::new();
        loop {
            let page = store.list_unindexed_media_raw_after(after, 2).unwrap();
            if page.is_empty() {
                break;
            }
            for (row_id, _, message_id, raw) in page {
                assert!(row_id > after);
                after = row_id;
                seen.push((message_id.as_str().to_owned(), raw));
            }
        }
        let seen_ids: Vec<&str> = seen.iter().map(|(id, _)| id.as_str()).collect();
        assert_eq!(seen_ids, ["unindexed-a", "unindexed-b", "unindexed-c"]);
        assert_eq!(seen[0].1, b"unindexed-a");
        let unindexed = store.list_unindexed_media_raw(2).unwrap();
        let unindexed_ids: Vec<&str> = unindexed.iter().map(|(_, id, _)| id.as_str()).collect();
        assert_eq!(unindexed_ids, ["unindexed-c", "unindexed-b"]);
    }

    #[test]
    fn irreplaceable_media_protects_unsent_outgoing_thumbs_link_thumbs_and_sticker_sounds() {
        use crate::domain::*;
        let store = store();
        let mut pending_out = image("out-pending", "mine");
        pending_out.outgoing = true;
        pending_out.receipt = ReceiptState::Pending;
        pending_out.kind.media_mut().unwrap().local_path = Some("/m/out-pending.jpg".into());
        pending_out.kind.media_mut().unwrap().thumbnail_path = Some("/m/out.thumb.jpg".into());
        let mut failed_out = image("out-failed", "failed");
        failed_out.outgoing = true;
        failed_out.receipt = ReceiptState::Failed;
        failed_out.kind.media_mut().unwrap().local_path = Some("/m/out-failed.jpg".into());
        let mut sent_out = image("out-sent", "sent");
        sent_out.outgoing = true;
        sent_out.receipt = ReceiptState::Sent;
        sent_out.kind.media_mut().unwrap().local_path = Some("/m/out-sent.jpg".into());
        let mut in_raw = image("in-raw", "theirs");
        in_raw.outgoing = false;
        in_raw.kind.media_mut().unwrap().local_path = Some("/m/in-raw.jpg".into());
        let mut status = status_item(
            "st-thumb",
            "15550001111@s.whatsapp.net",
            10,
            StatusContent::Image {
                media: MediaMeta {
                    thumbnail_path: Some("/m/status.thumb.jpg".into()),
                    ..Default::default()
                },
                caption: None,
            },
        );
        status.outgoing = true;
        let mut link_msg = text("lnk", 2, "https://example.com");
        link_msg.link_preview = Some(LinkPreview {
            url: "https://example.com".into(),
            title: None,
            description: None,
            canonical_url: None,
            thumbnail_path: Some("/m/preview.link.jpg".into()),
        });
        let stk = message(
            "stk",
            3,
            MessageKind::Sticker {
                media: MediaMeta {
                    local_path: Some("/m/s.webp".into()),
                    status: MediaStatus::Ready,
                    ..Default::default()
                },
                sound: Some(StickerSound {
                    mime_type: "audio/ogg".into(),
                    duration_secs: None,
                }),
            },
        );
        let order = message(
            "ord",
            4,
            MessageKind::Order(OrderCard {
                order_id: "o1".into(),
                thumbnail_path: Some("/m/order.thumb.jpg".into()),
                ..Default::default()
            }),
        );
        store
            .upsert_messages(&[pending_out, failed_out, sent_out, in_raw, link_msg, stk, order])
            .unwrap();
        store.upsert_status(&status, None).unwrap();
        for id in ["out-pending", "out-failed", "out-sent", "in-raw"] {
            store.set_raw_message(&c(), &m(id), b"raw").unwrap();
        }
        let protected = store.irreplaceable_media_paths().unwrap();
        assert!(protected.contains(&PathBuf::from("/m/out-pending.jpg")));
        assert!(protected.contains(&PathBuf::from("/m/out-failed.jpg")));
        assert!(!protected.contains(&PathBuf::from("/m/out-sent.jpg")));
        assert!(protected.contains(&PathBuf::from("/m/out.thumb.jpg")));
        assert!(protected.contains(&PathBuf::from("/m/status.thumb.jpg")));
        assert!(protected.contains(&PathBuf::from("/m/preview.link.jpg")));
        assert!(protected.contains(&PathBuf::from("/m/s.sound.ogg")));
        assert!(protected.contains(&PathBuf::from("/m/order.thumb.jpg")));
        assert!(!protected.contains(&PathBuf::from("/m/in-raw.jpg")));

        assert!(store.delete_message(&c(), &m("ord")).unwrap().0);
        let queued: Vec<PathBuf> = store
            .pending_file_deletes()
            .unwrap()
            .into_iter()
            .map(|p| p.path)
            .collect();
        assert!(queued.contains(&PathBuf::from("/m/order.thumb.jpg")));

        let cleared = store
            .clear_media_path_returning(Path::new("/m/in-raw.jpg"))
            .unwrap();
        assert_eq!(cleared, vec![(c(), m("in-raw"))]);
        assert_eq!(
            store
                .get_message(&c(), &m("in-raw"))
                .unwrap()
                .unwrap()
                .kind
                .media()
                .unwrap()
                .status,
            MediaStatus::NotDownloaded
        );
    }
}
