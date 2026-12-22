use std::rc::Rc;

use super::*;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum NavSection {
    #[default]
    Chats,
    Calls,
    Status,
    Channels,
    Communities,
    Media,
}

impl NavSection {
    pub fn label(self) -> &'static str {
        match self {
            Self::Chats => "Chats",
            Self::Calls => "Calls",
            Self::Status => "Status",
            Self::Channels => "Channels",
            Self::Communities => "Communities",
            Self::Media => "Media",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            Self::Chats => "All of your conversations",
            Self::Calls => {
                "Recent voice and video calls will appear here once calls are available."
            }
            Self::Status => {
                "Share updates that disappear after 24 hours. Status updates will appear here."
            }
            Self::Channels => {
                "Follow channels for updates from people and organizations you care about."
            }
            Self::Communities => "Stay connected with communities and their announcement groups.",
            Self::Media => {
                "Photos, videos, documents and links shared across all of your chats."
            }
        }
    }
}

impl AppUiState {
    pub(crate) fn prefetch_top_chats(&mut self) {
        let wanted: Vec<ChatId> = self
            .chat_list
            .chats
            .iter()
            .filter(|c| !c.archived && !c.locked)
            .take(PREFETCH_CHATS)
            .filter(|c| !self.chat.history_loaded.contains(&c.id))
            .filter(|c| !self.chat.history_prefetched.contains(&c.id))
            .map(|c| c.id.clone())
            .collect();
        for chat in wanted {
            self.chat.history_prefetched.insert(chat.clone());
            self.dispatch(UiCommand::LoadMessages {
                chat,
                before: None,
                limit: DEFAULT_MESSAGE_PAGE_SIZE,
            });
        }
    }

    pub fn nav_to(&mut self, section: NavSection) {
        if section == NavSection::Media {
            self.open_global_media();
            return;
        }
        if self.media_view.is_open() {
            self.close_global_media();
        }
        self.chat_list.nav_section = section;
        if section == NavSection::Calls {
            self.calls_step(CallEvent::MarkMissedSeen);
            self.dispatch(UiCommand::LoadCallLogs);
        } else if section == NavSection::Communities {
            self.dispatch(UiCommand::LoadCommunities);
        } else if section == NavSection::Status {
            self.dispatch(UiCommand::LoadStatuses);
        } else if section == NavSection::Channels
            && !self.channels.load.is_loaded()
            && !self.channels.load.is_loading()
        {
            self.request_channels();
        }
    }

    pub fn go_to_chats(&mut self) {
        if self.media_view.is_open() {
            self.close_global_media();
        }
        self.chat_list.nav_section = NavSection::Chats;
        if matches!(
            self.chat_list.filter,
            ChatFilter::Archived | ChatFilter::Locked
        ) {
            let _ = self.labels.lock_access.step(LockAccessEvent::Lock);
            self.chat_list.filter = ChatFilter::All;
            if self
                .chat_list
                .chats
                .iter()
                .all(|c| c.archived || c.locked)
            {
                self.dispatch(UiCommand::LoadChats {
                    filter: ChatFilter::All,
                });
            }
        }
    }

    pub fn set_chat_filter(&mut self, filter: ChatFilter) {
        if self.chat_list.filter == filter {
            return;
        }
        if filter != ChatFilter::Locked {
            self.lock_chat_access();
        }
        let needs_load = self.chat_list.chats.is_empty()
            || matches!(filter, ChatFilter::Archived | ChatFilter::Locked);
        self.chat_list.filter = filter.clone();
        match &filter {
            ChatFilter::Label(label_id) => {
                self.label_messages_step(LabelMessagesEvent::Select {
                    label_id: label_id.clone(),
                });
            }
            _ => {
                self.label_messages_step(LabelMessagesEvent::Clear);
                if self.starred.label().is_some() {
                    self.close_starred();
                }
            }
        }
        if needs_load {
            self.dispatch(UiCommand::LoadChats {
                filter: self.chat_list.filter.clone(),
            });
        }
    }

    pub fn toggle_archived_chats(&mut self) {
        self.chat_list.nav_section = NavSection::Chats;
        let _ = self.labels.lock_access.step(LockAccessEvent::Lock);
        let filter = if self.chat_list.filter == ChatFilter::Archived {
            ChatFilter::All
        } else {
            ChatFilter::Archived
        };
        self.chat_list.filter = filter.clone();
        self.dispatch(UiCommand::LoadChats { filter });
    }

