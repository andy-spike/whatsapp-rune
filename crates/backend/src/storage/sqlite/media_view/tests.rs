use std::time::{Duration, Instant};

use super::*;
use crate::domain::*;
use crate::storage::ChatStore;
use crate::storage::sqlite::SqliteChatStore;
use crate::storage::sqlite::schema::{CHAT_COLUMNS, MESSAGE_COLUMNS};
use crate::storage::sqlite::test_support::*;

fn media_message(
    chat: &str,
    id: &str,
    ts: i64,
    kind: MessageKind,
) -> MessageItem {
    let mut item = message(id, ts, kind);
    item.chat_id = ChatId::new(chat);
    item
}

fn image_with_size(id: &str, _ts: i64, size: u64) -> MessageKind {
    MessageKind::Image {
        media: MediaMeta {
            mime_type: "image/jpeg".into(),
            size_bytes: Some(size),
            ..MediaMeta::default()
        },
        caption: Some(id.into()),
    }
}

fn video_with_size(id: &str, ts: i64, size: u64) -> MessageKind {
    let _ = ts;
    MessageKind::Video {
        media: MediaMeta {
            mime_type: "video/mp4".into(),
            size_bytes: Some(size),
            ..MediaMeta::default()
        },
        caption: Some(id.into()),
        duration_secs: Some(4),
        gif_playback: false,
        ptv: false,
    }
}

fn doc_with_size(id: &str, ts: i64, size: u64) -> MessageKind {
    let _ = ts;
    MessageKind::Document {
        media: MediaMeta {
            mime_type: "application/pdf".into(),
            size_bytes: Some(size),
            ..MediaMeta::default()
        },
        file_name: format!("{id}.pdf"),
        caption: None,
    }
}

fn seed_media_store() -> SqliteChatStore {
    let store = store();
    let mut first = chat("c1", 100);
    first.locked = false;
    store.upsert_chat(&first).unwrap();
    let mut second = chat("c2", 200);
    second.locked = false;
    store.upsert_chat(&second).unwrap();
    let mut hidden = chat("locked", 300);
    hidden.locked = true;
    store.upsert_chat(&hidden).unwrap();

    let now = 500i64;
    let mut items = vec![
        media_message("c1", "img-old", 10, image_with_size("img-old", 10, 100)),
        media_message("c2", "img-new", 20, image_with_size("img-new", 20, 500)),
        media_message("c1", "video", 30, video_with_size("video", 30, 50)),
        media_message("c2", "doc", 40, doc_with_size("doc", 40, 300)),
        media_message(
            "c1",
            "link",
            50,
            MessageKind::Text("See https://example.com/news".into()),
        ),
        media_message("c1", "plain", 60, MessageKind::Text("hello".into())),
    ];
    let mut view_once = media_message("c1", "view-once", 70, image_with_size("vo", 70, 900));
    view_once.view_once = true;
    items.push(view_once);
    let mut deleted = media_message("c1", "deleted", 80, image_with_size("del", 80, 900));
    deleted.deleted = true;
    items.push(deleted);
    let mut expired = media_message("c2", "expired", 100, image_with_size("exp", 100, 900));
    expired.ephemeral_expiration = 100;
    items.push(expired);
    items.push(media_message(
        "locked",
        "locked-img",
        90,
        image_with_size("locked", 90, 900),
    ));
    store.upsert_messages(&items).unwrap();
    store.set_test_now(now);
    store
}

fn page_ids(page: &MediaViewPage) -> Vec<&str> {
    page.messages.iter().map(|m| m.id.as_str()).collect()
}

fn collect_all(
    store: &SqliteChatStore,
    filter: MediaViewFilter,
    sort: MediaViewSort,
    limit: usize,
) -> Vec<String> {
    let mut out = Vec::new();
    let mut cursor = None;
    loop {
        let page = store
            .list_global_media(filter, sort, cursor.as_ref(), limit)
            .unwrap();
        for message in &page.messages {
            out.push(message.id.0.clone());
        }
        if !page.has_more {
            break;
        }
        cursor = page.messages.last().map(|m| MediaViewCursor::for_message(m, sort));
        assert!(cursor.is_some());
    }
    out
}

