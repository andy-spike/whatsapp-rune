use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

use super::*;
use crate::domain::{
    LARGE_FILE_THRESHOLD_BYTES, StorageChatEntry, StorageChatFiles, StorageFileEntry,
    StorageMediaRef, StorageOverview,
};
use crate::export::{ExportError, export_chat_to_zip};

fn cache_root(core: &Core) -> Option<PathBuf> {
    let root = fs::canonicalize(&core.media_dir).ok()?;
    root.is_dir().then_some(root)
}

fn scan_cache_bytes(dir: &Path) -> u64 {
    let Ok(entries) = fs::read_dir(dir) else {
        return 0;
    };
    let mut total = 0u64;
    for entry in entries.flatten() {
        let Ok(metadata) = fs::symlink_metadata(entry.path()) else {
            continue;
        };
        if metadata.file_type().is_symlink() {
            continue;
        }
        if metadata.is_dir() {
            total = total.saturating_add(scan_cache_bytes(&entry.path()));
        } else if metadata.is_file() {
            total = total.saturating_add(metadata.len());
        }
    }
    total
}

fn canonical_cache_file(root: &Path, path: &Path) -> Option<(PathBuf, u64)> {
    let canonical = fs::canonicalize(path).ok()?;
    if !canonical.starts_with(root) {
        return None;
    }
    let metadata = fs::metadata(&canonical).ok()?;
    metadata.is_file().then_some((canonical, metadata.len()))
}

fn chat_title(core: &Core, chat: &ChatId) -> String {
    core.get_chat(chat)
        .map(|summary| summary.title)
        .filter(|title| !title.trim().is_empty())
        .unwrap_or_else(|| chat.0.clone())
}

fn build_entries(core: &Core, refs: Vec<crate::domain::MediaReference>, root: &Path) -> Vec<StorageFileEntry> {
    struct Group {
        chat_id: ChatId,
        path: PathBuf,
        size_bytes: u64,
        irreplaceable: bool,
        message_count: u32,
    }
    let mut groups: BTreeMap<(String, String), Group> = BTreeMap::new();
    for reference in refs {
        let chat_id = core.resolve_merged(&reference.chat_id);
        let Some(path) = reference.local_path else {
            continue;
        };
        let Some((canonical, size)) = canonical_cache_file(root, &path) else {
            continue;
        };
        let _ = canonical;
        let key = (chat_id.0.clone(), path.to_string_lossy().into_owned());
        match groups.get_mut(&key) {
            Some(group) => {
                group.irreplaceable |= reference.irreplaceable;
                group.message_count = group.message_count.saturating_add(1);
            }
            None => {
                groups.insert(
                    key,
                    Group {
                        chat_id,
                        path,
                        size_bytes: size,
                        irreplaceable: reference.irreplaceable,
                        message_count: 1,
                    },
                );
            }
        }
    }
    let mut entries: Vec<StorageFileEntry> = groups
        .into_values()
        .map(|group| {
            let chat_title = chat_title(core, &group.chat_id);
            let file_name = group
                .path
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_else(|| "media".to_owned());
            StorageFileEntry {
                chat_id: group.chat_id,
                chat_title,
                path: group.path,
                file_name,
                size_bytes: group.size_bytes,
                irreplaceable: group.irreplaceable,
                message_count: group.message_count,
            }
        })
        .collect();
    entries.sort_by(|a, b| {
        b.size_bytes
            .cmp(&a.size_bytes)
            .then_with(|| a.chat_title.cmp(&b.chat_title))
            .then_with(|| a.file_name.cmp(&b.file_name))
            .then_with(|| a.path.cmp(&b.path))
    });
    entries
}

