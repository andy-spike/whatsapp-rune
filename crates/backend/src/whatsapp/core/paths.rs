use super::*;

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

fn write_private_atomic(
    dir: &std::path::Path,
    dest: &std::path::Path,
    bytes: &[u8],
) -> std::io::Result<()> {
    use std::io::Write;
    static NEXT_TEMP: AtomicU64 = AtomicU64::new(0);
    std::fs::create_dir_all(dir)?;
    let name = dest
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("file");
    let seq = NEXT_TEMP.fetch_add(1, Ordering::Relaxed);
    let temp = dir.join(format!("{name}.{}.{seq}.part", std::process::id()));
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let mut file = options.open(&temp)?;
    let written = file.write_all(bytes).and_then(|()| file.sync_all());
    drop(file);
    let result = written.and_then(|()| std::fs::rename(&temp, dest));
    if result.is_err() {
        let _ = std::fs::remove_file(&temp);
    }
    result
}

impl Core {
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
        self.update_chat(chat, |summary| {
            if summary.avatar_path == path {
                return false;
            }
            summary.avatar_path = path.clone();
            true
        });
        if !chat.as_str().ends_with("@g.us") {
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
                contact.avatar_path = path;
                if self.checked(self.store.upsert_contact(&contact)).is_some() {
                    self.emit(BackendEvent::ContactInfoLoaded(contact));
                }
            }
        }
    }

    pub fn save_thumbnail(&self, item: &mut MessageItem, bytes: &[u8]) {
        if item.kind.media().is_none() && !matches!(item.kind, crate::domain::MessageKind::Order(_))
        {
            return;
        }
        let path = self
            .media_path(&item.chat_id, &item.id, "jpg")
            .with_extension("thumb.jpg");
        if write_private_atomic(&self.media_dir, &path, bytes).is_ok() {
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
        if write_private_atomic(&self.media_dir, &path, bytes).is_ok()
            && let Some(preview) = item.link_preview.as_mut()
        {
            preview.thumbnail_path = Some(path);
        }
    }
}
