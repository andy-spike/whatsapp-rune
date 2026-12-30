use super::*;
use crate::domain::platform_fs::{create_private_dir, write_private_atomic};
use std::path::Path;

pub(crate) fn clean_temp_cache_dir(cache_dir: &Path) -> bool {
    let mut ok = true;
    for sub in ["video-posters", "paste"] {
        if let Err(error) = std::fs::remove_dir_all(cache_dir.join(sub))
            && error.kind() != std::io::ErrorKind::NotFound
        {
            ok = false;
            tracing::warn!(%error, "could not remove temporary cache directory");
        }
    }
    let entries = match std::fs::read_dir(cache_dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return ok,
        Err(error) => {
            tracing::warn!(%error, "could not list temporary cache directory");
            return false;
        }
    };
    for entry in entries {
        let entry = match entry {
            Ok(entry) => entry,
            Err(error) => {
                ok = false;
                tracing::warn!(%error, "could not read temporary cache entry");
                continue;
            }
        };
        let name = entry.file_name();
        let name = name.to_string_lossy();
        let path = entry.path();
        let is_dir = entry.file_type().is_ok_and(|ft| ft.is_dir());
        let is_temp = name.starts_with("tmp-")
            || (!is_dir
                && ((name.starts_with(".sticker-") && name.ends_with(".tmp"))
                    || name.starts_with(".part-")
                    || name.ends_with(".part")
                    || name.starts_with(".strip-")
                    || name.starts_with(".gif-transcode-")));
        if !is_temp {
            continue;
        }
        let result = if is_dir {
            std::fs::remove_dir_all(&path)
        } else {
            std::fs::remove_file(&path)
        };
        if let Err(error) = result
            && error.kind() != std::io::ErrorKind::NotFound
        {
            ok = false;
            tracing::warn!(%error, "could not remove temporary cache entry");
        }
    }
    ok
}

fn remove_file_checked(path: &Path, label: &str) -> bool {
    match std::fs::remove_file(path) {
        Ok(()) => true,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => true,
        Err(error) => {
            tracing::warn!(%error, "could not remove {label}");
            false
        }
    }
}

pub(crate) fn remove_session_files_checked(path: &Path) -> bool {
    let mut ok = true;
    for suffix in ["", "-wal", "-shm", "-journal"] {
        let mut file = path.as_os_str().to_owned();
        file.push(suffix);
        if !remove_file_checked(Path::new(&file), "session database") {
            ok = false;
        }
    }
    ok
}

pub(crate) fn clean_pending_wipe_disk(
    cache_dir: &Path,
    media_dir: &Path,
    session_db: Option<&Path>,
) -> bool {
    let mut media_wipe_ok = true;
    if let Err(error) = std::fs::remove_dir_all(media_dir)
        && error.kind() != std::io::ErrorKind::NotFound
    {
        media_wipe_ok = false;
        tracing::warn!(%error, "could not remove cached media");
    }
    let stickers_dir = cache_dir.join(crate::media::stickers::STICKERS_DIR);
    if let Err(error) = std::fs::remove_dir_all(&stickers_dir)
        && error.kind() != std::io::ErrorKind::NotFound
    {
        media_wipe_ok = false;
        tracing::warn!(%error, "could not remove cached stickers");
    }
    if !clean_temp_cache_dir(cache_dir) {
        media_wipe_ok = false;
    }
    if !remove_file_checked(&StickerCatalog::file_path(cache_dir), "cached sticker catalog") {
        media_wipe_ok = false;
    }
    if !remove_file_checked(&CommentCatalog::file_path(cache_dir), "cached comments") {
        media_wipe_ok = false;
    }
    if media_wipe_ok && let Err(error) = create_private_dir(media_dir) {
        media_wipe_ok = false;
        tracing::warn!(%error, "could not recreate private media directory");
    }
    let session_wipe_ok = session_db.is_none_or(remove_session_files_checked);
    media_wipe_ok && session_wipe_ok
}