#[test]
fn global_media_filters_sorts_pages_and_hides_hidden_items() {
    let store = seed_media_store();

    let all = store
        .list_global_media(MediaViewFilter::All, MediaViewSort::Newest, None, 20)
        .unwrap();
    assert_eq!(
        page_ids(&all),
        ["link", "doc", "video", "img-new", "img-old"]
    );
    assert!(!all.has_more);

    let photos = store
        .list_global_media(MediaViewFilter::Photos, MediaViewSort::Newest, None, 20)
        .unwrap();
    assert_eq!(page_ids(&photos), ["img-new", "img-old"]);
    let videos = store
        .list_global_media(MediaViewFilter::Videos, MediaViewSort::Newest, None, 20)
        .unwrap();
    assert_eq!(page_ids(&videos), ["video"]);
    let docs = store
        .list_global_media(MediaViewFilter::Documents, MediaViewSort::Newest, None, 20)
        .unwrap();
    assert_eq!(page_ids(&docs), ["doc"]);
    let links = store
        .list_global_media(MediaViewFilter::Links, MediaViewSort::Newest, None, 20)
        .unwrap();
    assert_eq!(page_ids(&links), ["link"]);

    let oldest = store
        .list_global_media(MediaViewFilter::All, MediaViewSort::Oldest, None, 20)
        .unwrap();
    assert_eq!(
        page_ids(&oldest),
        ["img-old", "img-new", "video", "doc", "link"]
    );
    let largest = store
        .list_global_media(MediaViewFilter::All, MediaViewSort::Largest, None, 20)
        .unwrap();
    assert_eq!(
        page_ids(&largest),
        ["img-new", "doc", "img-old", "video", "link"]
    );

    let paged_newest = store
        .list_global_media(MediaViewFilter::All, MediaViewSort::Newest, None, 2)
        .unwrap();
    assert_eq!(page_ids(&paged_newest), ["link", "doc"]);
    assert!(paged_newest.has_more);
    let cursor = MediaViewCursor::for_message(paged_newest.messages.last().unwrap(), MediaViewSort::Newest);
    let next = store
        .list_global_media(MediaViewFilter::All, MediaViewSort::Newest, Some(&cursor), 2)
        .unwrap();
    assert_eq!(page_ids(&next), ["video", "img-new"]);
    assert!(next.has_more);

    for filter in MediaViewFilter::ALL {
        for sort in MediaViewSort::ALL {
            let complete = store
                .list_global_media(filter, sort, None, 50)
                .unwrap();
            assert_eq!(
                collect_all(&store, filter, sort, 1),
                complete
                    .messages
                    .iter()
                    .map(|m| m.id.0.clone())
                    .collect::<Vec<_>>(),
                "pagination mismatch for {filter:?} {sort:?}"
            );
            assert_eq!(
                collect_all(&store, filter, sort, 2),
                complete
                    .messages
                    .iter()
                    .map(|m| m.id.0.clone())
                    .collect::<Vec<_>>(),
                "pagination mismatch for {filter:?} {sort:?}"
            );
        }
    }
}