pub fn load_storage_overview(core: &Core) {
    let root = cache_root(core);
    let total_cache_bytes = fs::canonicalize(&core.cache_dir)
        .ok()
        .filter(|dir| dir.is_dir())
        .map(|dir| scan_cache_bytes(&dir))
        .or_else(|| root.as_ref().map(|root| scan_cache_bytes(root)))
        .unwrap_or(0);
    let refs = core
        .checked(core.store.media_references(None, core.effective_now()))
        .unwrap_or_default();
    let entries = match root.as_ref() {
        Some(root) => build_entries(core, refs, root),
        None => Vec::new(),
    };
    let mut chats: BTreeMap<String, StorageChatEntry> = BTreeMap::new();
    for entry in &entries {
        let record = chats
            .entry(entry.chat_id.0.clone())
            .or_insert_with(|| StorageChatEntry {
                chat_id: entry.chat_id.clone(),
                title: entry.chat_title.clone(),
                size_bytes: 0,
                file_count: 0,
                irreplaceable_count: 0,
            });
        record.size_bytes = record.size_bytes.saturating_add(entry.size_bytes);
        record.file_count = record.file_count.saturating_add(1);
        if entry.irreplaceable {
            record.irreplaceable_count = record.irreplaceable_count.saturating_add(1);
        }
    }
    let mut chats: Vec<StorageChatEntry> = chats.into_values().collect();
    chats.sort_by(|a, b| {
        b.size_bytes
            .cmp(&a.size_bytes)
            .then_with(|| a.title.cmp(&b.title))
            .then_with(|| a.chat_id.0.cmp(&b.chat_id.0))
    });
    let large_files = entries
        .into_iter()
        .filter(|entry| entry.size_bytes > LARGE_FILE_THRESHOLD_BYTES)
        .collect();
    core.emit(BackendEvent::StorageOverviewLoaded(StorageOverview {
        total_cache_bytes,
        chats,
        large_files,
    }));
}

pub fn load_storage_chat(core: &Core, chat: ChatId) {
    let chat = core.resolve_merged(&chat);
    let root = cache_root(core);
    let refs = core
        .checked(core.store.media_references(Some(&chat), core.effective_now()))
        .unwrap_or_default();
    let files = match root.as_ref() {
        Some(root) => build_entries(core, refs, root),
        None => Vec::new(),
    };
    core.emit(BackendEvent::StorageChatFilesLoaded(StorageChatFiles {
        title: chat_title(core, &chat),
        chat_id: chat,
        files,
    }));
}

fn emit_media_updated(core: &Core, chat: &ChatId, ids: &[MessageId]) {
    for id in ids {
        let Some(message) = core.get_message(chat, id) else {
            continue;
        };
        let Some(media) = message.kind.media() else {
            continue;
        };
        core.emit(BackendEvent::MediaUpdated {
            chat: chat.clone(),
            message_id: id.clone(),
            media: media.clone(),
        });
    }
}

fn retry_and_measure(
    core: &Core,
    queued_paths: &[PathBuf],
) -> (u32, u64, u32) {
    let root = cache_root(core);
    let mut sizes: Vec<(PathBuf, u64)> = Vec::new();
    let mut seen: HashSet<PathBuf> = HashSet::new();
    for path in queued_paths {
        if !seen.insert(path.clone()) {
            continue;
        }
        let size = root
            .as_ref()
            .and_then(|root| canonical_cache_file(root, path))
            .map_or(0, |(_, size)| size);
        sizes.push((path.clone(), size));
    }
    retry_pending_file_deletes(core);
    let mut deleted = 0u32;
    let mut freed = 0u64;
    let mut failed = 0u32;
    for (path, size) in sizes {
        let gone = match fs::symlink_metadata(&path) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => true,
            _ => fs::canonicalize(&path).is_err(),
        };
        if gone {
            deleted = deleted.saturating_add(1);
            freed = freed.saturating_add(size);
        } else {
            failed = failed.saturating_add(1);
        }
    }
    (deleted, freed, failed)
}

fn thumbnails_by_path(
    core: &Core,
    chat: &ChatId,
    root: &Path,
    wanted: &HashSet<PathBuf>,
) -> BTreeMap<PathBuf, Vec<PathBuf>> {
    let mut out: BTreeMap<PathBuf, Vec<PathBuf>> = BTreeMap::new();
    let refs = core
        .checked(core.store.media_references(Some(chat), core.effective_now()))
        .unwrap_or_default();
    for reference in refs {
        let Some(local) = reference.local_path else {
            continue;
        };
        if !wanted.contains(&local) {
            continue;
        }
        let Some(thumbnail) = reference.thumbnail_path else {
            continue;
        };
        if canonical_cache_file(root, &thumbnail).is_some() {
            out.entry(local).or_default().push(thumbnail);
        }
    }
    out
}