pub(crate) fn finish_pending_wipe_before_init(
    store: &dyn ChatStore,
    cache_dir: &Path,
    session_db: &Path,
) -> bool {
    let flags = match store.get_wipe_flags() {
        Ok(flags) => flags,
        Err(error) => {
            tracing::warn!(%error, "could not read pending wipe flags");
            return false;
        }
    };
    if !flags.any() {
        return true;
    }
    if flags.wipe_db {
        let db_result = if flags.wipe_session {
            store.clear_account_data()
        } else {
            store.clear_account_data_keeping_session()
        };
        if let Err(error) = db_result {
            tracing::warn!(%error, "could not finish pending database wipe");
            return false;
        }
    }
    let mut session_ok = true;
    if flags.wipe_session {
        if remove_session_files_checked(session_db) {
            if let Err(error) = store.clear_wipe_session() {
                session_ok = false;
                tracing::warn!(%error, "could not clear pending session wipe flag");
            }
        } else {
            session_ok = false;
        }
    }
    let mut media_ok = true;
    if flags.wipe_media || flags.wipe_db {
        let media_dir = cache_dir.join("wa");
        if clean_pending_wipe_disk(cache_dir, &media_dir, None) {
            if let Err(error) = store.clear_wipe_media() {
                media_ok = false;
                tracing::warn!(%error, "could not clear pending media wipe flag");
            }
        } else {
            media_ok = false;
        }
    }
    session_ok && media_ok
}

pub fn cache_hash(domain: &str, first: &str, second: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(domain.as_bytes());
    hasher.update([0u8]);
    hasher.update((first.len() as u64).to_le_bytes());
    hasher.update(first.as_bytes());
    hasher.update((second.len() as u64).to_le_bytes());
    hasher.update(second.as_bytes());
    let digest = hasher.finalize();
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(64);
    for &byte in digest.as_ref() as &[u8] {
        out.push(HEX[(byte >> 4) as usize] as char);
        out.push(HEX[(byte & 0x0f) as usize] as char);
    }
    out
}

pub fn jid_of(chat: &str) -> Result<Jid, String> {
    jid::parse(chat).ok_or_else(|| "Invalid chat address".to_owned())
}

impl Core {
    #[allow(dead_code)]
    pub fn ensure_media_dir(&self) -> std::io::Result<()> {
        create_private_dir(&self.media_dir)
    }

    pub fn media_path(&self, chat: &ChatId, id: &MessageId, extension: &str) -> PathBuf {
        let stem = cache_hash("media", chat.as_str(), id.as_str());
        let extension: String = extension
            .chars()
            .filter(char::is_ascii_alphanumeric)
            .take(8)
            .collect::<String>()
            .to_ascii_lowercase();
        let extension = if extension.is_empty() {
            "bin".to_owned()
        } else {
            extension
        };
        self.media_dir.join(format!("{stem}.{extension}"))
    }

    pub fn status_media_path(&self, id: &MessageId, extension: &str) -> PathBuf {
        self.media_path(&ChatId::new("status@broadcast"), id, extension)
    }

    pub fn avatar_path(&self, chat: &ChatId, pic_id: &str) -> PathBuf {
        let stem = cache_hash("avatar", chat.as_str(), pic_id);
        self.media_dir.join("avatars").join(format!("{stem}.jpg"))
    }

    pub fn current_avatar(&self, chat: &ChatId) -> Option<PathBuf> {
        self.get_chat(chat)
            .and_then(|c| c.avatar_path)
            .or_else(|| self.contact(chat.as_str()).and_then(|c| c.avatar_path))
            .filter(|p| p.is_file())
    }

    pub fn emit_cached_avatars(&self, chats: Vec<ChatId>) -> Vec<ChatId> {
        chats
            .into_iter()
            .filter(|chat| {
                let cached = self
                    .contact(chat.as_str())
                    .filter(|c| c.avatar_path.as_ref().is_some_and(|p| p.is_file()));
                match cached {
                    Some(contact) => {
                        self.emit(BackendEvent::ContactInfoLoaded(contact));
                        false
                    }
                    None => true,
                }
            })
            .collect()
    }

    pub fn full_avatar_ready(&self, chat: &ChatId, full: PathBuf) {
        if self.current_avatar(chat).is_none() {
            self.set_avatar(chat, Some(full));
            return;
        }
        if let Some(summary) = self.get_chat(chat) {
            self.emit(BackendEvent::ChatUpserted(summary));
        }
        if let Some(contact) = self.contact(chat.as_str()) {
            self.emit(BackendEvent::ContactInfoLoaded(contact));
        }
    }

