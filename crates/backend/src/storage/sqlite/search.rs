use super::SqliteChatStore;
use rusqlite::{Row, params};

use super::expiry::not_expired_sql;
use super::message_query::query_messages;
use super::schema::{MARK_END, MARK_START, MESSAGE_COLUMNS};
use super::sql::{from_json_opt, query_rows, sql_limit};
use crate::domain::{
    ChatId, LinkPreview, MessageId, MessageItem, MessageKind, SearchHit, SearchMediaFilter,
};
use crate::storage::{Result, fts5_query};

impl SqliteChatStore {
    pub fn search_messages(&self, query: &str, chat: Option<&ChatId>, limit: usize) -> Result<Vec<SearchHit>> {
        let Some(expression) = fts5_query(&query.replace('\0', " ")) else {
            return Ok(Vec::new());
        };
        let filter = not_expired_sql("m.", self.query_now());
        let sql = format!(
            "SELECT m.chat_id, COALESCE(c.title, m.chat_id), m.id, m.sender_name, m.timestamp,
                    snippet(messages_fts, 2, char(1), char(2), '…', 12)
             FROM messages_fts
             JOIN messages m ON m.row_id = messages_fts.rowid
             LEFT JOIN chats c ON c.id = m.chat_id
             WHERE messages_fts MATCH ?1 AND (?2 IS NULL OR m.chat_id = ?2)
               AND (?2 IS NOT NULL OR COALESCE(c.is_locked, 0) = 0)
               AND m.view_once = 0 AND {filter}
             ORDER BY m.timestamp DESC, m.seq DESC, m.id DESC
             LIMIT ?3"
        );
        query_rows(
            &self.read_conn(),
            &sql,
            params![expression, chat.map(ChatId::as_str), sql_limit(limit)],
            search_hit_from_row,
        )
    }