fn sticker_sound_sidecars(core: &Core, root: &Path, queued: &[PathBuf]) -> Vec<PathBuf> {
    let mut sidecars = Vec::new();
    for path in queued {
        if !path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("webp"))
        {
            continue;
        }
        for ext in [
            "sound.ogg",
            "sound.m4a",
            "sound.mp3",
            "sound.aac",
            "sound.wav",
            "sound.webm",
            "ogg",
        ] {
            let candidate = path.with_extension(ext);
            if canonical_cache_file(root, &candidate).is_some()
                && !core
                    .checked(core.store.media_path_referenced_any(&candidate))
                    .unwrap_or(true)
            {
                sidecars.push(candidate);
            }
        }
    }
    sidecars.sort();
    sidecars.dedup();
    sidecars
}

fn queue_sticker_sidecars(
    core: &Core,
    chat: &ChatId,
    root: &Path,
    queued: &mut Vec<PathBuf>,
) {
    let sidecars = sticker_sound_sidecars(core, root, queued);
    if sidecars.is_empty() {
        return;
    }
    if let Some(cleared) = core.checked(core.store.clear_media_for_paths(
        chat,
        &sidecars,
        core.effective_now(),
    )) {
        queued.extend(cleared.queued_paths);
    }
}

pub fn delete_storage_media(core: &Core, items: Vec<StorageMediaRef>) {
    let Some(root) = cache_root(core) else {
        core.emit(BackendEvent::StorageMediaDeleted {
            chat: None,
            deleted: 0,
            freed_bytes: 0,
            skipped: items.len().min(u32::MAX as usize) as u32,
        });
        return;
    };
    let mut by_chat: BTreeMap<String, (ChatId, HashSet<PathBuf>)> = BTreeMap::new();
    let mut skipped = 0u32;
    let mut seen_items: HashSet<(String, PathBuf)> = HashSet::new();
    for item in items {
        let chat = core.resolve_merged(&item.chat_id);
        if !seen_items.insert((chat.0.clone(), item.path.clone())) {
            continue;
        }
        if canonical_cache_file(&root, &item.path).is_none() {
            skipped = skipped.saturating_add(1);
            continue;
        }
        by_chat
            .entry(chat.0.clone())
            .or_insert_with(|| (chat, HashSet::new()))
            .1
            .insert(item.path);
    }
    let mut touched_chats: Vec<ChatId> = Vec::new();
    let mut queued_all: Vec<PathBuf> = Vec::new();
    for (_, (chat, wanted)) in by_chat {
        let thumbs = thumbnails_by_path(core, &chat, &root, &wanted);
        let mut paths: Vec<PathBuf> = wanted.iter().cloned().collect();
        for list in thumbs.into_values() {
            paths.extend(list);
        }
        paths.sort();
        paths.dedup();
        let cleared = match core.checked(core.store.clear_media_for_paths(
            &chat,
            &paths,
            core.effective_now(),
        )) {
            Some(cleared) => cleared,
            None => {
                skipped = skipped.saturating_add(wanted.len() as u32);
                continue;
            }
        };
        let mut chat_queued = cleared.queued_paths;
        queue_sticker_sidecars(core, &chat, &root, &mut chat_queued);
        emit_media_updated(core, &chat, &cleared.messages);
        touched_chats.push(chat);
        queued_all.extend(chat_queued);
    }
    let (deleted, freed_bytes, failed) = retry_and_measure(core, &queued_all);
    let chat = if touched_chats.len() == 1 {
        touched_chats.pop()
    } else {
        None
    };
    core.emit(BackendEvent::StorageMediaDeleted {
        chat,
        deleted,
        freed_bytes,
        skipped: skipped.saturating_add(failed),
    });
}

