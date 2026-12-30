use super::*;

impl AppUiState {
    pub fn leave_viewing_around(&mut self, chat: &ChatId) -> bool {
        self.chat.viewing_around.remove(chat)
    }

    pub fn set_message_starred(&mut self, chat: &ChatId, id: &MessageId, starred: bool) {
        if let Some(msg) = self.message_mut(chat, id) {
            msg.starred = starred;
        }
        self.dispatch(UiCommand::SetStarred {
            chat: chat.clone(),
            message_id: id.clone(),
            starred,
        });
    }

    pub fn set_message_kept(&mut self, chat: &ChatId, id: &MessageId, keep: bool) {
        if keep && let Some(msg) = self.message_mut(chat, id) {
            msg.kept = true;
        }
        self.dispatch(UiCommand::KeepMessage {
            chat: chat.clone(),
            message_id: id.clone(),
            keep,
        });
    }

    pub fn prepare_for_send(&mut self, chat: &ChatId) {
        self.chat_list.manually_marked_unread.remove(chat);
        if let Some(summary) = self.chat_list.chats.iter_mut().find(|c| &c.id == chat)
            && summary.unread_count > 0
        {
            summary.unread_count = 0;
            self.dispatch(UiCommand::MarkRead { chat: chat.clone() });
        }
        self.chat.pending_jump.step(PendingJumpEvent::ClearAround);
        if self.chat.viewing_around.remove(chat) {
            self.dispatch(UiCommand::LoadMessages {
                chat: chat.clone(),
                before: None,
                limit: DEFAULT_MESSAGE_PAGE_SIZE,
            });
        }
        self.request_scroll_bottom();
    }

    pub fn invalidate_message_targets(&mut self, chat: &ChatId, id: Option<&MessageId>) {
        if let Some(id) = id {
            if self.composer.reaction.is_picker_for(chat, id) {
                self.close_reaction_picker();
            }
            if self.composer.reaction.is_details_for(chat, id) {
                self.close_reaction_details();
            }
        }
        let edit_matches = self
            .composer
            .editing_target()
            .is_some_and(|(c, m)| &c == chat && id.is_none_or(|target| &m == target));
        if edit_matches {
            self.cancel_edit_preserving_draft();
            self.push_toast("Edited message is no longer available", false);
        }
        let reply_matches = self.chat.active_chat.id() == Some(chat)
            && self
                .composer
                .reply()
                .is_some_and(|q| id.is_none_or(|target| &q.message_id == target));
        if reply_matches {
            self.composer_step(ComposerEvent::ClearReply);
        }
        if self.chat.active_chat.id() == Some(chat) {
            self.composer.clear_stashed_reply_matching(chat, id);
        }
    }

    pub(crate) fn note_own_from_messages(&mut self, messages: &[MessageItem]) {
        if self.session.own_user_id.is_none()
            && let Some(id) = messages
                .iter()
                .find(|m| m.outgoing && !m.sender_id.as_str().is_empty())
                .map(|m| m.sender_id.clone())
        {
            self.session.own_user_id = Some(id);
        }
    }

    pub fn request_jump_to_date(&mut self, chat: ChatId, timestamp: i64) {
        self.chat.pending_jump.step(PendingJumpEvent::ClearAround);
        self.chat
            .pending_jump
            .step(PendingJumpEvent::DateJump { chat: chat.clone() });
        self.clear_scroll_bottom();
        self.search.chat_search.date_popover = DateJumpPhase::Closed;
        self.search.chat_search.date_input = TextEdit::default();
        self.dispatch(UiCommand::JumpToDate { chat, timestamp });
    }

    pub fn request_messages_around(&mut self, chat: ChatId, message_id: MessageId, limit: usize) {
        self.chat.pending_jump.step(PendingJumpEvent::Around {
            chat: chat.clone(),
            message_id: message_id.clone(),
        });
        self.chat.pending_jump.step(PendingJumpEvent::ClearDateJump);
        self.clear_scroll_bottom();
        self.dispatch(UiCommand::LoadMessagesAround {
            chat,
            message_id,
            limit,
        });
    }

    pub(crate) fn bump_messages_version(&mut self, chat: &ChatId) {
        let version = self.chat.messages_version.entry(chat.clone()).or_insert(0);
        *version = version.wrapping_add(1);
    }

