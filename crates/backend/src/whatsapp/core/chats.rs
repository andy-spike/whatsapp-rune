use super::*;

fn to_stored_flags(flags: ChatFlags) -> crate::storage::StoredChatFlags {
    crate::storage::StoredChatFlags {
        pinned: flags.pinned,
        muted_until: flags.muted_until,
        archived: flags.archived,
        favorite: flags.favorite,
        locked: flags.locked,
    }
}

fn apply_stored_flags(flags: crate::storage::StoredChatFlags, chat: &mut ChatSummary) {
    ChatFlags {
        pinned: flags.pinned,
        muted_until: flags.muted_until,
        archived: flags.archived,
        favorite: flags.favorite,
        locked: flags.locked,
    }
    .apply(chat);
}

impl Core {
    pub fn delete_chat(&self, chat: &ChatId) -> bool {
        let _guard = lock(&self.writes);
        self.delete_chat_locked(chat)
    }

    pub fn delete_chat_locked(&self, chat: &ChatId) -> bool {
        let removed = self
            .checked(self.store.delete_chat(chat))
            .is_some_and(|(deleted, _)| deleted);
        lock(&self.deleted_chats).insert(chat.clone());
        lock(&self.deferred).remove(chat);
        lock(&self.typing).remove(chat);
        lock(&self.sending).retain(|_, c| c != chat);
        lock(&self.ephemeral).remove_chat(chat);
        lock(&self.pending_reads).remove(chat);
        lock(&self.pending_unreads).remove(chat);
        if removed {
            self.emit(BackendEvent::CommentCountsUpdated {
                chat: chat.clone(),
                counts: Vec::new(),
            });
        }
        removed
    }

    pub fn contact(&self, id: &str) -> Option<ContactInfo> {
        self.checked(self.store.get_contact(&UserId::new(id)))
            .flatten()
    }

    pub fn get_chat(&self, id: &ChatId) -> Option<ChatSummary> {
        self.checked(self.store.get_chat(id)).flatten()
    }

    pub fn get_message(&self, chat: &ChatId, id: &MessageId) -> Option<MessageItem> {
        self.checked(self.store.get_message(chat, id)).flatten()
    }

    pub fn is_message_expired(&self, chat: &ChatId, id: &MessageId) -> bool {
        self.checked(
            self.store
                .is_message_expired(chat, id, self.effective_now()),
        )
        .unwrap_or(false)
    }

    pub fn get_group(&self, id: &ChatId) -> Option<crate::domain::GroupInfo> {
        self.checked(self.store.get_group(id)).flatten()
    }

    pub fn name_of(&self, user: &str) -> String {
        let canonical = self.canonical_str(user);
        self.contact(&canonical)
            .or_else(|| self.contact(user))
            .and_then(|c| c.name.or(c.push_name))
            .unwrap_or_else(|| jid::fallback_name(&canonical))
    }

    pub fn update_contact(&self, user: &str, name: Option<&str>, push_name: Option<&str>) {
        let keep = |new: Option<&str>| new.filter(|s| !s.is_empty()).map(str::to_owned);
        let (name, push_name) = (keep(name), keep(push_name));
        if name.is_none() && push_name.is_none() {
            return;
        }
        let display_name = {
            let _guard = lock(&self.writes);
            let id = UserId::new(user);
            let old = self.contact(user);
            let mut contact = old.clone().unwrap_or_else(|| ContactInfo {
                id: id.clone(),
                name: None,
                push_name: None,
                phone: jid::phone_of(user),
                about: None,
                avatar_path: None,
                username: None,
            });
            contact.name = name.or(contact.name);
            contact.push_name = push_name.or(contact.push_name);
            if old.as_ref() == Some(&contact) {
                return;
            }
            self.checked(self.store.upsert_contact(&contact))
                .map(|_| contact.display_name())
        };
        if let Some(display_name) = display_name {
            self.rename_chat(&ChatId::new(user), &display_name);
        }
    }