    pub fn chat_by_id(&self, id: &ChatId) -> Option<&ChatSummary> {
        self.chat_by_str(id.as_str())
    }

    pub fn chat_by_str(&self, id: &str) -> Option<&ChatSummary> {
        let index = self.chat_list.chat_index_of(id)?;
        self.chat_list.chats.get(index)
    }

    pub fn chat_mut(&mut self, chat_id: &ChatId) -> Option<&mut ChatSummary> {
        let index = self.chat_list.chat_index_of(chat_id.as_str())?;
        self.bump_chats_version();
        self.chat_list.chats.get_mut(index)
    }

    pub fn sort_chats(&mut self) {
        if !self
            .chat_list
            .chats
            .is_sorted_by(|a, b| a.sort_key() <= b.sort_key())
        {
            self.chat_list
                .chats
                .sort_by(|a, b| a.sort_key().cmp(&b.sort_key()));
            self.bump_chats_version();
        }
        self.chat_list.rebuild_chat_index();
    }

    pub fn pin_message(&mut self, chat: &ChatId, id: &MessageId, duration_secs: u32) {
        let now = crate::ui::format::now_ts();
        if let Some(summary) = self.chat_mut(chat) {
            summary.pinned_messages.retain(|pin| pin.active(now));
            summary
                .pinned_messages
                .retain(|pin| &pin.message_id != id);
            summary.pinned_messages.push(crate::domain::ChatPin {
                message_id: id.clone(),
                pinned_at: now,
                pinned_until: (duration_secs > 0)
                    .then(|| now.saturating_add(i64::from(duration_secs))),
            });
            while summary.pinned_messages.len() > 4 {
                let oldest = summary
                    .pinned_messages
                    .iter()
                    .enumerate()
                    .min_by_key(|(_, pin)| (pin.pinned_at, pin.message_id.as_str()))
                    .map(|(index, _)| index)
                    .unwrap_or(0);
                summary.pinned_messages.remove(oldest);
            }
            summary.sync_legacy_pin();
        }
        self.dispatch(UiCommand::PinMessage {
            chat: chat.clone(),
            message_id: id.clone(),
            duration_secs,
        });
    }

    pub fn unpin_message(&mut self, chat: &ChatId, id: &MessageId) {
        if let Some(summary) = self.chat_mut(chat) {
            summary.remove_pin(id);
        }
        self.dispatch(UiCommand::UnpinMessage {
            chat: chat.clone(),
            message_id: id.clone(),
        });
    }

    pub fn set_pinned(&mut self, chat: &ChatId, pinned: bool) {
        if let Some(c) = self.chat_mut(chat) {
            c.pinned = pinned;
        }
        self.sort_chats();
        self.dispatch(UiCommand::SetPinned {
            chat: chat.clone(),
            pinned,
        });
    }

    pub fn set_muted(&mut self, chat: &ChatId, until: Option<i64>) {
        if let Some(c) = self.chat_mut(chat) {
            c.muted_until = until;
        }
        self.dispatch(UiCommand::SetMuted {
            chat: chat.clone(),
            until,
        });
    }

    pub fn set_archived(&mut self, chat: &ChatId, archived: bool) {
        if let Some(c) = self.chat_mut(chat) {
            c.archived = archived;
        }
        self.dispatch(UiCommand::SetArchived {
            chat: chat.clone(),
            archived,
        });
    }

    pub fn set_favorite(&mut self, chat: &ChatId, favorite: bool) {
        if let Some(c) = self.chat_mut(chat) {
            c.favorite = favorite;
        }
        self.bump_chats_version();
        self.dispatch(UiCommand::SetFavorite {
            chat: chat.clone(),
            favorite,
        });
    }

    pub fn set_locked(&mut self, chat: &ChatId, locked: bool) {
        if let Some(c) = self.chat_mut(chat) {
            c.locked = locked;
        }
        self.bump_chats_version();
        self.dispatch(UiCommand::SetChatLocked {
            chat: chat.clone(),
            locked,
        });
    }

    pub fn mark_chat_read(&mut self, id: &ChatId) {
        self.chat_list.manually_marked_unread.remove(id);
        if let Some(c) = self.chat_mut(id) {
            c.unread_count = 0;
        }
        self.dispatch(UiCommand::MarkRead { chat: id.clone() });
    }