    pub fn message(&self, chat_id: &ChatId, id: &MessageId) -> Option<&MessageItem> {
        self.chat
            .messages
            .get(chat_id)?
            .iter()
            .find(|m| &m.id == id)
    }

    pub fn message_mut(&mut self, chat_id: &ChatId, id: &MessageId) -> Option<&mut MessageItem> {
        self.chat
            .messages
            .get_mut(chat_id)?
            .iter_mut()
            .find(|m| &m.id == id)
    }

    pub fn active_messages(&self) -> &[MessageItem] {
        self.chat
            .active_chat
            .id()
            .and_then(|id| self.chat.messages.get(id))
            .map(Vec::as_slice)
            .unwrap_or(&[])
    }

    pub fn expire_highlight(&mut self, now: f64, tx: &mut Tx) -> bool {
        let result = self.chat.highlight.step(HighlightEvent::Expire {
            now,
            allowed: !self.search.chat_search.is_open(),
        });
        match result.wake {
            HighlightWake::At(until) => tx.wake_at_key(HIGHLIGHT_WAKE_KEY, until),
            HighlightWake::Cancel => tx.cancel_wake(HIGHLIGHT_WAKE_KEY),
            HighlightWake::None => {}
        }
        result.changed
    }

    pub fn request_older_messages(&mut self, chat_id: &ChatId) {
        if self.chat.loading_older.contains(chat_id) {
            return;
        }
        if self.chat.has_more.get(chat_id).copied() == Some(false) {
            return;
        }
        let before = self
            .chat
            .messages
            .get(chat_id)
            .and_then(|list| list.first())
            .map(MessageItem::cursor);
        self.chat.loading_older.insert(chat_id.clone());
        self.dispatch(UiCommand::LoadMessages {
            chat: chat_id.clone(),
            before,
            limit: DEFAULT_MESSAGE_PAGE_SIZE,
        });
    }

    pub fn request_remote_history(&mut self, chat_id: &ChatId) {
        if self.session.connection != ConnectionState::Connected
            || self.chat.fetching_remote_history.contains(chat_id)
            || self.chat.remote_history_exhausted.contains(chat_id)
        {
            return;
        }
        let Some(oldest) = self
            .chat
            .messages
            .get(chat_id)
            .and_then(|list| list.first())
            .map(|m| (m.id.clone(), m.outgoing, m.timestamp, m.seq))
        else {
            return;
        };
        self.chat.fetching_remote_history.insert(chat_id.clone());
        self.dispatch(UiCommand::FetchRemoteHistory {
            chat: chat_id.clone(),
            oldest_id: oldest.0,
            oldest_from_me: oldest.1,
            oldest_timestamp: oldest.2,
            oldest_seq: oldest.3,
            count: DEFAULT_MESSAGE_PAGE_SIZE as u32,
        });
    }

    pub(crate) fn is_chat_locked_hidden(&self, chat: &ChatId) -> bool {
        self.chat_by_id(chat).is_some_and(|c| c.locked) && !self.locked_chats_accessible()
    }

    pub(crate) fn is_chat_blocked_by_lock(&self, chat: &ChatId) -> bool {
        self.is_app_lock_locked() || self.is_chat_locked_hidden(chat)
    }