    pub fn learn_batch(&self, pairs: &[(Jid, Jid)]) {
        let learned: Vec<(String, String)> = {
            let mut lids = lock(&self.lids);
            let mut learned = Vec::new();
            for (a, b) in pairs {
                if let Some(pair) = lids.learn(a, b).and_then(|lid| {
                    lids.pn_for(&lid)
                        .map(|pn| (lid.clone(), pn.to_owned()))
                }) {
                    learned.push(pair);
                }
            }
            learned
        };
        if learned.is_empty() {
            return;
        }
        let _ = self.checked(self.store.upsert_lid_pn_batch(&learned));
        for (lid, pn) in learned {
            let from = ChatId::new(lid);
            self.merge_chats(&from, &ChatId::new(pn));
        }
    }

    pub fn reconcile_unmerged_lid_chats(&self) {
        let Some(entries) = self.checked(self.store.list_unmerged_lid_pairs()) else {
            return;
        };
        for (lid, pn) in entries {
            if lid.is_empty() || pn.is_empty() {
                continue;
            }
            let from = ChatId::new(lid);
            self.merge_chats(&from, &ChatId::new(pn));
        }
    }

    pub fn update_pushnames_batch(&self, entries: Vec<(String, String)>) {
        let renames = {
            let _guard = lock(&self.writes);
            let mut changed: Vec<ContactInfo> = Vec::new();
            for (user, name) in entries {
                if name.is_empty() {
                    continue;
                }
                let old = self.contact(&user);
                let mut contact = old.clone().unwrap_or_else(|| ContactInfo {
                    id: UserId::new(user.clone()),
                    name: None,
                    push_name: None,
                    phone: jid::phone_of(&user),
                    about: None,
                    avatar_path: None,
                    username: None,
                });
                contact.push_name = Some(name);
                if old.as_ref() == Some(&contact) {
                    continue;
                }
                changed.push(contact);
            }
            if changed.is_empty() {
                return;
            }
            self.checked(self.store.upsert_contacts_batch(&changed))
                .map(|_| {
                    changed
                        .into_iter()
                        .map(|contact| {
                            let name = contact.display_name();
                            (ChatId::new(contact.id.0), name)
                        })
                        .collect::<Vec<_>>()
                })
        };
        if let Some(renames) = renames {
            for (chat_id, display_name) in renames {
                self.rename_chat(&chat_id, &display_name);
            }
        }
    }

    pub fn set_contact_about(&self, user: &str, about: Option<&str>) {
        let about = about
            .map(str::trim)
            .filter(|text| !text.is_empty())
            .map(str::to_owned);
        let updated = {
            let _guard = lock(&self.writes);
            let id = UserId::new(user);
            let old = self.contact(user);
            let mut contact = old.clone().unwrap_or_else(|| ContactInfo {
                id,
                name: None,
                push_name: None,
                phone: jid::phone_of(user),
                about: None,
                avatar_path: None,
                username: None,
            });
            if contact.about == about && old.is_some() {
                return;
            }
            contact.about = about;
            self.checked(self.store.upsert_contact(&contact))
                .map(|_| contact)
        };
        if let Some(contact) = updated {
            self.emit(BackendEvent::ContactInfoLoaded(contact));
        }
    }

    pub fn forget_contact_name(&self, user: &str) {
        let display_name = {
            let _guard = lock(&self.writes);
            let Some(mut contact) = self.contact(user) else {
                return;
            };
            if contact.name.take().is_none() {
                return;
            }
            self.checked(self.store.upsert_contact(&contact))
                .map(|_| contact.display_name())
        };
        if let Some(display_name) = display_name {
            self.rename_chat(&ChatId::new(user), &display_name);
        }
    }

    pub fn move_number(&self, old: &ChatId, new: &ChatId) {
        if old != new {
            self.merge_chats(old, new);
        }
    }