    pub fn set_avatar(&self, chat: &ChatId, path: Option<PathBuf>) {
        let mut superseded = Vec::new();
        let mut chat_updated = false;
        self.update_chat(chat, |summary| {
            if summary.avatar_path == path {
                return false;
            }
            if let Some(old) = summary.avatar_path.clone() {
                superseded.push(old);
            }
            summary.avatar_path = path.clone();
            chat_updated = true;
            true
        });
        let updated_contact = if !chat.as_str().ends_with("@g.us") {
            let _guard = lock(&self.writes);
            let user_id = UserId::new(chat.0.clone());
            let mut contact = self.contact(chat.as_str()).unwrap_or_else(|| ContactInfo {
                id: user_id,
                name: None,
                push_name: None,
                phone: jid::phone_of(chat.as_str()),
                about: None,
                avatar_path: None,
                username: None,
            });
            if contact.avatar_path != path {
                let old = contact.avatar_path.clone();
                contact.avatar_path = path.clone();
                if self.checked(self.store.upsert_contact(&contact)).is_some() {
                    if let Some(old) = old {
                        superseded.push(old);
                    }
                    Some(contact)
                } else {
                    None
                }
            } else {
                None
            }
        } else {
            None
        };
        if let Some(contact) = updated_contact {
            self.emit(BackendEvent::ContactInfoLoaded(contact));
        }
        if !chat_updated && superseded.is_empty() {
            return;
        }
        superseded.retain(|old| Some(old) != path.as_ref());
        superseded.sort();
        superseded.dedup();
        if !superseded.is_empty() {
            self.delete_unreferenced_avatars(&superseded);
        }
    }

    fn delete_unreferenced_avatars(&self, candidates: &[PathBuf]) {
        let avatars_dir = self.media_dir.join("avatars");
        let Ok(canonical_root) = std::fs::canonicalize(&avatars_dir) else {
            return;
        };
        let Some(referenced) = self.referenced_avatar_paths() else {
            return;
        };
        let mut to_remove = Vec::new();
        for old in candidates {
            let full = crate::domain::full_avatar_path(old);
            for path in [old.clone(), full] {
                if !to_remove.contains(&path) {
                    to_remove.push(path);
                }
            }
        }
        for path in to_remove {
            let Ok(canonical) = std::fs::canonicalize(&path) else {
                continue;
            };
            if !canonical.starts_with(&canonical_root) {
                continue;
            }
            if referenced.contains(&path) || referenced.contains(&canonical) {
                continue;
            }
            if let Err(error) = std::fs::remove_file(&canonical)
                && error.kind() != std::io::ErrorKind::NotFound
            {
                tracing::warn!(%error, "could not remove superseded avatar file");
            }
        }
    }

    fn referenced_avatar_paths(&self) -> Option<HashSet<PathBuf>> {
        let mut referenced = HashSet::new();
        for filter in [ChatFilter::All, ChatFilter::Archived, ChatFilter::Locked] {
            let chats = self.checked(self.store.list_chats(filter))?;
            for chat in chats {
                if let Some(p) = chat.avatar_path {
                    referenced.insert(crate::domain::full_avatar_path(&p));
                    referenced.insert(p);
                }
            }
        }
        let contacts = self.checked(self.store.list_contacts())?;
        for contact in contacts {
            if let Some(p) = contact.avatar_path {
                referenced.insert(crate::domain::full_avatar_path(&p));
                referenced.insert(p);
            }
        }
        Some(referenced)
    }

    pub fn save_thumbnail(&self, item: &mut MessageItem, bytes: &[u8]) {
        if item.kind.media().is_none() && !matches!(item.kind, crate::domain::MessageKind::Order(_))
        {
            return;
        }
        let path = self
            .media_path(&item.chat_id, &item.id, "jpg")
            .with_extension("thumb.jpg");
        if write_private_atomic(&path, bytes).is_ok() {
            if let Some(media) = item.kind.media_mut() {
                media.thumbnail_path = Some(path);
            } else if let crate::domain::MessageKind::Order(card) = &mut item.kind {
                card.thumbnail_path = Some(path);
            }
        }
    }

    pub fn save_link_preview_thumbnail(&self, item: &mut MessageItem, bytes: &[u8]) {
        let path = self
            .media_path(&item.chat_id, &item.id, "jpg")
            .with_extension("link.jpg");
        if write_private_atomic(&path, bytes).is_ok()
            && let Some(preview) = item.link_preview.as_mut()
        {
            preview.thumbnail_path = Some(path);
        }
    }
}
