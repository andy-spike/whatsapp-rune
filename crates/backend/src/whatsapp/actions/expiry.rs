use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::time::Duration;

use crate::bridge::BackendEvent;
use crate::domain::{ChatId, MessageId, MessageItem};
use crate::storage::PendingDeleteFile;
use crate::whatsapp::core::Core;

const BATCH_LIMIT: usize = 200;
pub const CLOCK_SKEW_LIMIT_SECS: i64 = 86_400;
const CLOCK_SKEW_RETRY: Duration = Duration::from_secs(3_600);
const MAX_PLAUSIBLE_MESSAGE_TS: i64 = 2_524_608_000;

pub fn clock_behind(core: &Core) -> bool {
    if core.has_server_clock() {
        return false;
    }
    let newest = core
        .checked(core.store.max_message_timestamp())
        .unwrap_or(0);
    newest > core.effective_now().saturating_add(CLOCK_SKEW_LIMIT_SECS)
        && newest < MAX_PLAUSIBLE_MESSAGE_TS
}

pub fn expire_messages(core: &Core) -> usize {
    if !core.has_server_clock() || clock_behind(core) {
        return 0;
    }
    let Some((epoch, _db_guard)) = core.begin_blocking_db_work() else {
        return 0;
    };
    if core.is_fenced(epoch) {
        return 0;
    }
    let mut total = 0;
    loop {
        if core.is_fenced(epoch) {
            break;
        }
        let current = core.effective_now();
        let Some(batch) = core.checked(core.store.expired_messages(current, BATCH_LIMIT)) else {
            break;
        };
        if batch.is_empty() {
            break;
        }
        let mut expired_by_chat: HashMap<ChatId, HashSet<MessageId>> = HashMap::new();
        let mut redacted_quotes: Vec<(ChatId, MessageId)> = Vec::new();
        let mut redacted_seen: HashSet<(ChatId, MessageId)> = HashSet::new();
        let mut deleted_any = false;
        for expired in batch {
            let message = expired.message;
            let files = cached_files(core, &message);
            if let Some((true, quotes)) =
                core.checked(core.store.delete_expired_message_collecting_quotes(
                    &message.chat_id,
                    &message.id,
                    &files,
                    current,
                ))
            {
                deleted_any = true;
                total += 1;
                expired_by_chat
                    .entry(message.chat_id.clone())
                    .or_default()
                    .insert(message.id.clone());
                for pair in quotes {
                    if redacted_seen.insert(pair.clone()) {
                        redacted_quotes.push(pair);
                    }
                }
                core.emit(BackendEvent::MessageRemoved {
                    chat: message.chat_id,
                    message_id: message.id,
                });
            }
        }
        for (chat, expired_ids) in &expired_by_chat {
            core.update_chat(chat, |summary| {
                for id in expired_ids {
                    summary.remove_pin(id);
                }
                let Some(newest) = core.checked(core.store.list_messages(chat, None, 1)) else {
                    return false;
                };
                match newest.last() {
                    Some(message) => crate::whatsapp::core::set_last(summary, message),
                    None => {
                        summary.last_message_ts = 0;
                        summary.last_message_preview.clear();
                        summary.last_mentions.clear();
                        summary.last_sender = None;
                        summary.last_media = None;
                        summary.last_message_outgoing = false;
                        summary.last_receipt = None;
                    }
                }
                if let Some(remaining) =
                    core.checked(core.store.count_unread_incoming_after(chat, 0))
                {
                    let marked = core
                        .checked(core.store.is_marked_unread(chat))
                        .unwrap_or(false);
                    summary.unread_count = if marked {
                        summary.unread_count.min(remaining).max(1)
                    } else {
                        summary.unread_count.min(remaining)
                    };
                }
                true
            });
        }
        for (quote_chat, quote_id) in redacted_quotes {
            if expired_by_chat
                .get(&quote_chat)
                .is_some_and(|ids| ids.contains(&quote_id))
            {
                continue;
            }
            core.emit_message(&quote_chat, &quote_id);
        }
        retry_pending_file_deletes(core);
        if !deleted_any {
            break;
        }
    }
    if !core.is_fenced(epoch)
        && let Some(comment_threads) =
            core.checked(core.store.delete_expired_community_comments(core.effective_now()))
        && !comment_threads.is_empty()
    {
        let mut chats_seen = HashSet::new();
        total += comment_threads.len();
        for (chat, parent_message_id) in comment_threads {
            let resolved = core.resolve_merged(&chat);
            chats_seen.insert(resolved);
            super::load_message_comments(core, chat, parent_message_id);
        }
        for chat in chats_seen {
            super::load_comment_counts(core, chat);
        }
    }
    retry_pending_file_deletes(core);
    total
}