    pub fn rename_chat(&self, chat: &ChatId, title: &str) {
        if title.is_empty() {
            return;
        }
        let chat = self.resolve_merged(chat);
        self.update_chat(&chat, |chat| {
            if chat.title == title {
                return false;
            }
            chat.title = title.to_owned();
            chat.initials = jid::initials(title);
            true
        });
    }

    pub fn blank_chat(&self, id: &ChatId) -> ChatSummary {
        let kind = jid::kind_of(id.as_str());
        let (title, avatar_path) = match kind {
            crate::domain::ChatKind::Group => (self.get_group(id).map(|g| g.subject), None),
            crate::domain::ChatKind::Direct => {
                let contact = self.contact(id.as_str());
                (
                    contact.as_ref().map(|c| c.display_name()),
                    contact.and_then(|c| c.avatar_path),
                )
            }
        };
        let title = title.unwrap_or_else(|| jid::fallback_name(id.as_str()));
        let mut chat = ChatSummary {
            id: id.clone(),
            kind,
            initials: jid::initials(&title),
            title,
            avatar_path,
            last_message_preview: String::new(),
            last_mentions: Vec::new(),
            last_sender: None,
            last_media: None,
            last_message_ts: 0,
            last_message_outgoing: false,
            last_receipt: None,
            unread_count: 0,
            pinned: false,
            muted_until: None,
            archived: false,
            typing_users: Vec::new(),
            ephemeral_expiration: 0,
            pinned_message_id: None,
            pinned_until: None,
            favorite: false,
            locked: false,
            label_ids: Vec::new(),
            notify_for: Default::default(),
            pinned_messages: Vec::new(),
        };
        if kind == crate::domain::ChatKind::Direct && chat.ephemeral_expiration == 0 {
            let own_default = {
                let secs = self.default_disappearing_secs();
                (secs > 0).then_some(secs)
            };
            let contact_default = self
                .checked(
                    self.store
                        .get_contact_disappearing_default(&UserId::new(id.as_str())),
                )
                .flatten()
                .map(|(duration, _)| duration)
                .filter(|&d| d > 0);
            if let Some(duration) = own_default.or(contact_default) {
                chat.ephemeral_expiration = duration;
            }
        }
        if let Some(stored) = self
            .checked(self.store.get_deferred_chat_flags(id))
            .flatten()
        {
            apply_stored_flags(stored, &mut chat);
        }
        if let Some(flags) = lock(&self.deferred).get(id).copied() {
            flags.apply(&mut chat);
        }
        if !chat.favorite
            && self
                .checked(self.store.list_favorite_chat_ids())
                .is_some_and(|ids| ids.contains(id))
        {
            chat.favorite = true;
        }
        chat
    }

    pub fn peek_deferred(&self, id: &ChatId) -> Option<ChatFlags> {
        lock(&self.deferred).get(id).copied()
    }

    pub fn clear_deferred(&self, id: &ChatId) {
        lock(&self.deferred).remove(id);
    }

    pub fn add_joined_groups(&self, groups: Vec<(ChatId, Option<String>)>) -> usize {
        let missing: Vec<(ChatId, Option<String>)> = groups
            .into_iter()
            .filter(|(id, _)| self.lacks_chat(id))
            .collect();
        let joined_at = if missing.len() <= RECENT_JOIN_LIMIT {
            now()
        } else {
            0
        };
        missing
            .into_iter()
            .filter(|(id, subject)| self.add_joined_group(id, subject.clone(), joined_at))
            .count()
    }

    pub fn add_joined_group(&self, id: &ChatId, subject: Option<String>, joined_at: i64) -> bool {
        let _guard = lock(&self.writes);
        if !self.lacks_chat(id) {
            return false;
        }
        let mut chat = self.blank_chat(id);
        if let Some(subject) = subject.filter(|s| !s.is_empty()) {
            chat.initials = jid::initials(&subject);
            chat.title = subject;
        }
        chat.last_message_ts = joined_at;
        if self
            .checked(self.store.upsert_chat_clearing_deferred(&chat))
            .is_none()
        {
            return false;
        }
        lock(&self.deferred).remove(id);
        self.emit_chat(chat);
        true
    }