    pub fn search_messages_filtered(
        &self,
        query: &str,
        chat: Option<&ChatId>,
        filter: Option<SearchMediaFilter>,
        limit: usize,
    ) -> Result<Vec<SearchHit>> {
        if limit == 0 {
            return Ok(Vec::new());
        }
        let Some(filter) = filter else {
            return self.search_messages(query, chat, limit);
        };
        let conn = self.read_conn();
        let trimmed = query.trim();
        let predicate = media_filter_sql(filter);
        let expiry = not_expired_sql("m.", self.query_now());
    if trimmed.is_empty() {
        let mut hits = Vec::new();
        let sql = if chat.is_some() {
            format!(
                "SELECT m.chat_id, COALESCE(c.title, m.chat_id), m.id, m.sender_name, m.timestamp,
                        m.kind_json, m.link_preview_json
                 FROM messages m
                 LEFT JOIN chats c ON c.id = m.chat_id
                 WHERE m.chat_id = ?1 AND m.deleted = 0 AND m.view_once = 0 AND {predicate} AND {expiry}
                 ORDER BY m.timestamp DESC, m.seq DESC, m.id DESC"
            )
        } else {
            format!(
                "SELECT m.chat_id, COALESCE(c.title, m.chat_id), m.id, m.sender_name, m.timestamp,
                        m.kind_json, m.link_preview_json
                 FROM messages m
                 LEFT JOIN chats c ON c.id = m.chat_id
                 WHERE m.deleted = 0 AND m.view_once = 0 AND COALESCE(c.is_locked, 0) = 0
                   AND {predicate} AND {expiry}
                 ORDER BY m.timestamp DESC, m.seq DESC, m.id DESC"
            )
        };
        let mut stmt = conn.prepare_cached(&sql)?;
        let mut rows = if let Some(chat) = chat {
            stmt.query(params![chat.as_str()])?
        } else {
            stmt.query([])?
        };
        while let Some(row) = rows.next()? {
            let kind: MessageKind = serde_json::from_str(&row.get::<_, String>(5)?)?;
            let preview: Option<LinkPreview> = from_json_opt(row.get(6)?)?;
            if !filter.matches_kind(&kind, preview.as_ref(), false) {
                continue;
            }
            hits.push(SearchHit {
                chat_id: ChatId(row.get(0)?),
                chat_title: row.get(1)?,
                message_id: MessageId(row.get(2)?),
                sender_name: row.get(3)?,
                timestamp: row.get(4)?,
                snippet: plain_snippet(&kind),
                highlights: Vec::new(),
            });
            if hits.len() >= limit {
                break;
            }
        }
        return Ok(hits);
    }
    let Some(expression) = fts5_query(&trimmed.replace('\0', " ")) else {
        return Ok(Vec::new());
    };
    let mut hits = Vec::new();
    let sql = format!(
        "SELECT m.chat_id, COALESCE(c.title, m.chat_id), m.id, m.sender_name, m.timestamp,
                snippet(messages_fts, 2, char(1), char(2), '…', 12),
                m.kind_json, m.link_preview_json
         FROM messages_fts
         JOIN messages m ON m.row_id = messages_fts.rowid
         LEFT JOIN chats c ON c.id = m.chat_id
         WHERE messages_fts MATCH ?1 AND (?2 IS NULL OR m.chat_id = ?2)
           AND (?2 IS NOT NULL OR COALESCE(c.is_locked, 0) = 0) AND m.deleted = 0
           AND m.view_once = 0 AND {predicate} AND {expiry}
         ORDER BY m.timestamp DESC, m.seq DESC, m.id DESC"
    );
    let mut stmt = conn.prepare_cached(&sql)?;
    let mut rows = stmt.query(params![expression, chat.map(ChatId::as_str)])?;
    while let Some(row) = rows.next()? {
        let kind: MessageKind = serde_json::from_str(&row.get::<_, String>(6)?)?;
        let preview: Option<LinkPreview> = from_json_opt(row.get(7)?)?;
        if !filter.matches_kind(&kind, preview.as_ref(), false) {
            continue;
        }
        let (snippet, highlights) = split_highlights(&row.get::<_, String>(5)?);
        hits.push(SearchHit {
            chat_id: ChatId(row.get(0)?),
            chat_title: row.get(1)?,
            message_id: MessageId(row.get(2)?),
            sender_name: row.get(3)?,
            timestamp: row.get(4)?,
            snippet,
            highlights,
        });
        if hits.len() >= limit {
            break;
        }
    }
    Ok(hits)
}
}

fn media_filter_sql(filter: SearchMediaFilter) -> &'static str {
    match filter {
        SearchMediaFilter::Photos => "m.kind_json LIKE '{\"Image\"%'",
        SearchMediaFilter::Videos => {
            "m.kind_json LIKE '{\"Video\"%' AND m.kind_json NOT LIKE '%\"gif_playback\":true%'"
        }
        SearchMediaFilter::Gifs => {
            "((m.kind_json LIKE '{\"Video\"%' AND (m.kind_json LIKE '%\"gif_playback\":true%' OR m.kind_json LIKE '%\"mime_type\":\"image/gif\"%')) OR (m.kind_json LIKE '{\"Image\"%' AND m.kind_json LIKE '%\"mime_type\":\"image/gif\"%'))"
        }
        SearchMediaFilter::Audio => "m.kind_json LIKE '{\"Audio\"%'",
        SearchMediaFilter::Documents => "m.kind_json LIKE '{\"Document\"%'",
        SearchMediaFilter::Polls => "m.kind_json LIKE '{\"Poll\"%'",
        SearchMediaFilter::Links => "(m.link_preview_json IS NOT NULL OR m.kind_json LIKE '%.%')",
    }
}

