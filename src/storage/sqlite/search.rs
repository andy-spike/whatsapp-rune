use super::SqliteChatStore;
use rusqlite::{Row, params};

use super::message_query::query_messages;
use super::schema::{MARK_END, MARK_START, MESSAGE_COLUMNS};
use super::sql::{from_json_opt, query_rows, sql_limit};
use crate::domain::{
    ChatId, LinkPreview, MessageId, MessageItem, MessageKind, SearchHit, SearchMediaFilter,
};
use crate::storage::{Result, fts5_query};

pub(super) fn search_messages(
    store: &SqliteChatStore,
    query: &str,
    chat: Option<&ChatId>,
    limit: usize,
) -> Result<Vec<SearchHit>> {
    let Some(expression) = fts5_query(&query.replace('\0', " ")) else {
        return Ok(Vec::new());
    };
    query_rows(&store.conn(),
        "SELECT m.chat_id, COALESCE(c.title, m.chat_id), m.id, m.sender_name, m.timestamp,
                snippet(messages_fts, 2, char(1), char(2), '…', 12)
         FROM messages_fts
         JOIN messages m ON m.row_id = messages_fts.rowid
         LEFT JOIN chats c ON c.id = m.chat_id
         WHERE messages_fts MATCH ?1 AND (?2 IS NULL OR m.chat_id = ?2)
         ORDER BY m.timestamp DESC, m.id DESC
         LIMIT ?3",
        params![expression, chat.map(ChatId::as_str), sql_limit(limit)],
        search_hit_from_row,
    )
}

pub(super) fn search_messages_filtered(
    store: &SqliteChatStore,
    query: &str,
    chat: Option<&ChatId>,
    filter: Option<SearchMediaFilter>,
    limit: usize,
) -> Result<Vec<SearchHit>> {
    if limit == 0 {
        return Ok(Vec::new());
    }
    let Some(filter) = filter else {
        return search_messages(store, query, chat, limit);
    };
    let conn = store.conn();
    let trimmed = query.trim();
    if trimmed.is_empty() {
        let mut hits = Vec::new();
        let mut stmt = conn.prepare_cached(
            "SELECT m.chat_id, COALESCE(c.title, m.chat_id), m.id, m.sender_name, m.timestamp,
                    m.kind_json, m.link_preview_json
             FROM messages m
             LEFT JOIN chats c ON c.id = m.chat_id
             WHERE m.deleted = 0 AND (?1 IS NULL OR m.chat_id = ?1)
             ORDER BY m.timestamp DESC, m.id DESC",
        )?;
        let mut rows = stmt.query(params![chat.map(ChatId::as_str)])?;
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
    let mut stmt = conn.prepare_cached(
        "SELECT m.chat_id, COALESCE(c.title, m.chat_id), m.id, m.sender_name, m.timestamp,
                snippet(messages_fts, 2, char(1), char(2), '…', 12),
                m.kind_json, m.link_preview_json
         FROM messages_fts
         JOIN messages m ON m.row_id = messages_fts.rowid
         LEFT JOIN chats c ON c.id = m.chat_id
         WHERE messages_fts MATCH ?1 AND (?2 IS NULL OR m.chat_id = ?2) AND m.deleted = 0
         ORDER BY m.timestamp DESC, m.id DESC",
    )?;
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

pub(super) fn list_starred_messages(
    store: &SqliteChatStore,
    chat: Option<&ChatId>,
    limit: usize,
) -> Result<Vec<MessageItem>> {
    if limit == 0 {
        return Ok(Vec::new());
    }
    query_messages(&store.conn(),
        &format!(
            "SELECT {MESSAGE_COLUMNS} FROM messages
             WHERE starred = 1 AND deleted = 0 AND (?1 IS NULL OR chat_id = ?1)
             ORDER BY timestamp DESC, id DESC LIMIT ?2"
        ),
        params![chat.map(ChatId::as_str), sql_limit(limit)],
    )
}

pub(super) fn plain_snippet(kind: &MessageKind) -> String {
    let raw = kind
        .searchable_text()
        .unwrap_or_else(|| kind.preview());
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
        };
        let gif = MessageKind::Video {
            media: MediaMeta {
                mime_type: "image/gif".into(),
                ..MediaMeta::default()
            },
            caption: Some("party gif".into()),
            duration_secs: None,
            gif_playback: true,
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
        let poll = text(
            "poll",
            600,
            "quarterly poll",
        );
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
        store
            .upsert_chat(&chat("other", 300))
            .unwrap();
        store
            .upsert_messages(&[
                photo, video, gif_msg, audio, doc, link, poll_msg, deleted,
            ])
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
                .search_messages_filtered(
                    "quarterly",
                    None,
                    Some(SearchMediaFilter::Photos),
                    10,
                )
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            ids_of(store.search_messages_filtered("quarterly", None, None, 10).unwrap()),
            ["poll", "link", "doc"]
        );
        let limited = store
            .search_messages_filtered("", None, Some(SearchMediaFilter::Photos), 0)
            .unwrap();
        assert!(limited.is_empty());
    }
}