    pub fn lacks_chat(&self, id: &ChatId) -> bool {
        !lock(&self.deleted_chats).contains(id)
            && matches!(self.checked(self.store.get_chat(id)), Some(None))
    }

    pub fn update_chat(&self, id: &ChatId, change: impl FnOnce(&mut ChatSummary) -> bool) {
        let id = self.resolve_merged(id);
        let _guard = lock(&self.writes);
        let Some(Some(mut chat)) = self.checked(self.store.get_chat(&id)) else {
            return;
        };
        if change(&mut chat) && self.checked(self.store.upsert_chat(&chat)).is_some() {
            self.emit_chat(chat);
        }
    }

    pub fn set_chat_ephemeral(&self, id: &ChatId, secs: u32) {
        let id = self.resolve_merged(id);
        let mut updated = None;
        {
            let _guard = lock(&self.writes);
            match self.checked(self.store.get_chat(&id)) {
                Some(Some(mut chat)) => {
                    if chat.ephemeral_expiration != secs
                        && self.checked(self.store.set_chat_ephemeral(&id, secs)) == Some(true)
                    {
                        chat.ephemeral_expiration = secs;
                        updated = Some(chat);
                    }
                }
                Some(None) => {
                    let mut chat = self.blank_chat(&id);
                    chat.ephemeral_expiration = secs;
                    if self
                        .checked(self.store.upsert_chat_clearing_deferred(&chat))
                        .is_some()
                    {
                        lock(&self.deferred).remove(&id);
                        updated = Some(chat);
                    }
                }
                None => {}
            }
        }
        if let Some(chat) = updated {
            self.emit_chat(chat);
        }
    }

    pub fn pin_chat_message(
        &self,
        id: &ChatId,
        message_id: &MessageId,
        duration_secs: u32,
        at: i64,
    ) {
        let id = self.resolve_merged(id);
        let until = (duration_secs > 0).then(|| at.saturating_add(i64::from(duration_secs)));
        self.update_chat(&id, |chat| {
            chat.pinned_messages.retain(|pin| pin.active(at));
            chat.pinned_messages
                .retain(|pin| &pin.message_id != message_id);
            chat.pinned_messages.push(crate::domain::ChatPin {
                message_id: message_id.clone(),
                pinned_at: at,
                pinned_until: until,
            });
            while chat.pinned_messages.len() > 4 {
                let oldest = chat
                    .pinned_messages
                    .iter()
                    .enumerate()
                    .min_by_key(|(_, pin)| (pin.pinned_at, pin.message_id.as_str()))
                    .map(|(index, _)| index)
                    .unwrap_or(0);
                chat.pinned_messages.remove(oldest);
            }
            chat.sync_legacy_pin();
            true
        });
    }

    pub fn unpin_chat_message(&self, id: &ChatId, message_id: &MessageId) {
        let id = self.resolve_merged(id);
        self.update_chat(&id, |chat| {
            let before = chat.pinned_messages.len();
            let had_legacy = chat.pinned_message_id.as_ref() == Some(message_id);
            chat.remove_pin(message_id);
            before != chat.pinned_messages.len() || had_legacy
        });
    }

    pub fn set_chat_notify_for(&self, id: &ChatId, notify_for: crate::domain::ChatNotify) {
        let id = self.resolve_merged(id);
        self.update_chat(&id, |chat| {
            if chat.notify_for == notify_for {
                return false;
            }
            chat.notify_for = notify_for;
            true
        });
    }

    pub fn clear_deferred_favorites(&self) {
        let mut deferred = lock(&self.deferred);
        deferred.retain(|_, flags| {
            flags.favorite = None;
            flags.pinned.is_some()
                || flags.muted_until.is_some()
                || flags.archived.is_some()
                || flags.locked.is_some()
        });
    }