impl SqliteChatStore {
    pub fn list_starred_messages(&self, chat: Option<&ChatId>, limit: usize) -> Result<Vec<MessageItem>> {
        if limit == 0 {
            return Ok(Vec::new());
        }
        let now = self.query_now();
        let filter = not_expired_sql("", now);
        let conn = self.read_conn();
        let mut messages = query_messages(
            &conn,
            &format!(
                "SELECT {MESSAGE_COLUMNS} FROM messages
                 WHERE starred = 1 AND deleted = 0 AND view_once = 0 AND (?1 IS NULL OR chat_id = ?1)
                   AND (?1 IS NOT NULL OR NOT EXISTS (
                       SELECT 1 FROM chats lc WHERE lc.id = messages.chat_id AND lc.is_locked = 1
                   )) AND {filter}
                 ORDER BY timestamp DESC, seq DESC, id DESC LIMIT ?2"
            ),
            params![chat.map(ChatId::as_str), sql_limit(limit)],
        )?;
        super::message_query::hide_expired_quotes(&conn, &mut messages, now)?;
        Ok(messages)
    }

    pub fn list_labeled_messages(&self, label_id: &str, limit: usize) -> Result<Vec<MessageItem>> {
        if limit == 0 {
            return Ok(Vec::new());
        }
        let now = self.query_now();
        let filter = not_expired_sql("", now);
        let conn = self.read_conn();
        let mut messages = query_messages(
            &conn,
            &format!(
                "SELECT {MESSAGE_COLUMNS} FROM messages
                 WHERE deleted = 0 AND view_once = 0 AND {filter}
                   AND NOT EXISTS (
                       SELECT 1 FROM chats lc WHERE lc.id = messages.chat_id AND lc.is_locked = 1
                   )
                   AND EXISTS (
                       SELECT 1 FROM message_labels
                       WHERE message_labels.chat_id = messages.chat_id
                         AND message_labels.message_id = messages.id
                         AND message_labels.label_id = ?1
                   )
                 ORDER BY timestamp DESC, seq DESC, id DESC LIMIT ?2"
            ),
            params![label_id, sql_limit(limit)],
        )?;
        super::message_query::hide_expired_quotes(&conn, &mut messages, now)?;
        Ok(messages)
    }
}

pub(super) fn plain_snippet(kind: &MessageKind) -> String {
    let raw = kind.searchable_text().unwrap_or_else(|| kind.preview());
    let collapsed = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.chars().count() > 160 {
        let mut out: String = collapsed.chars().take(159).collect();
        out.push('…');
        out
    } else {
        collapsed
    }
}

pub(super) fn search_hit_from_row(row: &Row<'_>) -> Result<SearchHit> {
    let (snippet, highlights) = split_highlights(&row.get::<_, String>(5)?);
    Ok(SearchHit {
        chat_id: ChatId(row.get(0)?),
        chat_title: row.get(1)?,
        message_id: MessageId(row.get(2)?),
        sender_name: row.get(3)?,
        timestamp: row.get(4)?,
        snippet,
        highlights,
    })
}

pub(super) fn split_highlights(marked: &str) -> (String, Vec<(usize, usize)>) {
    let mut snippet = String::with_capacity(marked.len());
    let mut highlights = Vec::new();
    let mut start = None;
    for c in marked.chars() {
        match c {
            MARK_START => start = Some(snippet.len()),
            MARK_END => {
                if let Some(start) = start.take() {
                    highlights.push((start, snippet.len()));
                }
            }
            '\n' | '\r' => snippet.push(' '),
            _ => snippet.push(c),
        }
    }
    (snippet, highlights)
}

