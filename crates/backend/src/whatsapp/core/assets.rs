use super::*;

impl Core {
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
        let mut catalog = lock(&self.comment_catalog);
        let changed = catalog.upsert_comment(comment);
        if changed && let Err(error) = catalog.save(&self.cache_dir) {
            tracing::warn!(%error, "could not save the comment catalog");
        }
        changed
    }

    pub fn comments(&self, chat: &ChatId, parent: &MessageId) -> Vec<CommentItem> {
        lock(&self.comment_catalog).comments(chat, parent)
    }

    pub fn comment_counts(&self, chat: &ChatId) -> Vec<(MessageId, usize)> {
        lock(&self.comment_catalog).counts(chat)
    }

    pub fn remove_chat_comments(&self, chat: &ChatId) {
        let changed = {
            let mut catalog = lock(&self.comment_catalog);
            let changed = catalog.remove_chat(chat);
            if changed && let Err(error) = catalog.save(&self.cache_dir) {
                tracing::warn!(%error, "could not save the comment catalog");
            }
            changed
        };
        if changed {
            self.emit(BackendEvent::CommentCountsUpdated {
                chat: chat.clone(),
                counts: Vec::new(),
            });
        }
    }

    pub fn storage_failures(&self) -> u64 {
        self.storage_failures
            .load(std::sync::atomic::Ordering::SeqCst)
    }

    pub fn checked<T>(&self, result: Result<T, StorageError>) -> Option<T> {
        result
            .map_err(|error| {
                self.storage_failures
                    .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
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
        match self.store.load_settings() {
            Ok(settings) => {
                *lock(&self.settings_load_error) = None;
                self.set_settings(settings);
                Ok(())
            }
            Err(error) => Err(error.to_string()),
        }
    }

    pub fn set_settings(&self, settings: AppSettings) {
        if self.checked(self.store.save_settings(&settings)).is_some() {
            *lock(&self.settings) = settings;
        }
        self.emit(BackendEvent::SettingsLoaded(self.settings()));
    }

    pub fn privacy_settings(&self) -> PrivacySettings {
        lock(&self.privacy).clone()
    }

    pub fn set_privacy_settings(&self, settings: PrivacySettings) {
        *lock(&self.privacy) = settings;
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