    pub fn mark_chat_unread(&mut self, id: &ChatId) {
        self.chat_list.manually_marked_unread.insert(id.clone());
        self.dispatch(UiCommand::MarkUnread { chat: id.clone() });
    }

    pub(crate) fn bump_chats_version(&mut self) {
        self.chat_list.chats_version = self.chat_list.chats_version.wrapping_add(1);
    }

    pub(crate) fn chat_list_counts(&self) -> ChatListCounts {
        let len = self.chat_list.chats.len();
        let cached = *self.chat_list.counts_cache.borrow();
        if let Some(counts) = cached
            && counts.version == self.chat_list.chats_version
            && counts.len == len
        {
            return counts;
        }
        let now = crate::ui::format::now_ts();
        let mut counts = ChatListCounts {
            version: self.chat_list.chats_version,
            len,
            ..ChatListCounts::default()
        };
        for chat in &self.chat_list.chats {
            if chat.locked {
                counts.locked_chats += 1;
            }
            if chat.archived && !chat.locked {
                counts.archived_chats += 1;
                if chat.unread_count > 0 {
                    counts.archived_unread += 1;
                }
            }
            if ChatFilter::Unread.matches(chat) {
                counts.unread_chats += 1;
            }
            if !chat.archived && !chat.locked && !chat.is_muted(now) {
                counts.total_unread = counts.total_unread.saturating_add(chat.unread_count);
            }
        }
        *self.chat_list.counts_cache.borrow_mut() = Some(counts);
        counts
    }

    pub fn total_unread(&self) -> u32 {
        self.chat_list_counts().total_unread
    }

    pub(crate) fn unread_chat_count(&self) -> usize {
        self.chat_list_counts().unread_chats
    }

    pub(crate) fn archived_chat_count(&self) -> usize {
        self.chat_list_counts().archived_chats
    }

    pub(crate) fn archived_unread_count(&self) -> usize {
        self.chat_list_counts().archived_unread
    }

    pub(crate) fn locked_chat_count(&self) -> usize {
        self.chat_list_counts().locked_chats
    }