    pub fn set_flags(&self, id: &ChatId, flags: ChatFlags) {
        let id = self.resolve_merged(id);
        {
            let _guard = lock(&self.writes);
            if let Some(None) = self.checked(self.store.get_chat(&id)) {
                let stored = to_stored_flags(flags);
                let _ = self.checked(self.store.save_deferred_chat_flags(&id, &stored));
                if let Some(favorite) = flags.favorite {
                    let _ = self.checked(self.store.set_chat_favorite(&id, favorite));
                }
                let mut deferred = lock(&self.deferred);
                let entry = deferred.entry(id.clone()).or_default();
                entry.pinned = flags.pinned.or(entry.pinned);
                entry.muted_until = flags.muted_until.or(entry.muted_until);
                entry.archived = flags.archived.or(entry.archived);
                entry.favorite = flags.favorite.or(entry.favorite);
                entry.locked = flags.locked.or(entry.locked);
                return;
            }
        }
        self.update_chat(&id, |chat| {
            flags.apply(chat);
            if let Some(favorite) = flags.favorite {
                let _ = self.checked(self.store.set_chat_favorite(&id, favorite));
            }
            true
        });
    }

    pub fn set_chat_favorite(&self, id: &ChatId, favorite: bool) {
        let id = self.resolve_merged(id);
        let mut updated = None;
        {
            let _guard = lock(&self.writes);
            match self.checked(self.store.get_chat(&id)) {
                Some(Some(mut chat)) => {
                    if chat.favorite != favorite
                        && self.checked(self.store.set_chat_favorite(&id, favorite)) == Some(true)
                    {
                        chat.favorite = favorite;
                        updated = Some(chat);
                    }
                }
                Some(None) => {
                    let stored = crate::storage::StoredChatFlags {
                        favorite: Some(favorite),
                        ..Default::default()
                    };
                    let _ = self.checked(self.store.save_deferred_chat_flags(&id, &stored));
                    let _ = self.checked(self.store.set_chat_favorite(&id, favorite));
                    let mut deferred = lock(&self.deferred);
                    deferred.entry(id.clone()).or_default().favorite = Some(favorite);
                }
                None => {}
            }
        }
        if let Some(chat) = updated {
            self.emit_chat(chat);
        }
    }

    pub fn set_chat_locked(&self, id: &ChatId, locked: bool) {
        let id = self.resolve_merged(id);
        let mut updated = None;
        {
            let _guard = lock(&self.writes);
            match self.checked(self.store.get_chat(&id)) {
                Some(Some(mut chat)) => {
                    if chat.locked != locked
                        && self.checked(self.store.set_chat_locked(&id, locked)) == Some(true)
                    {
                        chat.locked = locked;
                        updated = Some(chat);
                    }
                }
                Some(None) => {
                    let stored = crate::storage::StoredChatFlags {
                        locked: Some(locked),
                        ..Default::default()
                    };
                    let _ = self.checked(self.store.save_deferred_chat_flags(&id, &stored));
                    let mut deferred = lock(&self.deferred);
                    deferred.entry(id.clone()).or_default().locked = Some(locked);
                }
                None => {}
            }
        }
        if let Some(chat) = updated {
            self.emit_chat(chat);
        }
    }

    pub fn refresh_chat(&self, id: &ChatId) {
        if let Some(chat) = self.get_chat(id) {
            self.emit_chat(chat);
        }
    }

    pub fn refresh_all_chats(&self) {
        let mut seen = HashSet::new();
        let mut chats = Vec::new();
        for filter in [ChatFilter::All, ChatFilter::Archived, ChatFilter::Locked] {
            if let Some(list) = self.checked(self.store.list_chats(filter)) {
                for chat in list {
                    if seen.insert(chat.id.clone()) {
                        chats.push(chat);
                    }
                }
            }
        }
        for chat in chats {
            self.emit_chat(chat);
        }
    }