#[cfg(test)]
mod tests {
    use crate::domain::*;
    use crate::storage::sqlite::test_support::*;
    #[test]
    fn search_ranges_filters_and_special_characters() {
        let store = store();
        store.upsert_chat(&chat("c", 1)).unwrap();
        store
            .upsert_message(&text("1", 1, "Reunión mañana a las 5"))
            .unwrap();
        let mut other = text("2", 2, "say \"hi\" OR NEAR(bye) reunion");
        other.chat_id = ChatId::new("orphan");
        store.upsert_message(&other).unwrap();
        store
            .upsert_message(&message(
                "3",
                3,
                MessageKind::Document {
                    media: MediaMeta::default(),
                    file_name: "report.pdf".into(),
                    caption: Some("quarterly\u{1}numbers".into()),
                },
            ))
            .unwrap();

        let found = store.search_messages("reunion", None, 10).unwrap();
        assert_eq!(found.len(), 2);
        assert_eq!(found[0].chat_title, "orphan");
        assert_eq!(found[1].chat_title, "Title c");
        assert_eq!(found[1].sender_name, "Ana");
        let (start, end) = found[1].highlights[0];
        assert_eq!(&found[1].snippet[start..end], "Reunión");

        assert_eq!(
            store
                .search_messages("reunion", Some(&c()), 10)
                .unwrap()
                .len(),
            1
        );
        assert_eq!(store.search_messages("reunion", None, 1).unwrap().len(), 1);

        let doc = &store.search_messages("report quarterly", None, 10).unwrap()[0];
        assert_eq!(doc.snippet, "report.pdf quarterly numbers");
        let matched: Vec<_> = doc
            .highlights
            .iter()
            .map(|&(s, e)| &doc.snippet[s..e])
            .collect();
        assert_eq!(matched, ["report", "quarterly"]);

        for query in [
            "\"hi\"",
            "OR",
            "NEAR(bye)",
            "\"",
            "*",
            "-",
            "a:b",
            "(",
            "^",
            "x\0y",
            "  ",
            "",
        ] {
            store.search_messages(query, None, 10).unwrap();
        }
        assert_eq!(hits(&store, "NEAR(bye)"), ["2"]);
        assert_eq!(hits(&store, "\"hi\" OR"), ["2"]);
    }
    #[test]
    fn list_labeled_messages_returns_messages_carrying_the_label_newest_first() {
        let store = store();
        for (id, caption, label) in [
            ("old", "old", "work"),
            ("new", "new", "work"),
            ("other", "other", "family"),
            ("none", "none", ""),
        ] {
            let mut item = text(id, if id == "new" { 300 } else { 100 }, caption);
            item.chat_id = ChatId::new("a");
            store.upsert_message(&item).unwrap();
            if !label.is_empty() {
                store
                    .set_message_label(&ChatId::new("a"), &MessageId::new(id), label, true)
                    .unwrap();
            }
        }
        let mut deleted = text("deleted", 400, "deleted");
        deleted.chat_id = ChatId::new("a");
        store.upsert_message(&deleted).unwrap();
        store
            .set_message_label(&ChatId::new("a"), &MessageId::new("deleted"), "work", true)
            .unwrap();
        store.mark_deleted(&ChatId::new("a"), &MessageId::new("deleted")).unwrap();
        let mut expired = text("expired", 500, "expired");
        expired.chat_id = ChatId::new("a");
        expired.ephemeral_expiration = 100;
        store.upsert_message(&expired).unwrap();
        store
            .set_message_label(&ChatId::new("a"), &MessageId::new("expired"), "work", true)
            .unwrap();
        let found = store.list_labeled_messages("work", 10).unwrap();
        assert_eq!(
            found.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(),
            vec!["new", "old"]
        );
        assert!(found.iter().all(|m| m.label_ids == vec!["work".to_owned()]));
        assert!(store.list_labeled_messages("work", 0).unwrap().is_empty());
        assert_eq!(store.list_labeled_messages("family", 10).unwrap().len(), 1);
    }