    pub(crate) fn on_chat_merged(&mut self, from: ChatId, into: ChatSummary) {
        self.chat_list.chats.retain(|c| c.id != from);
        self.chat.timeline_rows_cache.borrow_mut().take();
        let into_id = into.id.clone();
        upsert_chat_vec(&mut self.chat_list.chats, into);
        self.sort_chats();
        self.bump_chats_version();

        if let Some(old_msgs) = self.chat.messages.remove(&from) {
            let entry = self.chat.messages.entry(into_id.clone()).or_default();
            for mut msg in old_msgs {
                msg.chat_id = into_id.clone();
                upsert_message_vec(entry, msg);
            }
            entry.sort_by_key(MessageItem::cursor);
        }
        let from_messages_version = self.chat.messages_version.remove(&from).unwrap_or(0);
        let into_messages_version = self
            .chat
            .messages_version
            .entry(into_id.clone())
            .or_insert(0);
        *into_messages_version = into_messages_version
            .wrapping_add(1)
            .wrapping_add(from_messages_version);

        for set in [
            &mut self.chat.history_loaded,
            &mut self.chat.viewing_around,
            &mut self.chat_list.manually_marked_unread,
            &mut self.chat.fetching_remote_history,
            &mut self.chat.remote_history_exhausted,
        ] {
            if set.remove(&from) {
                set.insert(into_id.clone());
            }
        }
        if let Some(hm) = self.chat.has_more.remove(&from) {
            self.chat.has_more.entry(into_id.clone()).or_insert(hm);
        }
        self.chat.loading_older.remove(&from);

        self.media.video_playback.rebind_chat(&from, &into_id);
        self.media.inline_gif_cache.rebind_chat(&from, &into_id);
        if self
            .media
            .inline_gif_attempted
            .iter()
            .any(|(c, _, _)| c == &from)
        {
            let moved: Vec<(MessageId, PathBuf)> = self
                .media
                .inline_gif_attempted
                .iter()
                .filter(|(c, _, _)| c == &from)
                .map(|(_, message_id, path)| (message_id.clone(), path.clone()))
                .collect();
            for (message_id, path) in moved {
                self.media
                    .inline_gif_attempted
                    .insert((into_id.clone(), message_id, path));
            }
            self.media
                .inline_gif_attempted
                .retain(|(c, _, _)| c != &from);
        }
        if let Some(lightbox) = self.media.video_lightbox.state_mut()
            && lightbox.chat_id == from
        {
            lightbox.chat_id = into_id.clone();
        }
        if let Some(pending) = self.media.pending_video_decode.pending_mut()
            && pending.job.chat_id == from
        {
            pending.job.chat_id = into_id.clone();
        }
        self.media
            .pending_view_once_open
            .rebind_chat(&from, &into_id);
        if self.chat.active_chat.id() == Some(&from) {
            let effect = self
                .chat
                .active_chat
                .step(ActiveChatEvent::Open(into_id.clone()));
            self.apply_effect(effect);
        }
        let _ = self.merge_local_drafts(&from, &into_id);
        if self.chat.active_chat.id() == Some(&into_id) {
            let draft = self.composer.draft_entries.get(&into_id).cloned();
            self.composer.composer_draft = TextEdit::new(
                draft
                    .as_ref()
                    .map(|draft| draft.text.clone())
                    .unwrap_or_default(),
            );
            if let Some(reply) = draft.as_ref().and_then(|draft| draft.reply.clone()) {
                self.composer.mode = ComposerMode::Reply(reply);
            }
            if let Some(draft) = draft {
                self.composer.composer_mentions = draft
                    .mentions
                    .into_iter()
                    .map(|mention| (mention.label, mention.token, mention.mention))
                    .collect();
            }
        }
        let merged_draft = self.composer.draft_entries.get(&into_id).cloned();
        self.dispatch(UiCommand::SaveDraft {
            chat: from.clone(),
            draft: None,
        });
        self.dispatch(UiCommand::SaveDraft {
            chat: into_id.clone(),
            draft: merged_draft,
        });

        if let Some(presence) = self.contacts.presences.remove(&from) {
            self.contacts
                .presences
                .entry(into_id.clone())
                .or_insert(presence);
        }
        self.composer.rebind_chat(&from, &into_id);
        self.audio.rebind_chat(&from, &into_id);
        if let Some((chat, _)) = self.dialogs.pin_picker_for.state_mut()
            && chat == &from
        {
            *chat = into_id.clone();
        }
        self.chat.pending_jump.rebind_chat(&from, &into_id);
        self.chat.requests.rebind_chat(&from, &into_id);
        self.typing.rebind_chat(&from, &into_id);
        if self
            .composer
            .poll_votes_open
            .iter()
            .any(|(chat, _)| chat == &from)
        {
            let moved: Vec<MessageId> = self
                .composer
                .poll_votes_open
                .iter()
                .filter(|(chat, _)| chat == &from)
                .map(|(_, id)| id.clone())
                .collect();
            for id in moved {
                self.composer
                    .poll_votes_open
                    .remove(&(from.clone(), id.clone()));
                self.composer.poll_votes_open.insert((into_id.clone(), id));
            }
        }
        if let Some(menu) = self.dialogs.context_menu.as_mut() {
            match &mut menu.target {
                ContextMenuTarget::Chat(c) | ContextMenuTarget::Message { chat_id: c, .. }
                    if c == &from =>
                {
                    *c = into_id.clone();
                }
                _ => {}
            }
        }
        if let Some(fwd) = self.dialogs.forward_dialog.as_mut() {
            fwd.rebind_chat(&from, &into_id);
            if fwd.selected.remove(&from) {
                fwd.selected.insert(into_id.clone());
            }
        }
        self.media_view_step(GlobalMediaEvent::ChatMerged {
            from: from.clone(),
            into: into_id.clone(),
        });
        self.chat.selection.step(SelectionEvent::ChatMerged {
            from: from.clone(),
            into: into_id.clone(),
        });
        if let Some((confirm_chat, _)) = self
            .settings_ui
            .confirm_bulk_delete_for_everyone
            .state_mut()
            && confirm_chat == &from
        {
            *confirm_chat = into_id.clone();
        }
        if let Some(confirm_chat) = self.settings_ui.confirm_delete_for_everyone.state_mut()
            && confirm_chat.0 == from
        {
            confirm_chat.0 = into_id.clone();
        }
        if let Some(info) = self.dialogs.message_info.as_mut()
            && info.chat == from
        {
            info.chat = into_id.clone();
        }
        if let Some(lb) = self.media.lightbox.state_mut()
            && lb.chat_id == from
        {
            lb.chat_id = into_id.clone();
        }
        if let Some(chat) = self.settings_ui.confirm_delete_chat.state_mut()
            && chat == &from
        {
            *chat = into_id.clone();
        }
        if let Some(chat) = self.settings_ui.confirm_clear_chat.state_mut()
            && chat == &from
        {
            *chat = into_id.clone();
        }
        self.starred.step(StarredEvent::ChatMerged {
            from: from.clone(),
            into: into_id.clone(),
        });
    }

