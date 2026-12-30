use super::*;

pub const MEDIA_CACHE_MAX_BYTES: u64 = 512 * 1024 * 1024;

impl Core {
    pub fn migrate_legacy_comments(&self) {
        if !CommentCatalog::file_path(&self.cache_dir).is_file() {
            return;
        }
        let catalog = CommentCatalog::load(&self.cache_dir);
        let mut all_ok = true;
        for thread in catalog.threads {
            for comment in thread.comments {
                if self
                    .checked(self.store.upsert_community_comment(&comment))
                    .is_none()
                {
                    all_ok = false;
                }
            }
        }
        if all_ok {
            CommentCatalog::wipe(&self.cache_dir);
        }
    }

    pub fn prune_media_cache(&self, max_bytes: u64) -> usize {
        let Some(irreplaceable) = self.checked(self.store.irreplaceable_media_paths()) else {
            return 0;
        };
        let mut keep: HashSet<PathBuf> = irreplaceable.into_iter().collect();
        let since = self
            .effective_now()
            .saturating_sub(crate::domain::STATUS_TTL_SECS);
        let Some(statuses) = self.checked(self.store.list_statuses_unpruned(0)) else {
            return 0;
        };
        let Some(archived) = self.checked(self.store.list_archived_own_statuses(since)) else {
            return 0;
        };
        for status in statuses.into_iter().chain(archived) {
            let media = match &status.content {
                crate::domain::StatusContent::Image { media, .. }
                | crate::domain::StatusContent::Video { media, .. } => Some(media),
                crate::domain::StatusContent::Text { .. } => None,
            };
            if let Some(media) = media {
                if let Some(path) = &media.local_path {
                    keep.insert(path.clone());
                }
                if let Some(path) = &media.thumbnail_path {
                    keep.insert(path.clone());
                }
            }
        }
        for entry in StickerCatalog::load(&self.cache_dir).entries {
            if !entry.path.as_os_str().is_empty() {
                keep.insert(entry.path);
            }
        }
        let removed = match crate::media::prune_cache_paths(
            &self.cache_dir,
            max_bytes,
            &|path| keep.contains(path),
        ) {
            Ok(removed) => removed,
            Err(error) => {
                tracing::warn!(%error, "media cache prune failed");
                return 0;
            }
        };
        let count = removed.len();
        for path in removed {
            crate::media::remove_video_posters_for(&self.cache_dir, &path);
            let affected = {
                let _guard = lock(&self.writes);
                self.checked(self.store.clear_media_path_returning(&path))
            };
            let Some(affected) = affected else {
                continue;
            };
            for (chat, id) in affected {
                if let Some(msg) = self.get_message(&chat, &id)
                    && let Some(media) = msg.kind.media().cloned()
                {
                    self.emit(BackendEvent::MediaUpdated {
                        chat,
                        message_id: id,
                        media,
                    });
                }
            }
        }
        count
    }

    pub fn sticker_entries(&self) -> Vec<StickerEntry> {
        lock(&self.sticker_catalog).entries()
    }

    pub fn update_sticker_catalog(&self, update: impl FnOnce(&mut StickerCatalog) -> bool) -> bool {
        let entries = {
            let mut catalog = lock(&self.sticker_catalog);
            if !update(&mut catalog) {
                return false;
            }
            if let Err(error) = catalog.save(&self.cache_dir) {
                tracing::warn!(%error, "could not save the sticker catalog");
            }
            catalog.entries()
        };
        self.emit(BackendEvent::StickersLoaded(entries));
        true
    }

    pub fn upsert_comment(&self, comment: CommentItem) -> bool {
        self.checked(self.store.upsert_community_comment(&comment))
            .unwrap_or(false)
    }

    pub fn comments(&self, chat: &ChatId, parent: &MessageId) -> Vec<CommentItem> {
        self.checked(self.store.list_community_comments(chat, parent))
            .unwrap_or_default()
    }

    pub fn comment_counts(&self, chat: &ChatId) -> Vec<(MessageId, usize)> {
        self.checked(self.store.count_community_comments(chat))
            .unwrap_or_default()
    }

    #[allow(dead_code)]
    pub fn remove_chat_comments(&self, chat: &ChatId) {
        let deleted = self
            .checked(self.store.delete_community_comments_for_chat(chat))
            .unwrap_or(0);
        if deleted > 0 {
            self.emit(BackendEvent::CommentCountsUpdated {
                chat: chat.clone(),
                counts: Vec::new(),
            });
        }
    }

    #[cfg(test)]
    pub fn storage_failures(&self) -> u64 {
        self.storage_failures
            .load(std::sync::atomic::Ordering::SeqCst)
    }

    pub fn checked<T>(&self, result: Result<T, StorageError>) -> Option<T> {
        result
            .map_err(|error| {
                self.record_storage_failure();
                tracing::warn!(%error, "storage operation failed");
                self.error(None, "Could not access the local database");
            })
            .ok()
    }

    pub fn settings(&self) -> AppSettings {
        lock(&self.settings).clone()
    }

    pub fn channels(&self) -> Vec<ChannelSummary> {
        lock(&self.channels).clone()
    }

    pub fn set_channels(&self, channels: Vec<ChannelSummary>) {
        *lock(&self.channels) = channels;
    }

    pub fn channel_posts(&self, channel: &ChatId) -> Vec<ChannelPost> {
        lock(&self.channel_posts)
            .get(channel)
            .cloned()
            .unwrap_or_default()
    }

    pub fn set_channel_posts(&self, channel: &ChatId, posts: Vec<ChannelPost>) {
        lock(&self.channel_posts).insert(channel.clone(), posts);
    }