    #[test]
    fn list_starred_messages_filters_chat_deleted_and_limits_newest_first() {
        let store = store();
        let mut a_old = text("a-old", 100, "old star");
        a_old.chat_id = ChatId::new("a");
        a_old.starred = true;
        let mut a_new = text("a-new", 300, "new star");
        a_new.chat_id = ChatId::new("a");
        a_new.starred = true;
        let mut b_star = text("b-star", 200, "b star");
        b_star.chat_id = ChatId::new("b");
        b_star.starred = true;
        let mut plain = text("a-plain", 400, "not starred");
        plain.chat_id = ChatId::new("a");
        let mut deleted = text("a-deleted", 500, "deleted star");
        deleted.chat_id = ChatId::new("a");
        deleted.starred = true;
        deleted.deleted = true;
        let mut reacted = text("a-reacted", 250, "reacted star");
        reacted.chat_id = ChatId::new("a");
        reacted.starred = true;
        reacted.reactions = vec![reaction("u", "👍")];
        store
            .upsert_messages(&[a_old, a_new.clone(), b_star, plain, deleted, reacted])
            .unwrap();

        let all_ids: Vec<String> = store
            .list_starred_messages(None, 10)
            .unwrap()
            .into_iter()
            .map(|m| m.id.0)
            .collect();
        assert_eq!(all_ids, ["a-new", "a-reacted", "b-star", "a-old"]);
        let limited = store.list_starred_messages(None, 2).unwrap();
        assert_eq!(ids(&limited), ["a-new", "a-reacted"]);
        assert_eq!(limited[1].reactions.len(), 1);

        let a = ChatId::new("a");
        assert_eq!(
            ids(&store.list_starred_messages(Some(&a), 10).unwrap()),
            ["a-new", "a-reacted", "a-old"]
        );
        assert!(store.list_starred_messages(None, 0).unwrap().is_empty());
        assert!(
            store
                .list_starred_messages(Some(&ChatId::new("missing")), 10)
                .unwrap()
                .is_empty()
        );
    }
    #[test]
    fn filtered_search_combines_query_and_media_types_without_query() {
        let store = store();
        let mut photo = text("photo", 100, "beach day");
        photo.kind = MessageKind::Image {
            media: MediaMeta::default(),
            caption: Some("beach day".into()),
        };
        let mut video = text("video", 200, "surf clip");
        video.kind = MessageKind::Video {
            media: MediaMeta::default(),
            caption: Some("surf clip".into()),
            duration_secs: Some(2),
            gif_playback: false,
            ptv: false,
        };
        let gif = MessageKind::Video {
            media: MediaMeta {
                mime_type: "image/gif".into(),
                ..MediaMeta::default()
            },
            caption: Some("party gif".into()),
            duration_secs: None,
            gif_playback: true,
            ptv: false,
        };
        let mut gif_msg = text("gif", 250, "party");
        gif_msg.kind = gif;
        let mut audio = text("audio", 300, "");
        audio.kind = MessageKind::Audio {
            media: MediaMeta::default(),
            duration_secs: Some(5),
            ptt: true,
            waveform: Vec::new(),
        };
        let mut doc = text("doc", 400, "quarterly report");
        doc.kind = MessageKind::Document {
            media: MediaMeta::default(),
            file_name: "quarterly-report.pdf".into(),
            caption: Some("quarterly report".into()),
        };
        let link = text("link", 500, "quarterly https://example.com/q");
        let poll = text("poll", 600, "quarterly poll");
        let mut poll_msg = poll;
        poll_msg.kind = MessageKind::Poll {
            question: "quarterly poll".into(),
            options: Vec::new(),
            selectable_count: 1,
            is_quiz: false,
            correct_option: None,
            votes: Vec::new(),
        };
        let mut deleted = text("deleted", 700, "quarterly https://example.com/deleted");
        deleted.deleted = true;
        store.upsert_chat(&chat("other", 300)).unwrap();
        store
            .upsert_messages(&[photo, video, gif_msg, audio, doc, link, poll_msg, deleted])
            .unwrap();

        let ids_of = |hits: Vec<SearchHit>| {
            hits.into_iter()
                .map(|hit| hit.message_id.0)
                .collect::<Vec<_>>()
        };
        assert_eq!(
            ids_of(
                store
                    .search_messages_filtered("", Some(&c()), Some(SearchMediaFilter::Photos), 10)
                    .unwrap()
            ),
            ["photo"]
        );
        assert_eq!(
            ids_of(
                store
                    .search_messages_filtered("", None, Some(SearchMediaFilter::Gifs), 10)
                    .unwrap()
            ),
            ["gif"]
        );
        assert_eq!(
            ids_of(
                store
                    .search_messages_filtered("", None, Some(SearchMediaFilter::Audio), 10)
                    .unwrap()
            ),
            ["audio"]
        );
        assert_eq!(
            ids_of(
                store
                    .search_messages_filtered("", None, Some(SearchMediaFilter::Links), 10)
                    .unwrap()
            ),
            ["link"]
        );
        assert_eq!(
            ids_of(
                store
                    .search_messages_filtered("", None, Some(SearchMediaFilter::Polls), 10)
                    .unwrap()
            ),
            ["poll"]
        );
        assert_eq!(
            ids_of(
                store
                    .search_messages_filtered(
                        "quarterly",
                        None,
                        Some(SearchMediaFilter::Documents),
                        10,
                    )
                    .unwrap()
            ),
            ["doc"]
        );
        assert_eq!(
            ids_of(
                store
                    .search_messages_filtered(
                        "quarterly",
                        None,
                        Some(SearchMediaFilter::Links),
                        10,
                    )
                    .unwrap()
            ),
            ["link"]
        );
        assert!(
            store
                .search_messages_filtered("quarterly", None, Some(SearchMediaFilter::Photos), 10,)
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            ids_of(
                store
                    .search_messages_filtered("quarterly", None, None, 10)
                    .unwrap()
            ),
            ["poll", "link", "doc"]
        );
        let limited = store
            .search_messages_filtered("", None, Some(SearchMediaFilter::Photos), 0)
            .unwrap();
        assert!(limited.is_empty());
    }
    #[test]
    fn filtered_search_preserves_gif_mime_and_bare_domain_link_matches() {
        let store = store();
        let mut image_gif = text("img-gif", 100, "");
        image_gif.kind = MessageKind::Image {
            media: MediaMeta {
                mime_type: "image/gif".into(),
                ..MediaMeta::default()
            },
            caption: None,
        };
        let mut video_gif_mime = text("vid-gif", 200, "");
        video_gif_mime.kind = MessageKind::Video {
            media: MediaMeta {
                mime_type: "image/gif".into(),
                ..MediaMeta::default()
            },
            caption: None,
            duration_secs: None,
            gif_playback: false,
            ptv: false,
        };
        let mut video_gif_playback = text("vid-play", 300, "");
        video_gif_playback.kind = MessageKind::Video {
            media: MediaMeta {
                mime_type: "video/mp4".into(),
                ..MediaMeta::default()
            },
            caption: None,
            duration_secs: None,
            gif_playback: true,
            ptv: false,
        };
        let mut photo = text("photo", 400, "");
        photo.kind = MessageKind::Image {
            media: MediaMeta {
                mime_type: "image/jpeg".into(),
                ..MediaMeta::default()
            },
            caption: None,
        };
        let mut video = text("video", 500, "");
        video.kind = MessageKind::Video {
            media: MediaMeta {
                mime_type: "video/mp4".into(),
                ..MediaMeta::default()
            },
            caption: None,
            duration_secs: None,
            gif_playback: false,
            ptv: false,
        };
        let domain = text("domain", 600, "look at github.com/org/repo");
        let mut preview = text("preview", 700, "no url in body");
        preview.link_preview = Some(LinkPreview {
            url: "https://example.com/news".into(),
            title: None,
            description: None,
            canonical_url: None,
            thumbnail_path: None,
        });
        store
            .upsert_messages(&[
                image_gif,
                video_gif_mime,
                video_gif_playback,
                photo,
                video,
                domain,
                preview,
            ])
            .unwrap();
        let ids_of = |filter: SearchMediaFilter| {
            store
                .search_messages_filtered("", None, Some(filter), 10)
                .unwrap()
                .into_iter()
                .map(|hit| hit.message_id.0)
                .collect::<Vec<_>>()
        };
        assert_eq!(
            ids_of(SearchMediaFilter::Gifs),
            ["vid-play", "vid-gif", "img-gif"]
        );
        assert_eq!(ids_of(SearchMediaFilter::Photos), ["photo"]);
        assert_eq!(ids_of(SearchMediaFilter::Videos), ["video"]);
        assert_eq!(ids_of(SearchMediaFilter::Links), ["preview", "domain"]);
    }