fn cached_files(core: &Core, message: &MessageItem) -> Vec<PendingDeleteFile> {
    let Ok(cache_root) = std::fs::canonicalize(&core.media_dir) else {
        return Vec::new();
    };
    let mut raw: Vec<(PathBuf, Option<PathBuf>)> = Vec::new();
    if let Some(media) = message.kind.media() {
        if let Some(path) = &media.local_path {
            raw.push((path.clone(), None));
            if let Some(sound) = message.kind.sound_path() {
                raw.push((sound, Some(path.clone())));
            }
        }
        if let Some(path) = &media.thumbnail_path {
            raw.push((path.clone(), None));
        }
    }
    if let Some(preview) = &message.link_preview
        && let Some(path) = &preview.thumbnail_path
    {
        raw.push((path.clone(), None));
    }
    if let crate::domain::MessageKind::Order(order) = &message.kind
        && let Some(path) = &order.thumbnail_path
    {
        raw.push((path.clone(), None));
    }
    raw.sort();
    raw.dedup();
    let mut files = Vec::new();
    for (path, owner) in raw {
        let Ok(canonical) = std::fs::canonicalize(&path) else {
            continue;
        };
        if !canonical.starts_with(&cache_root) {
            continue;
        }
        files.push(PendingDeleteFile {
            path,
            owner,
        });
    }
    files
}

pub fn retry_pending_file_deletes(core: &Core) -> usize {
    let Some(pending) = core.checked(core.store.pending_file_deletes()) else {
        return 0;
    };
    if pending.is_empty() {
        return 0;
    }
    let Ok(cache_root) = std::fs::canonicalize(&core.media_dir) else {
        return 0;
    };
    let mut deleted = 0;
    for entry in pending {
        let path = entry.path;
        let canonical = match std::fs::canonicalize(&path) {
            Ok(canonical) => canonical,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                crate::media::remove_video_posters_for(&core.cache_dir, &path);
                let _ = core.checked(core.store.remove_pending_file_delete(&path));
                continue;
            }
            Err(_) => continue,
        };
        if !canonical.starts_with(&cache_root) {
            let _ = core.checked(core.store.remove_pending_file_delete(&path));
            continue;
        }
        let referenced_original = core
            .checked(core.store.media_path_referenced_any(&path))
            .unwrap_or(true);
        let referenced_canonical = core
            .checked(core.store.media_path_referenced_any(&canonical))
            .unwrap_or(true);
        if referenced_original || referenced_canonical {
            continue;
        }
        match std::fs::remove_file(&canonical) {
            Ok(()) => {
                crate::media::remove_video_posters_for(&core.cache_dir, &path);
                if canonical != path {
                    crate::media::remove_video_posters_for(&core.cache_dir, &canonical);
                }
                let _ = core.checked(core.store.remove_pending_file_delete(&path));
                deleted += 1;
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                crate::media::remove_video_posters_for(&core.cache_dir, &path);
                if canonical != path {
                    crate::media::remove_video_posters_for(&core.cache_dir, &canonical);
                }
                let _ = core.checked(core.store.remove_pending_file_delete(&path));
            }
            Err(error) => {
                tracing::warn!(%error, "could not remove cached media of an expired message");
            }
        }
    }
    deleted
}