#[test]
fn global_media_query_plans_search_indexes_without_table_scan() {
    let store = store();
    let conn = store.conn();
    let now = 1_000i64;
    let plan = |sql: &str| -> Vec<String> {
        let mut stmt = conn
            .prepare(&format!("EXPLAIN QUERY PLAN {sql}"))
            .unwrap();
        let rows = stmt
            .query_map([], |row| row.get::<_, String>(3))
            .unwrap();
        rows.map(|row| row.unwrap()).collect()
    };
    for filter in MediaViewFilter::ALL {
        for sort in MediaViewSort::ALL {
            for has_cursor in [false, true] {
                let placeholder = match (sort, has_cursor) {
                    (MediaViewSort::Newest | MediaViewSort::Oldest, false) => "?2",
                    (MediaViewSort::Newest | MediaViewSort::Oldest, true) => "?6",
                    (MediaViewSort::Largest, false) => "?2",
                    (MediaViewSort::Largest, true) => "?7",
                };
                let mut sql = global_media_query_sql(now, filter, sort, has_cursor, placeholder);
                for index in 1..=7 {
                    sql = sql.replace(&format!("?{index}"), "0");
                }
                let lines = plan(&sql);
                for line in &lines {
                    assert!(
                        !line.contains("SCAN"),
                        "{filter:?} {sort:?} cursor={has_cursor} scans: {lines:?}"
                    );
                    assert!(
                        !line.contains("USE TEMP B-TREE FOR ORDER BY"),
                        "{filter:?} {sort:?} cursor={has_cursor} sorts: {lines:?}"
                    );
                }
            }
        }
    }
    let _ = (MESSAGE_COLUMNS, CHAT_COLUMNS);
}

#[test]
fn global_media_opens_ninety_thousand_messages_in_under_fifty_ms() {
    let store = store();
    let text_kind = serde_json::to_string(&MessageKind::Text("ordinary message".into())).unwrap();
    let image_kind = serde_json::to_string(&image_with_size("p", 0, 640_000)).unwrap();
    let video_kind = serde_json::to_string(&video_with_size("v", 0, 12_000_000)).unwrap();
    let doc_kind = serde_json::to_string(&doc_with_size("d", 0, 2_000_000)).unwrap();
    store
        .with_tx(|tx| {
            {
                let mut chat_stmt = tx.prepare(
                    "INSERT INTO chats (id, kind, title, initials, last_message_preview,
                         last_message_ts, last_message_outgoing, unread_count, pinned, archived)
                     VALUES (?1, '\"Direct\"', ?1, 'C', '', ?2, 0, 0, 0, 0)",
                )?;
                for index in 0..500 {
                    chat_stmt.execute(rusqlite::params![
                        format!("chat-{index}"),
                        90_000 - index
                    ])?;
                }
            }
            let mut stmt = tx.prepare(
                "INSERT INTO messages (chat_id, id, timestamp, sender_id, sender_name,
                     outgoing, kind_json, receipt, edited, deleted, starred, view_once,
                     kept, ephemeral_expiration, ephemeral_start)
                 VALUES (?1, ?2, ?3, '15550001111@s.whatsapp.net', 'Ana', 0, ?4, '\"Read\"',
                     0, 0, 0, 0, 0, 0, 0)",
            )?;
            for index in 0..90_000 {
                let chat = format!("chat-{}", index % 500);
                let id = format!("m-{index}");
                let kind = match index % 10 {
                    0 => &image_kind,
                    1 => &video_kind,
                    2 => &doc_kind,
                    _ => &text_kind,
                };
                stmt.execute(rusqlite::params![chat, id, 1_000 + index as i64, kind])?;
            }
            Ok(())
        })
        .unwrap();

    let started = Instant::now();
    let page = store
        .list_global_media(MediaViewFilter::All, MediaViewSort::Newest, None, 50)
        .unwrap();
    let elapsed = started.elapsed();
    assert_eq!(page.messages.len(), 50);
    assert!(page.has_more);
    assert!(
        elapsed < Duration::from_millis(50),
        "opening global media took {elapsed:?}"
    );

    let started = Instant::now();
    let largest = store
        .list_global_media(MediaViewFilter::All, MediaViewSort::Largest, None, 50)
        .unwrap();
    let elapsed = started.elapsed();
    assert_eq!(largest.messages.len(), 50);
    assert!(
        elapsed < Duration::from_millis(50),
        "largest sort took {elapsed:?}"
    );
}