    pub(crate) fn on_chat_upserted(&mut self, mut chat: ChatSummary) -> bool {
        let is_active = self.chat.active_chat.id() == Some(&chat.id);
        if chat.unread_count == 0 {
            self.chat_list.manually_marked_unread.remove(&chat.id);
        }
        if is_active
            && self.runtime.window.is_focused()
            && self.runtime.window.is_visible()
            && self.chat.timeline.is_at_bottom()
            && chat.unread_count > 0
            && !self.chat_list.manually_marked_unread.contains(&chat.id)
            && !self.chat.viewing_around.contains(&chat.id)
        {
            chat.unread_count = 0;
            self.dispatch(UiCommand::MarkRead {
                chat: chat.id.clone(),
            });
        }
        let new_matches = self.chat_list.filter.matches(&chat);
        let new_unread = !chat.archived && chat.unread_count > 0;
        if let Some(existing) = self.chat_by_id(&chat.id) {
            let prev_matches = self.chat_list.filter.matches(existing);
            let prev_unread = !existing.archived && existing.unread_count > 0;
            let mut compared = chat.clone();
            if compared.typing_users.is_empty() {
                compared.typing_users = existing.typing_users.clone();
            }
            let unchanged = existing == &compared;
            if unchanged {
                return false;
            }
            upsert_chat_vec(&mut self.chat_list.chats, chat);
            self.sort_chats();
            self.bump_chats_version();
            return is_active || prev_matches || new_matches || prev_unread != new_unread;
        }
        self.chat_list.chats.push(chat);
        self.sort_chats();
        self.bump_chats_version();
        is_active || new_matches || new_unread
    }