pub fn clear_chat_media(core: &Core, chat: ChatId) {
    let chat = core.resolve_merged(&chat);
    let Some(root) = cache_root(core) else {
        core.emit(BackendEvent::StorageMediaDeleted {
            chat: Some(chat),
            deleted: 0,
            freed_bytes: 0,
            skipped: 0,
        });
        return;
    };
    let refs = core
        .checked(core.store.media_references(Some(&chat), core.effective_now()))
        .unwrap_or_default();
    let mut paths: HashSet<PathBuf> = HashSet::new();
    for reference in refs {
        for path in [reference.local_path, reference.thumbnail_path]
            .into_iter()
            .flatten()
        {
            if canonical_cache_file(&root, &path).is_some() {
                paths.insert(path);
            }
        }
    }
    if paths.is_empty() {
        core.emit(BackendEvent::StorageMediaDeleted {
            chat: Some(chat),
            deleted: 0,
            freed_bytes: 0,
            skipped: 0,
        });
        return;
    }
    let mut paths: Vec<PathBuf> = paths.into_iter().collect();
    paths.sort();
    let Some(cleared) = core.checked(core.store.clear_media_for_paths(
        &chat,
        &paths,
        core.effective_now(),
    )) else {
        return;
    };
    let mut queued = cleared.queued_paths;
    queue_sticker_sidecars(core, &chat, &root, &mut queued);
    emit_media_updated(core, &chat, &cleared.messages);
    let (deleted, freed_bytes, failed) = retry_and_measure(core, &queued);
    core.emit(BackendEvent::StorageMediaDeleted {
        chat: Some(chat),
        deleted,
        freed_bytes,
        skipped: failed,
    });
}

pub fn load_global_media(
    core: &Core,
    filter: MediaViewFilter,
    sort: MediaViewSort,
    before: Option<MediaViewCursor>,
    limit: usize,
) {
    let limit = limit.clamp(1, 200);
    let Some(mut page) = core.checked(core.store.list_global_media(
        filter,
        sort,
        before.as_ref(),
        limit,
    )) else {
        return;
    };
    for message in &mut page.messages {
        core.canonicalize_message(message);
    }
    core.emit(BackendEvent::GlobalMediaLoaded {
        filter,
        sort,
        before,
        messages: page.messages,
        has_more: page.has_more,
    });
}

pub async fn export_chat(
    core: Arc<Core>,
    export_id: u64,
    chat: ChatId,
    include_media: bool,
    target: PathBuf,
    cancel: Arc<AtomicBool>,
) {
    let _ = tokio::task::spawn_blocking(move || {
        export_chat_blocking(core, export_id, chat, include_media, target, cancel);
    })
    .await;
}

fn export_chat_blocking(
    core: Arc<Core>,
    export_id: u64,
    chat: ChatId,
    include_media: bool,
    target: PathBuf,
    cancel: Arc<AtomicBool>,
) {
    let chat = core.resolve_merged(&chat);
    let mut last_emit = Instant::now();
    let mut last_done = 0u64;
    let mut last_total = 0u64;
    let progress_core = core.clone();
    let progress_chat = chat.clone();
    let mut on_progress = |done: u64, total: u64| {
        let final_step = total > 0 && done >= total;
        if done == 0
            || final_step
            || done.saturating_sub(last_done) >= 20
            || last_emit.elapsed() >= Duration::from_millis(75)
        {
            if done == last_done && total == last_total && !final_step {
                return;
            }
            last_emit = Instant::now();
            last_done = done;
            last_total = total;
            progress_core.emit(BackendEvent::ExportProgress {
                export_id,
                chat: progress_chat.clone(),
                done,
                total,
            });
        }
    };
    let result = export_chat_to_zip(
        core.store.as_ref(),
        &chat,
        include_media,
        &target,
        &|| cancel.load(Ordering::Acquire),
        &mut on_progress,
    );
    let outcome = match result {
        Ok(summary) => ExportOutcome::Completed {
            path: target,
            messages: summary.messages,
            excluded: summary.excluded,
            media_files: summary.media_files,
        },
        Err(ExportError::Cancelled) => ExportOutcome::Cancelled,
        Err(ExportError::Failed(message)) => ExportOutcome::Failed(message),
    };
    core.emit(BackendEvent::ExportFinished {
        export_id,
        chat,
        outcome,
    });
}