    pub fn labels(&self) -> Vec<ChatLabel> {
        self.checked(self.store.list_labels()).unwrap_or_default()
    }

    pub fn emit_labels(&self) {
        self.emit(BackendEvent::LabelsLoaded(self.labels()));
    }

    pub fn typing_names(&self, chat: &ChatId) -> Vec<String> {
        let mut names: Vec<String> = lock(&self.typing)
            .get(chat)
            .map(|users| users.values().cloned().collect())
            .unwrap_or_default();
        names.sort();
        names
    }

    pub fn canonicalize_mentions(&self, mentions: &mut [Mention]) {
        let lids = lock(&self.lids);
        for mention in mentions {
            let Some(raw) = mention
                .user
                .as_ref()
                .map(UserId::as_str)
                .or(mention.wire.as_deref())
            else {
                continue;
            };
            let canonical = lids.canonical_str(raw);
            mention.user = Some(UserId::new(canonical));
        }
    }

    pub fn canonicalize_message(&self, message: &mut MessageItem) {
        self.canonicalize_mentions(&mut message.mentions);
        if message.outgoing {
            return;
        }
        let raw = message.sender_id.as_str().to_owned();
        let canonical = self.canonical_str(&raw);
        let raw_user = raw.split('@').next().unwrap_or_default();
        if message.sender_name.is_empty() || message.sender_name == raw_user {
            message.sender_name = self.name_of(&raw);
        }
        message.sender_id = UserId::new(canonical);
    }

    pub fn emit_chat(&self, mut chat: ChatSummary) {
        chat.typing_users = self.typing_names(&chat.id);
        self.canonicalize_mentions(&mut chat.last_mentions);
        self.emit(BackendEvent::ChatUpserted(chat));
    }

    pub fn load_chats(&self, filter: ChatFilter) {
        if let Some(mut chats) = self.checked(self.store.list_chats(filter.clone())) {
            for chat in &mut chats {
                chat.typing_users = self.typing_names(&chat.id);
                self.canonicalize_mentions(&mut chat.last_mentions);
            }
            self.emit(BackendEvent::ChatsLoaded { filter, chats });
        }
    }

    pub fn set_presence(&self, chat: &ChatId, user: &UserId, state: PresenceState) {
        let name = self.name_of(user.as_str());
        {
            let mut typing = lock(&self.typing);
            let users = typing.entry(chat.clone()).or_default();
            if matches!(state, PresenceState::Composing | PresenceState::Recording) {
                users.insert(user.clone(), name.clone());
            } else {
                users.remove(user);
            }
            if users.is_empty() {
                typing.remove(chat);
            }
        }
        self.emit(BackendEvent::PresenceChanged {
            chat: chat.clone(),
            user: user.clone(),
            name: Some(name),
            state,
        });
    }

    pub fn stopped_typing(&self, chat: &ChatId, user: &UserId) {
        let was_typing = lock(&self.typing)
            .get(chat)
            .is_some_and(|users| users.contains_key(user));
        if was_typing {
            self.set_presence(chat, user, PresenceState::Unavailable);
        }
    }

    pub fn refresh_preview(&self, chat: &ChatId) {
        let chat = self.resolve_merged(chat);
        self.update_chat(&chat, |summary| {
            let Some(newest) = self.checked(self.store.list_messages(&chat, None, 1)) else {
                return false;
            };
            match newest.last() {
                Some(message) => set_last(summary, message),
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
            true
        });
    }

    pub fn emit_message(&self, chat: &ChatId, id: &MessageId) {
        if let Some(mut message) = self.get_message(chat, id) {
            self.canonicalize_message(&mut message);
            self.emit(BackendEvent::MessageUpserted(message));
        }
    }

    pub fn emit_message_and_preview(&self, chat: &ChatId, id: &MessageId) {
        self.emit_message(chat, id);
        self.refresh_preview(chat);
    }
}