    pub(crate) fn on_messages_loaded(
        &mut self,
        chat: ChatId,
        is_older_page: bool,
        messages: Vec<MessageItem>,
        has_more: bool,
    ) -> bool {
        if self.is_chat_locked_hidden(&chat) {
            return false;
        }
        let visible = self.chat.active_chat.id() == Some(&chat);
        self.note_own_from_messages(&messages);
        self.chat.loading_older.remove(&chat);
        self.chat.has_more.insert(chat.clone(), has_more);
        let was_around = if !is_older_page {
            self.chat.history_loaded.insert(chat.clone());
            self.chat.viewing_around.remove(&chat)
        } else {
            false
        };
        let mut merged_messages = messages;
        if !is_older_page && !was_around && !merged_messages.is_empty() {
            merged_messages.sort_by_key(MessageItem::cursor);
            if let Some(newest_cursor) = merged_messages.last().map(MessageItem::cursor)
                && let Some(existing_list) = self.chat.messages.get(&chat)
            {
                let newer: Vec<MessageItem> = existing_list
                    .iter()
                    .filter(|existing| existing.cursor() > newest_cursor)
                    .cloned()
                    .collect();
                for msg in newer {
                    upsert_message_vec(&mut merged_messages, msg);
                }
            }
        }
        if !is_older_page {
            if merged_messages.is_empty() {
                self.invalidate_message_targets(&chat, None);
            } else if !has_more || !was_around {
                let targets = [
                    self.composer
                        .editing_target()
                        .filter(|(c, _)| c == &chat)
                        .map(|(_, id)| id),
                    visible
                        .then(|| self.composer.reply().map(|q| q.message_id.clone()))
                        .flatten(),
                ];
                for id in targets.into_iter().flatten() {
                    if !merged_messages.iter().any(|m| m.id == id) {
                        self.invalidate_message_targets(&chat, Some(&id));
                    }
                }
            }
        }
        let entry = self.chat.messages.entry(chat.clone()).or_default();
        if is_older_page {
            for msg in merged_messages {
                upsert_message_vec(entry, msg);
            }
        } else {
            *entry = merged_messages;
        }
        entry.sort_by_key(MessageItem::cursor);
        self.bump_messages_version(&chat);
        let restore_events: Vec<InteractiveEvent> = self
            .chat
            .messages
            .get(&chat)
            .map(|list| super::interactive::card_restore_events(&chat, list))
            .unwrap_or_default();
        for event in restore_events {
            self.interactive_step(event);
        }
        if visible {
            let _ = self.schedule_gif_prefetch();
        }
        if visible
            && !is_older_page
            && self.runtime.window.is_focused()
            && self.runtime.window.is_visible()
            && (self.chat.timeline.is_at_bottom() || self.chat.requests.scroll_bottom.is_pending())
        {
            let effect = self.chat.timeline.step(TimelineEvent::MarkAtBottom);
            self.apply_effect(effect);
            self.mark_active_chat_read();
        }
        visible
    }

    pub(crate) fn on_messages_around_loaded(
        &mut self,
        chat: ChatId,
        anchor: MessageId,
        messages: Vec<MessageItem>,
    ) -> bool {
        self.chat.loading_older.remove(&chat);
        let expected = self.chat.pending_jump.matches_around(&chat, &anchor);
        let date_jump = self.chat.pending_jump.is_date_jump(&chat);
        if !expected && !date_jump {
            return false;
        }
        self.chat.pending_jump.step(PendingJumpEvent::ClearAll);
        if self.chat.active_chat.id() != Some(&chat) {
            return false;
        }
        self.note_own_from_messages(&messages);
        let chat_last_ts = self
            .chat_list
            .chats
            .iter()
            .find(|c| c.id == chat)
            .map_or(0, |c| c.last_message_ts);
        let prev_tail_ts = self
            .chat
            .messages
            .get(&chat)
            .and_then(|l| l.last())
            .map_or(0, |m| m.timestamp);
        let mut overlapped = false;
        let merged = if let Some(existing) = self.chat.messages.get(&chat)
            && !existing.is_empty()
            && !messages.is_empty()
            && existing.first().map(MessageItem::cursor) <= messages.last().map(MessageItem::cursor)
            && messages.first().map(MessageItem::cursor) <= existing.last().map(MessageItem::cursor)
        {
            overlapped = true;
            let mut union = existing.clone();
            for msg in messages {
                upsert_message_vec(&mut union, msg);
            }
            union.sort_by_key(MessageItem::cursor);
            union
        } else {
            if !messages.is_empty() {
                self.chat.has_more.insert(chat.clone(), true);
            }
            messages
        };
        let tail_ts = merged.last().map_or(0, |m| m.timestamp);
        if (chat_last_ts > 0 && tail_ts < chat_last_ts)
            || (!overlapped && prev_tail_ts > 0 && tail_ts < prev_tail_ts)
        {
            self.chat.viewing_around.insert(chat.clone());
            self.chat.history_loaded.remove(&chat);
        } else {
            self.chat.viewing_around.remove(&chat);
        }
        self.chat.messages.insert(chat.clone(), merged);
        self.bump_messages_version(&chat);
        let restore_events: Vec<InteractiveEvent> = self
            .chat
            .messages
            .get(&chat)
            .map(|list| super::interactive::card_restore_events(&chat, list))
            .unwrap_or_default();
        for event in restore_events {
            self.interactive_step(event);
        }
        self.set_highlighted_message(Some(anchor.clone()));
        self.clear_scroll_bottom();
        self.request_reveal(chat, anchor);
        true
    }