pub fn next_wake(core: &Core) -> Option<Duration> {
    if !core.has_server_clock() {
        return None;
    }
    if clock_behind(core) {
        return Some(CLOCK_SKEW_RETRY);
    }
    let current = core.effective_now();
    let next = core
        .checked(core.store.next_expiration(current))
        .flatten()?;
    Some(Duration::from_secs(
        (next.saturating_sub(current)).max(0) as u64,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bridge;
    use crate::domain::{ChatKind, ChatSummary, MessageId, MessageKind, ReceiptState, UserId};
    use crate::storage::{ChatStore, SqliteChatStore};
    use crate::whatsapp::core::now;
    use std::sync::Arc;

    #[test]
    fn expire_messages_recomputes_unread_count() {
        let store = Arc::new(SqliteChatStore::open_in_memory().unwrap());
        let (_app, worker) = bridge::channel(None);
        let dir = std::env::temp_dir().join(format!("wr-expiry-unread-{}", std::process::id()));
        let core = Core::new(store.clone(), worker.sink(), dir);
        core.observe_authoritative_server_timestamp(now());
        let chat = ChatId::new("15550001111@s.whatsapp.net");
        let ts = now() - 120;
        store
            .upsert_chat(&ChatSummary {
                id: chat.clone(),
                kind: ChatKind::Direct,
                title: "Ana".into(),
                avatar_path: None,
                initials: "A".into(),
                last_message_preview: "temp".into(),
                last_mentions: Vec::new(),
                last_sender: None,
                last_media: None,
                last_message_ts: ts + 10,
                last_message_outgoing: false,
                last_receipt: None,
                unread_count: 2,
                pinned: false,
                muted_until: None,
                archived: false,
                typing_users: Vec::new(),
                ephemeral_expiration: 60,
                pinned_message_id: None,
                pinned_until: None,
                favorite: false,
                locked: false,
                label_ids: Vec::new(),
                notify_for: Default::default(),
                pinned_messages: Vec::new(),
            })
            .unwrap();
        let make = |id: &str, timestamp: i64, expiration: u32, start: i64| MessageItem {
            id: MessageId::new(id),
            chat_id: chat.clone(),
            sender_id: UserId::new("15550001111@s.whatsapp.net"),
            sender_name: "Ana".into(),
            outgoing: false,
            timestamp,
            seq: 0,
            kind: MessageKind::Text(id.into()),
            reply_to: None,
            reactions: Vec::new(),
            receipt: ReceiptState::Delivered,
            edited: false,
            deleted: false,
            starred: false,
            forwarded: false,
            mentions: Vec::new(),
            view_once: false,
            view_once_opened: false,
            kept: false,
            ephemeral_expiration: expiration,
            ephemeral_start: start,
            link_preview: None,
            label_ids: Vec::new(),
        };
        store.upsert_message(&make("KEEP", ts, 0, 0)).unwrap();
        store
            .upsert_message(&make("EXP", ts + 10, 60, ts))
            .unwrap();
        assert_eq!(expire_messages(&core), 1);
        let updated = store.get_chat(&chat).unwrap().unwrap();
        assert_eq!(updated.unread_count, 1);
        assert_eq!(updated.last_message_preview, "KEEP");

        store
            .upsert_message(&make("KEEP", ts, 60, ts))
            .unwrap();
        assert_eq!(expire_messages(&core), 1);
        let cleared = store.get_chat(&chat).unwrap().unwrap();
        assert_eq!(cleared.unread_count, 0);
        assert_eq!(cleared.last_message_preview, "");
        assert_eq!(cleared.last_message_ts, 0);
    }

    #[test]
    fn expire_messages_respects_server_clock_when_local_clock_is_ahead() {
        let store = Arc::new(SqliteChatStore::open_in_memory().unwrap());
        let (_app, worker) = bridge::channel(None);
        let dir = std::env::temp_dir().join(format!("wr-expiry-ahead-{}", std::process::id()));
        let core = Core::new(store.clone(), worker.sink(), dir);
        let server_now = now().saturating_sub(2 * 86_400);
        core.observe_server_timestamp(server_now);
        assert!(core.clock_ahead());

        let chat = ChatId::new("15550002222@s.whatsapp.net");
        store
            .upsert_chat(&ChatSummary {
                id: chat.clone(),
                kind: ChatKind::Direct,
                title: "Bob".into(),
                avatar_path: None,
                initials: "B".into(),
                last_message_preview: "later".into(),
                last_mentions: Vec::new(),
                last_sender: None,
                last_media: None,
                last_message_ts: server_now - 10,
                last_message_outgoing: false,
                last_receipt: None,
                unread_count: 1,
                pinned: false,
                muted_until: None,
                archived: false,
                typing_users: Vec::new(),
                ephemeral_expiration: 3600,
                pinned_message_id: None,
                pinned_until: None,
                favorite: false,
                locked: false,
                label_ids: Vec::new(),
                notify_for: Default::default(),
                pinned_messages: Vec::new(),
            })
            .unwrap();
        store
            .upsert_message(&MessageItem {
                id: MessageId::new("FUTURE-EXP"),
                chat_id: chat.clone(),
                sender_id: UserId::new("15550002222@s.whatsapp.net"),
                sender_name: "Bob".into(),
                outgoing: false,
                timestamp: server_now - 10,
                seq: 0,
                kind: MessageKind::Text("still alive".into()),
                reply_to: None,
                reactions: Vec::new(),
                receipt: ReceiptState::Delivered,
                edited: false,
                deleted: false,
                starred: false,
                forwarded: false,
                mentions: Vec::new(),
                view_once: false,
                view_once_opened: false,
                kept: false,
                ephemeral_expiration: 3600,
                ephemeral_start: server_now - 10,
                link_preview: None,
                label_ids: Vec::new(),
            })
            .unwrap();

        assert_eq!(expire_messages(&core), 0);
        assert!(store.get_message(&chat, &MessageId::new("FUTURE-EXP")).unwrap().is_some());
        let wake = next_wake(&core).expect("next wake");
        assert!(wake.as_secs() > 3000 && wake.as_secs() <= 3600);
    }

    #[test]
    fn expire_messages_preserves_manual_marked_unread() {
        let store = Arc::new(SqliteChatStore::open_in_memory().unwrap());
        let (_app, worker) = bridge::channel(None);
        let dir = std::env::temp_dir().join(format!("wr-expiry-marked-{}", std::process::id()));
        let core = Core::new(store.clone(), worker.sink(), dir);
        core.observe_authoritative_server_timestamp(now());
        let chat = ChatId::new("15550003333@s.whatsapp.net");
        let ts = now() - 120;
        store
            .upsert_chat(&ChatSummary {
                id: chat.clone(),
                kind: ChatKind::Direct,
                title: "Cara".into(),
                avatar_path: None,
                initials: "C".into(),
                last_message_preview: "temp".into(),
                last_mentions: Vec::new(),
                last_sender: None,
                last_media: None,
                last_message_ts: ts,
                last_message_outgoing: false,
                last_receipt: None,
                unread_count: 1,
                pinned: false,
                muted_until: None,
                archived: false,
                typing_users: Vec::new(),
                ephemeral_expiration: 60,
                pinned_message_id: None,
                pinned_until: None,
                favorite: false,
                locked: false,
                label_ids: Vec::new(),
                notify_for: Default::default(),
                pinned_messages: Vec::new(),
            })
            .unwrap();
        store.set_marked_unread(&chat, true).unwrap();
        store
            .upsert_message(&MessageItem {
                id: MessageId::new("MARKED-EXP"),
                chat_id: chat.clone(),
                sender_id: UserId::new("15550003333@s.whatsapp.net"),
                sender_name: "Cara".into(),
                outgoing: false,
                timestamp: ts,
                seq: 0,
                kind: MessageKind::Text("gone".into()),
                reply_to: None,
                reactions: Vec::new(),
                receipt: ReceiptState::Delivered,
                edited: false,
                deleted: false,
                starred: false,
                forwarded: false,
                mentions: Vec::new(),
                view_once: false,
                view_once_opened: false,
                kept: false,
                ephemeral_expiration: 60,
                ephemeral_start: ts,
                link_preview: None,
                label_ids: Vec::new(),
            })
            .unwrap();

        assert_eq!(expire_messages(&core), 1);
        let updated = store.get_chat(&chat).unwrap().unwrap();
        assert_eq!(updated.unread_count, 1);
    }

    #[test]
    fn expire_messages_waits_for_server_clock_before_deleting() {
        let store = Arc::new(SqliteChatStore::open_in_memory().unwrap());
        let (_app, worker) = bridge::channel(None);
        let dir = std::env::temp_dir().join(format!("wr-expiry-no-clock-{}", std::process::id()));
        let core = Core::new(store.clone(), worker.sink(), dir);
        assert!(!core.has_server_clock());

        let chat = ChatId::new("15550004444@s.whatsapp.net");
        let local_now = now();
        let true_server_now = local_now.saturating_sub(86_400);
        store
            .upsert_chat(&ChatSummary {
                id: chat.clone(),
                kind: ChatKind::Direct,
                title: "Dana".into(),
                avatar_path: None,
                initials: "D".into(),
                last_message_preview: "temp".into(),
                last_mentions: Vec::new(),
                last_sender: None,
                last_media: None,
                last_message_ts: local_now - 120,
                last_message_outgoing: false,
                last_receipt: None,
                unread_count: 2,
                pinned: false,
                muted_until: None,
                archived: false,
                typing_users: Vec::new(),
                ephemeral_expiration: 60,
                pinned_message_id: None,
                pinned_until: None,
                favorite: false,
                locked: false,
                label_ids: Vec::new(),
                notify_for: Default::default(),
                pinned_messages: Vec::new(),
            })
            .unwrap();
        let make = |id: &str, ts: i64| MessageItem {
            id: MessageId::new(id),
            chat_id: chat.clone(),
            sender_id: UserId::new("15550004444@s.whatsapp.net"),
            sender_name: "Dana".into(),
            outgoing: false,
            timestamp: ts,
            seq: 0,
            kind: MessageKind::Text(id.into()),
            reply_to: None,
            reactions: Vec::new(),
            receipt: ReceiptState::Delivered,
            edited: false,
            deleted: false,
            starred: false,
            forwarded: false,
            mentions: Vec::new(),
            view_once: false,
            view_once_opened: false,
            kept: false,
            ephemeral_expiration: 60,
            ephemeral_start: ts,
            link_preview: None,
            label_ids: Vec::new(),
        };
        store
            .upsert_message(&make("TRULY-EXP", true_server_now - 120))
            .unwrap();
        store
            .upsert_message(&make("ONLY-LOCAL-EXP", local_now - 120))
            .unwrap();

        assert_eq!(expire_messages(&core), 0);
        assert!(next_wake(&core).is_none());
        assert_eq!(store.test_message_rows(&chat, &MessageId::new("TRULY-EXP")), 1);
        assert_eq!(store.test_message_rows(&chat, &MessageId::new("ONLY-LOCAL-EXP")), 1);

        core.observe_authoritative_server_timestamp(true_server_now);
        assert!(core.has_server_clock());
        assert_eq!(expire_messages(&core), 1);
        assert_eq!(store.test_message_rows(&chat, &MessageId::new("TRULY-EXP")), 0);
        assert_eq!(store.test_message_rows(&chat, &MessageId::new("ONLY-LOCAL-EXP")), 1);
    }

    #[test]
    fn retry_pending_file_deletes_removes_out_of_cache_row_without_deleting_file() {
        let store = Arc::new(SqliteChatStore::open_in_memory().unwrap());
        let (_app, worker) = bridge::channel(None);
        let dir = crate::media::test_dir::TestDir::new();
        let cache_dir = dir.path().join("cache");
        let core = Core::new(store.clone(), worker.sink(), cache_dir);
        std::fs::create_dir_all(&core.media_dir).unwrap();
        let external = dir.path().join("user-file.jpg");
        std::fs::write(&external, b"keep-me").unwrap();
        let chat = ChatId::new("15550005555@s.whatsapp.net");
        store.upsert_chat(&core.blank_chat(&chat)).unwrap();
        let ts = now();
        store
            .upsert_message(&MessageItem {
                id: MessageId::new("EXT-DEL"),
                chat_id: chat.clone(),
                sender_id: UserId::new("15550005555@s.whatsapp.net"),
                sender_name: "Eve".into(),
                outgoing: false,
                timestamp: ts,
                seq: 0,
                kind: MessageKind::Image {
                    media: crate::domain::MediaMeta {
                        mime_type: "image/jpeg".into(),
                        local_path: Some(external.clone()),
                        status: crate::domain::MediaStatus::Ready,
                        ..crate::domain::MediaMeta::default()
                    },
                    caption: None,
                },
                reply_to: None,
                reactions: Vec::new(),
                receipt: ReceiptState::Delivered,
                edited: false,
                deleted: false,
                starred: false,
                forwarded: false,
                mentions: Vec::new(),
                view_once: false,
                view_once_opened: false,
                kept: false,
                ephemeral_expiration: 0,
                ephemeral_start: 0,
                link_preview: None,
                label_ids: Vec::new(),
            })
            .unwrap();
        assert_eq!(store.clear_messages_before(&chat, ts + 1, true).unwrap(), 1);
        assert_eq!(store.pending_file_deletes().unwrap().len(), 1);

        assert_eq!(retry_pending_file_deletes(&core), 0);
        assert!(external.exists());
        assert!(store.pending_file_deletes().unwrap().is_empty());
    }
}