    pub(crate) fn on_chat_removed(&mut self, chat_id: ChatId) -> bool {
        let before = self.chat_list.chats.len();
        self.chat_list.chats.retain(|c| c.id != chat_id);
        let removed = self.chat_list.chats.len() != before;
        if removed {
            self.chat_list.rebuild_chat_index();
            self.bump_chats_version();
        }
        self.chat.timeline_rows_cache.borrow_mut().take();
        self.chat.messages.remove(&chat_id);
        self.chat.messages_version.remove(&chat_id);
        self.chat.history_loaded.remove(&chat_id);
        self.chat.history_prefetched.remove(&chat_id);
        self.chat.viewing_around.remove(&chat_id);
        self.chat.has_more.remove(&chat_id);
        self.chat.loading_older.remove(&chat_id);
        self.chat.fetching_remote_history.remove(&chat_id);
        self.chat.remote_history_exhausted.remove(&chat_id);
        self.composer.drafts.remove(&chat_id);
        self.composer.draft_entries.remove(&chat_id);
        self.groups.group_info.remove(&chat_id);
        self.groups.group_invite_links.remove(&chat_id);
        self.groups.group_join_requests.remove(&chat_id);
        self.groups.group_join_requests_loaded.remove(&chat_id);
        self.communities
            .comment_counts
            .retain(|(c, _), _| c != &chat_id);
        if self
            .communities
            .comments_dialog
            .as_ref()
            .is_some_and(|dialog| dialog.chat == chat_id)
        {
            self.communities.comments_dialog.close();
        }
        if self.groups.confirm_leave_group.as_ref() == Some(&chat_id) {
            self.groups.confirm_leave_group.close();
        }
        if self
            .groups
            .participant_menu
            .as_ref()
            .is_some_and(|(chat, _)| chat == &chat_id)
        {
            self.groups.participant_menu.close();
        }
        if self
            .groups
            .add_participants_dialog
            .as_ref()
            .is_some_and(|dialog| dialog.chat == chat_id)
        {
            self.groups.add_participants_dialog.close();
        }
        self.composer
            .poll_votes_open
            .retain(|(chat, _)| chat != &chat_id);
        if matches!(&self.composer.reaction, ReactionOverlay::Picker { chat, .. } if chat == &chat_id)
        {
            self.close_reaction_picker();
        }
        if matches!(&self.composer.reaction, ReactionOverlay::Details { chat, .. } if chat == &chat_id)
        {
            self.close_reaction_details();
        }
        if self
            .audio
            .playing_target()
            .is_some_and(|(c, _)| c == &chat_id)
        {
            self.stop_audio_playback();
        }
        if self
            .media
            .video_playback
            .status()
            .is_some_and(|status| status.chat_id == chat_id)
            || self.media.video_lightbox.is_for_chat(&chat_id)
        {
            self.close_video_lightbox();
        }
        if self
            .media
            .pending_video_decode
            .pending()
            .is_some_and(|pending| pending.job.chat_id == chat_id)
        {
            self.media.pending_video_decode.clear();
        }
        self.media.inline_gif_cache.remove_chat(&chat_id);
        self.media
            .inline_gif_attempted
            .retain(|(c, _, _)| c != &chat_id);
        self.chat.pending_jump.clear_around_for(&chat_id);
        if self.settings_ui.confirm_clear_chat.state() == Some(&chat_id) {
            self.cancel_clear_chat();
        }
        self.chat.selection.step(SelectionEvent::ChatRemoved {
            chat: chat_id.clone(),
        });
        if self
            .settings_ui
            .confirm_bulk_delete_for_everyone
            .state()
            .is_some_and(|(chat, _)| chat == &chat_id)
        {
            self.settings_step(SettingsEvent::CancelBulkDelete);
        }
        if self
            .dialogs
            .message_info
            .as_ref()
            .is_some_and(|info| info.chat == chat_id)
        {
            self.close_message_info();
        }
        self.starred.step(StarredEvent::ChatRemoved {
            chat: chat_id.clone(),
        });
        self.media_view_step(GlobalMediaEvent::ChatRemoved {
            chat: chat_id.clone(),
        });
        self.media.gallery_cache.remove(&chat_id);
        if self.media.gallery.is_for_chat(&chat_id) {
            self.close_gallery();
        }
        if self.chat.active_chat.id() == Some(&chat_id) {
            self.cancel_voice_recording(false);
            let effect = self.chat.active_chat.step(ActiveChatEvent::Close);
            self.apply_effect(effect);
            let effect = self.chat.info_drawer.step(InfoDrawerEvent::Close);
            self.apply_effect(effect);
            self.reset_active_chat_ephemeral();
            self.composer.composer_draft = TextEdit::default();
        }
        removed
    }
}

#[derive(Clone, Copy, Default)]
pub(crate) struct ChatListCounts {
    pub version: u64,
    pub len: usize,
    pub total_unread: u32,
    pub unread_chats: usize,
    pub archived_chats: usize,
    pub archived_unread: usize,
    pub locked_chats: usize,
}

pub struct ChatListState {
    pub chats: Vec<ChatSummary>,
    pub chats_version: u64,
    pub chat_index: HashMap<String, usize>,
    pub visible_cache: RefCell<Option<(u64, Rc<Vec<usize>>)>>,
    pub(crate) counts_cache: RefCell<Option<ChatListCounts>>,
    pub manually_marked_unread: HashSet<ChatId>,
    pub filter: ChatFilter,
    pub nav_section: NavSection,
}

impl ChatListState {
    pub fn rebuild_chat_index(&mut self) {
        self.chat_index.clear();
        self.chat_index.reserve(self.chats.len());
        for (index, chat) in self.chats.iter().enumerate() {
            self.chat_index.insert(chat.id.0.clone(), index);
        }
    }

    pub fn chat_index_of(&self, id: &str) -> Option<usize> {
        if let Some(&index) = self.chat_index.get(id)
            && self
                .chats
                .get(index)
                .is_some_and(|chat| chat.id.as_str() == id)
        {
            return Some(index);
        }
        self.chats
            .iter()
            .position(|chat| chat.id.as_str() == id)
    }
}

impl Default for ChatListState {
    fn default() -> Self {
        Self {
            chats: Vec::new(),
            chats_version: 0,
            chat_index: HashMap::new(),
            visible_cache: RefCell::new(None),
            counts_cache: RefCell::new(None),
            manually_marked_unread: HashSet::new(),
            filter: ChatFilter::All,
            nav_section: NavSection::Chats,
        }
    }
}