    pub(crate) fn on_message_upserted(&mut self, msg: MessageItem) -> bool {
        let visible = self.chat.active_chat.id() == Some(&msg.chat_id);
        let incoming = !msg.outgoing;
        let chat_id = msg.chat_id.clone();
        if msg.outgoing && self.session.own_user_id.is_none() && !msg.sender_id.as_str().is_empty()
        {
            self.session.own_user_id = Some(msg.sender_id.clone());
        }
        let mut lightbox_closed = false;
        if msg.deleted {
            if self.audio.is_playing_target(&chat_id, &msg.id) {
                self.stop_audio_playback();
            }
            if self.media.video_playback.is_active_for(&chat_id, &msg.id)
                || self.media.video_lightbox.is_for(&chat_id, &msg.id)
            {
                self.close_video_lightbox();
            }
            lightbox_closed = self.close_lightbox_for_message(&chat_id, &msg.id);
            self.media
                .inline_gif_cache
                .remove_message(&chat_id, &msg.id);
            self.media
                .inline_gif_attempted
                .retain(|(c, m, _)| !(c == &chat_id && m == &msg.id));
            self.chat.selection.step(SelectionEvent::MessageRemoved {
                chat: chat_id.clone(),
                message_id: msg.id.clone(),
            });
            self.invalidate_message_targets(&chat_id, Some(&msg.id));
        }
        self.note_response_message(&msg);
        let restore_needed = msg.reply_to.is_some()
            || matches!(msg.kind, MessageKind::Interactive { .. });
        let chat_locked = self.chat_by_id(&chat_id).is_some_and(|c| c.locked);
        let locked_accessible = self.locked_chats_accessible();
        let starred_changed = self.starred_step(StarredEvent::MessageUpserted {
            message: msg.clone(),
            chat_locked,
            locked_accessible,
        });
        if chat_locked && !locked_accessible {
            return starred_changed || lightbox_closed;
        }
        let in_around = self.chat.viewing_around.contains(&chat_id);
        let history_loaded = self.chat.history_loaded.contains(&chat_id);
        let entry = self.chat.messages.entry(chat_id.clone()).or_default();
        let was_new = !entry.iter().any(|m| m.id == msg.id);
        if in_around && was_new {
            if visible && incoming {
                let effect = self.chat.timeline.step(TimelineEvent::UnseenIncrement);
                self.apply_effect(effect);
            }
            return visible || starred_changed || lightbox_closed;
        }
        if was_new
            && history_loaded
            && entry
                .first()
                .is_some_and(|oldest| msg.cursor() < oldest.cursor())
        {
            self.chat.has_more.insert(chat_id, true);
            return starred_changed || lightbox_closed;
        }
        let announcement = (visible && incoming && was_new && self.runtime.window.is_visible())
            .then(|| {
                let sender = if msg.sender_name.trim().is_empty() {
                    "Someone".to_owned()
                } else {
                    msg.sender_name.trim().to_owned()
                };
                let preview = msg.preview();
                let preview = preview.trim();
                let mut announcement = format!("New message from {sender}");
                if !preview.is_empty() {
                    announcement.push_str(": ");
                    announcement.push_str(preview);
                }
                announcement.chars().take(180).collect::<String>()
            });
        upsert_message_vec(entry, msg);
        entry.sort_by_key(MessageItem::cursor);
        self.bump_messages_version(&chat_id);
        if restore_needed {
            let restore_events: Vec<InteractiveEvent> = self
                .chat
                .messages
                .get(&chat_id)
                .map(|list| super::interactive::card_restore_events(&chat_id, list))
                .unwrap_or_default();
            for event in restore_events {
                self.interactive_step(event);
            }
        }
        if visible {
            let _ = self.schedule_gif_prefetch();
        }
        if visible && incoming && was_new {
            if let Some(announcement) = announcement {
                self.queue_polite_announcement(announcement);
            }
            self.chat_list.manually_marked_unread.remove(&chat_id);
            if self.runtime.window.is_focused()
                && self.runtime.window.is_visible()
                && self.chat.timeline.is_at_bottom()
                && !in_around
            {
                self.mark_active_chat_read();
            }
            if !self.chat.timeline.is_at_bottom() {
                let effect = self.chat.timeline.step(TimelineEvent::UnseenIncrement);
                self.apply_effect(effect);
            }
        }
        visible || starred_changed || lightbox_closed
    }
}
