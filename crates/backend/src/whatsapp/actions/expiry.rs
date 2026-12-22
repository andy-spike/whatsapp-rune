use std::collections::HashSet;
use std::path::PathBuf;
use std::time::Duration;

use crate::bridge::BackendEvent;
use crate::domain::{ChatId, MessageItem};
use crate::storage::PendingDeleteFile;
use crate::whatsapp::core::{Core, now};

const BATCH_LIMIT: usize = 200;
pub const CLOCK_SKEW_LIMIT_SECS: i64 = 86_400;
const CLOCK_SKEW_RETRY: Duration = Duration::from_secs(3_600);

pub fn clock_behind(core: &Core) -> bool {
    let newest = core
        .checked(core.store.max_message_timestamp())
        .unwrap_or(0);
    newest > now().saturating_add(CLOCK_SKEW_LIMIT_SECS)
}

pub fn expire_messages(core: &Core) -> usize {
    if clock_behind(core) {
        return 0;
    }
    let mut total = 0;
    loop {
        let current = now();
        let Some(batch) = core.checked(core.store.expired_messages(current, BATCH_LIMIT)) else {
            break;
        };
        if batch.is_empty() {
            break;
        }
        let mut chats: HashSet<ChatId> = HashSet::new();
        let mut deleted_any = false;
        for expired in batch {
            let message = expired.message;
            let files = cached_files(core, &message);
            if core.checked(core.store.delete_expired_message(
                &message.chat_id,
                &message.id,
                &files,
                current,
            )) == Some(true)
            {
                deleted_any = true;
                total += 1;
                chats.insert(message.chat_id.clone());
                core.emit(BackendEvent::MessageRemoved {
                    chat: message.chat_id,
                    message_id: message.id,
                });
            }
        }
        for chat in chats {
            core.refresh_preview(&chat);
        }
        retry_pending_file_deletes(core);
        if !deleted_any {
            break;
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
                let _ = core.checked(core.store.remove_pending_file_delete(&path));
                continue;
            }
            Err(_) => continue,
        };
        if !canonical.starts_with(&cache_root) {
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
                let _ = core.checked(core.store.remove_pending_file_delete(&path));
                deleted += 1;
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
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
    if clock_behind(core) {
        return Some(CLOCK_SKEW_RETRY);
    }
    let current = now();
    let next = core
        .checked(core.store.next_expiration(current))
        .flatten()?;
    Some(Duration::from_secs(
        (next.saturating_sub(current)).max(0) as u64,
    ))
}
