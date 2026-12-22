use std::collections::HashSet;
use std::path::{Path, PathBuf};

use crate::bridge::BackendEvent;
use crate::domain::{ChatId, MessageId, MessageItem};
use crate::whatsapp::core::Core;

const BATCH_LIMIT: usize = 200;

pub fn expire_messages(core: &Core) -> usize {
    let mut total = 0;
    loop {
        let query_now = core.effective_now();
        let Some(batch) = core.checked(core.store.expired_messages(query_now, BATCH_LIMIT)) else {
            break;
        };
        if batch.is_empty() {
            break;
        }
        let mut chats: HashSet<ChatId> = HashSet::new();
        let mut deleted_any = false;
        for expired in batch {
            let message = expired.message;
            remove_message_media(core, &message);
            if core.checked(core.store.delete_message(&message.chat_id, &message.id)) == Some(true)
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
        if !deleted_any {
            break;
        }
    }
    total
}

fn remove_message_media(core: &Core, message: &MessageItem) {
    let mut paths: Vec<(PathBuf, Option<PathBuf>)> = Vec::new();
    if let Some(media) = message.kind.media() {
        if let Some(path) = &media.local_path {
            paths.push((path.clone(), None));
            if let Some(sound) = message.kind.sound_path() {
                paths.push((sound, Some(path.clone())));
            }
        }
        if let Some(path) = &media.thumbnail_path {
            paths.push((path.clone(), None));
        }
    }
    if let Some(preview) = &message.link_preview
        && let Some(path) = &preview.thumbnail_path
    {
        paths.push((path.clone(), None));
    }
    paths.sort();
    paths.dedup();
    for (path, owner) in paths {
        if let Some(owner) = owner
            && core
                .checked(core.store.media_path_referenced(
                    &message.chat_id,
                    &message.id,
                    &owner,
                ))
                .unwrap_or(true)
        {
            continue;
        }
        delete_cached_media(core, &message.chat_id, &message.id, &path);
    }
}

fn delete_cached_media(core: &Core, chat: &ChatId, id: &MessageId, path: &Path) {
    let Ok(cache_root) = std::fs::canonicalize(&core.media_dir) else {
        return;
    };
    let Ok(file) = std::fs::canonicalize(path) else {
        return;
    };
    if !file.starts_with(&cache_root) {
        return;
    }
    if core
        .checked(core.store.media_path_referenced(chat, id, path))
        .unwrap_or(true)
    {
        return;
    }
    if core
        .checked(core.store.media_path_referenced(chat, id, &file))
        .unwrap_or(true)
    {
        return;
    }
    if let Err(error) = std::fs::remove_file(&file) {
        tracing::warn!(%error, "could not remove cached media of an expired message");
    }
}

pub fn next_wake(core: &Core) -> Option<std::time::Duration> {
    let effective = core.effective_now();
    let next = core
        .checked(core.store.next_expiration(effective))
        .flatten()?;
    Some(std::time::Duration::from_secs(
        (next.saturating_sub(effective)).max(0) as u64,
    ))
}