    pub fn merge_channel_posts(&self, channel: &ChatId, posts: Vec<ChannelPost>) {
        let mut cache = lock(&self.channel_posts);
        let entry = cache.entry(channel.clone()).or_default();
        for post in posts {
            if let Some(existing) = entry
                .iter_mut()
                .find(|existing| existing.server_id == post.server_id)
            {
                *existing = post;
            } else {
                entry.push(post);
            }
        }
        entry.sort_by_key(|post| (post.timestamp, post.server_id));
    }

    pub fn remove_channel_posts(&self, channel: &ChatId) {
        lock(&self.channel_posts).remove(channel);
    }

    pub fn remember_incoming_call(&self, call_id: String, incoming: IncomingCall) {
        let mut pending = lock(&self.incoming_calls);
        if pending.len() >= 16
            && !pending.contains_key(&call_id)
            && let Some(oldest) = pending.keys().next().cloned()
        {
            pending.remove(&oldest);
        }
        pending.insert(call_id, incoming);
    }

    #[allow(dead_code)]
    pub fn get_incoming_call(&self, call_id: &str) -> Option<IncomingCall> {
        lock(&self.incoming_calls).get(call_id).cloned()
    }

    pub fn take_incoming_call(&self, call_id: &str) -> Option<IncomingCall> {
        lock(&self.incoming_calls).remove(call_id)
    }

    pub fn take_all_incoming_calls(&self) -> Vec<String> {
        let mut pending = lock(&self.incoming_calls);
        let call_ids: Vec<String> = pending.keys().cloned().collect();
        pending.clear();
        call_ids
    }

    pub fn settings_load_error(&self) -> Option<String> {
        lock(&self.settings_load_error).clone()
    }

    pub fn reload_settings(&self) -> Result<(), String> {
        let loaded = {
            let _guard = lock(&self.writes);
            match self.store.load_settings() {
                Ok(settings) => {
                    *lock(&self.settings) = settings.clone();
                    *lock(&self.settings_load_error) = None;
                    Ok(settings)
                }
                Err(error) => Err(error.to_string()),
            }
        };
        match loaded {
            Ok(settings) => {
                lock(&self.privacy).default_disappearing_secs = settings.default_disappearing_secs;
                self.emit(BackendEvent::SettingsLoaded(settings));
                Ok(())
            }
            Err(error) => Err(error),
        }
    }

    pub fn set_settings(&self, settings: AppSettings) {
        let guard = lock(&self.writes);
        if lock(&self.settings_load_error).is_some() {
            drop(guard);
            tracing::warn!("ignoring settings save while initial settings failed to load");
            return;
        }
        let result = self.store.save_settings(&settings);
        if result.is_ok() {
            *lock(&self.settings) = settings;
        }
        let snapshot = self.settings();
        drop(guard);
        let _ = self.checked(result);
        self.emit(BackendEvent::SettingsLoaded(snapshot));
    }

    pub fn update_settings(&self, mutate: impl FnOnce(&mut AppSettings) -> bool) -> bool {
        let guard = lock(&self.writes);
        if lock(&self.settings_load_error).is_some() {
            drop(guard);
            tracing::warn!("ignoring settings save while initial settings failed to load");
            return false;
        }
        let mut next = lock(&self.settings).clone();
        if !mutate(&mut next) {
            return false;
        }
        let result = self.store.save_settings(&next);
        let saved = result.is_ok();
        if saved {
            *lock(&self.settings) = next;
        }
        let snapshot = self.settings();
        drop(guard);
        let _ = self.checked(result);
        self.emit(BackendEvent::SettingsLoaded(snapshot));
        saved
    }

    pub fn privacy_settings(&self) -> PrivacySettings {
        lock(&self.privacy).clone()
    }

    pub fn set_privacy_settings(&self, settings: PrivacySettings) {
        *lock(&self.privacy) = settings;
    }

    pub fn default_disappearing_secs(&self) -> u32 {
        lock(&self.privacy).default_disappearing_secs
    }

    pub fn set_default_disappearing_secs(&self, secs: u32) {
        let next = {
            let mut privacy = lock(&self.privacy);
            privacy.default_disappearing_secs = secs;
            privacy.clone()
        };
        self.update_settings(|s| {
            if s.default_disappearing_secs == secs {
                return false;
            }
            s.default_disappearing_secs = secs;
            true
        });
        self.emit(BackendEvent::PrivacySettingsLoaded(next));
    }

    pub fn own(&self) -> Own {
        lock(&self.own).clone()
    }

    pub fn own_username(&self) -> Option<String> {
        lock(&self.own_username).clone()
    }

    pub fn set_own_username(&self, username: Option<String>) {
        *lock(&self.own_username) = username
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty());
    }

    pub fn own_status_meta(&self) -> OwnStatusMeta {
        lock(&self.own_status).clone()
    }

    pub fn set_own_status_meta(&self, meta: OwnStatusMeta) {
        *lock(&self.own_status) = meta;
    }

    pub fn set_own(&self, pn: Option<&Jid>, lid: Option<&Jid>) {
        let own_id = {
            let mut own = lock(&self.own);
            if let Some(pn) = pn {
                own.pn = Some(pn.to_non_ad_string());
            }
            if let Some(lid) = lid {
                own.lid = Some(lid.to_non_ad_string());
            }
            own.id()
        };
        if let (Some(pn), Some(lid)) = (pn, lid) {
            self.learn(pn, lid);
        }
        if !own_id.is_empty() {
            self.emit(BackendEvent::OwnUserLoaded(UserId::new(own_id)));
        }
    }
}