    #[test]
    fn locked_chats_are_hidden_from_global_search_starred_and_labeled_queries() {
        let store = store();
        let locked = ChatId::new("locked");
        let open = ChatId::new("open");
        let mut locked_chat = chat("locked", 20);
        locked_chat.locked = true;
        store.upsert_chat(&locked_chat).unwrap();
        store.upsert_chat(&chat("open", 10)).unwrap();

        let mut secret = text("s1", 20, "secretword");
        secret.chat_id = locked.clone();
        secret.starred = true;
        let mut secret_img = image("s2", "secretword photo");
        secret_img.chat_id = locked.clone();
        secret_img.timestamp = 25;

        let mut public = text("p1", 10, "secretword");
        public.chat_id = open.clone();
        public.starred = true;
        let mut public_img = image("p2", "secretword photo");
        public_img.chat_id = open.clone();
        public_img.timestamp = 15;

        store
            .upsert_messages(&[secret, secret_img, public, public_img])
            .unwrap();
        store
            .set_message_label(&locked, &m("s1"), "vip", true)
            .unwrap();
        store
            .set_message_label(&open, &m("p1"), "vip", true)
            .unwrap();

        assert_eq!(hits(&store, "secretword"), ["p2", "p1"]);
        assert_eq!(
            store
                .search_messages("secretword", Some(&locked), 10)
                .unwrap()
                .len(),
            2
        );
        assert_eq!(
            store
                .search_messages_filtered("", None, Some(SearchMediaFilter::Photos), 10)
                .unwrap()
                .into_iter()
                .map(|h| h.message_id.0)
                .collect::<Vec<_>>(),
            ["p2"]
        );
        assert_eq!(
            store
                .search_messages_filtered("", Some(&locked), Some(SearchMediaFilter::Photos), 10)
                .unwrap()
                .into_iter()
                .map(|h| h.message_id.0)
                .collect::<Vec<_>>(),
            ["s2"]
        );
        assert_eq!(
            store
                .search_messages_filtered("secretword", None, Some(SearchMediaFilter::Photos), 10)
                .unwrap()
                .into_iter()
                .map(|h| h.message_id.0)
                .collect::<Vec<_>>(),
            ["p2"]
        );
        assert_eq!(
            store
                .search_messages_filtered(
                    "secretword",
                    Some(&locked),
                    Some(SearchMediaFilter::Photos),
                    10
                )
                .unwrap()
                .into_iter()
                .map(|h| h.message_id.0)
                .collect::<Vec<_>>(),
            ["s2"]
        );
        assert_eq!(ids(&store.list_starred_messages(None, 10).unwrap()), ["p1"]);
        assert_eq!(
            ids(&store.list_starred_messages(Some(&locked), 10).unwrap()),
            ["s1"]
        );
        assert_eq!(ids(&store.list_labeled_messages("vip", 10).unwrap()), ["p1"]);
    }

    #[test]
    fn view_once_messages_are_excluded_from_starred_and_labeled_queries() {
        let store = store();
        let open = ChatId::new("open");
        store.upsert_chat(&chat("open", 100)).unwrap();
        let mut vo = image("vo-star", "secret");
        vo.chat_id = open.clone();
        vo.view_once = true;
        vo.starred = true;
        let mut normal = image("ok-star", "public");
        normal.chat_id = open.clone();
        normal.starred = true;
        store.upsert_messages(&[vo, normal]).unwrap();
        store.set_message_label(&open, &m("vo-star"), "vip", true).unwrap();
        store.set_message_label(&open, &m("ok-star"), "vip", true).unwrap();
        assert_eq!(ids(&store.list_starred_messages(None, 10).unwrap()), ["ok-star"]);
        assert_eq!(ids(&store.list_starred_messages(Some(&open), 10).unwrap()), ["ok-star"]);
        assert_eq!(ids(&store.list_labeled_messages("vip", 10).unwrap()), ["ok-star"]);
    }
}
