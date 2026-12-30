mod crypto;

use super::*;

pub use crypto::ChatLockCryptoResult;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PasscodeDialogMode {
    Set,
    Change,
    Remove,
}

pub struct PasscodeDialogState {
    pub mode: PasscodeDialogMode,
    pub current: TextEdit,
    pub next: TextEdit,
    pub confirm: TextEdit,
    pub error: Option<String>,
}

pub struct ChatLabelsDialogState {
    pub chat: ChatId,
    pub new_name: TextEdit,
    pub new_color: i32,
}

pub struct MessageLabelsDialogState {
    pub chat: ChatId,
    pub message_id: MessageId,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ManageLabelsPhase {
    #[default]
    Closed,
    Open,
}

impl ManageLabelsPhase {
    pub fn is_open(self) -> bool {
        matches!(self, Self::Open)
    }
}

pub enum ManageLabelsEvent {
    Open,
    Close,
    Toggle,
}

impl ManageLabelsPhase {
    pub fn step(&mut self, event: ManageLabelsEvent) -> Effect {
        let next = match event {
            ManageLabelsEvent::Open => Self::Open,
            ManageLabelsEvent::Close => Self::Closed,
            ManageLabelsEvent::Toggle => {
                if self.is_open() {
                    Self::Closed
                } else {
                    Self::Open
                }
            }
        };
        let changed = *self != next;
        *self = next;
        Effect::changed(changed)
    }
}

#[derive(Default)]
pub enum LabelEditorTarget {
    #[default]
    New,
    Existing(String),
}

impl LabelEditorTarget {
    pub fn is_existing(&self) -> bool {
        matches!(self, Self::Existing(_))
    }

    pub fn id(&self) -> Option<&str> {
        match self {
            Self::New => None,
            Self::Existing(id) => Some(id),
        }
    }
}

#[derive(Default)]
pub enum LockAccessPhase {
    #[default]
    Locked,
    Unlocked,
    Failed(String),
}

impl LockAccessPhase {
    pub fn is_unlocked(&self) -> bool {
        matches!(self, Self::Unlocked)
    }

    pub fn error(&self) -> Option<&str> {
        match self {
            Self::Failed(error) => Some(error),
            _ => None,
        }
    }
}

pub enum LockAccessEvent {
    UnlockSuccess,
    UnlockFailed(String),
    Lock,
}

impl LockAccessPhase {
    pub fn step(&mut self, event: LockAccessEvent) -> Effect {
        match event {
            LockAccessEvent::UnlockSuccess => {
                let changed = !matches!(self, Self::Unlocked);
                *self = Self::Unlocked;
                Effect::changed(changed)
            }
            LockAccessEvent::UnlockFailed(error) => {
                *self = Self::Failed(error);
                Effect::changed(true)
            }
            LockAccessEvent::Lock => {
                let changed = !matches!(self, Self::Locked);
                *self = Self::Locked;
                Effect::changed(changed)
            }
        }
    }
}

impl AppUiState {
    pub fn has_chat_lock_passcode(&self) -> bool {
        self.settings
            .chat_lock_passcode_hash
            .as_deref()
            .is_some_and(|h| !h.is_empty())
    }

    pub fn locked_chats_accessible(&self) -> bool {
        !self.has_chat_lock_passcode() || self.labels.lock_access.is_unlocked()
    }

    pub fn active_chat_accessible(&self) -> bool {
        self.chat.active_chat.id().is_some()
            && !(self.active_chat_summary().is_some_and(|c| c.locked)
                && !self.locked_chats_accessible())
    }

    pub fn lock_chat_access(&mut self) {
        self.cancel_chat_lock_crypto();
        let effect = self.labels.lock_access.step(LockAccessEvent::Lock);
        self.apply_effect(effect);
        clear_secret_text(&mut self.labels.lock_gate_input);
        let _ = self.purge_locked_chat_data();
    }

    pub(crate) fn purge_locked_chat_data(&mut self) -> bool {
        if self.locked_chats_accessible() {
            return false;
        }
        let locked_ids: HashSet<ChatId> = self
            .chat_list
            .chats
            .iter()
            .filter(|c| c.locked)
            .map(|c| c.id.clone())
            .collect();
        let mut purged = false;
        if self.active_chat_summary().is_some_and(|c| c.locked) {
            if let Some(active_id) = self.chat.active_chat.id_cloned() {
                self.sync_draft_for(&active_id);
            }
            self.cancel_voice_recording(false);
            self.stop_audio_playback();
            self.close_video_lightbox();
            self.scheduled.schedule_dialog.close();
            let effect = self.chat.active_chat.step(ActiveChatEvent::Close);
            self.apply_effect(effect);
            let effect = self.chat.info_drawer.step(InfoDrawerEvent::Close);
            self.apply_effect(effect);
            self.reset_active_chat_ephemeral();
            self.composer.composer_draft = TextEdit::default();
            purged = true;
        }
        if locked_ids.is_empty() {
            return purged;
        }
        if self
            .camera
            .chat
            .as_ref()
            .is_some_and(|c| locked_ids.contains(c))
        {
            self.close_camera_dialog();
            purged = true;
        }
        if self
            .media
            .lightbox
            .state()
            .is_some_and(|lb| locked_ids.contains(&lb.chat_id))
        {
            self.close_lightbox();
            purged = true;
        }
        if locked_ids
            .iter()
            .any(|id| self.media.video_lightbox.is_for_chat(id))
        {
            self.close_video_lightbox();
            purged = true;
        }
        if self
            .media
            .video_playback
            .status()
            .is_some_and(|status| locked_ids.contains(&status.chat_id))
        {
            self.stop_video_playback();
            purged = true;
        }
        if self
            .media
            .pending_video_decode
            .pending()
            .is_some_and(|pending| locked_ids.contains(&pending.job.chat_id))
        {
            self.media.pending_video_decode.clear();
            purged = true;
        }
        if matches!(
            &self.media.pending_view_once_open,
            ViewOnceRequest::Waiting { chat, .. } if locked_ids.contains(chat)
        ) {
            self.media.pending_view_once_open.clear();
            purged = true;
        }
        if self
            .audio
            .playing_target()
            .is_some_and(|(chat, _)| locked_ids.contains(chat))
        {
            self.stop_audio_playback();
            purged = true;
        }
        if matches!(
            &self.audio.pending,
            PendingPlayback::Waiting { chat, .. } if locked_ids.contains(chat)
        ) {
            self.audio_step(AudioEvent::ClearPendingPlayback);
            purged = true;
        }
        let messages_len = self.chat.messages.len();
        self.chat.messages.retain(|id, _| !locked_ids.contains(id));
        purged |= self.chat.messages.len() != messages_len;
        self.chat
            .messages_version
            .retain(|id, _| !locked_ids.contains(id));
        self.chat.history_loaded.retain(|id| !locked_ids.contains(id));
        self.chat
            .history_prefetched
            .retain(|id| !locked_ids.contains(id));
        self.chat.viewing_around.retain(|id| !locked_ids.contains(id));
        self.chat.has_more.retain(|id, _| !locked_ids.contains(id));
        self.chat.loading_older.retain(|id| !locked_ids.contains(id));
        self.chat
            .fetching_remote_history
            .retain(|id| !locked_ids.contains(id));
        self.chat
            .remote_history_exhausted
            .retain(|id| !locked_ids.contains(id));
        let gallery_cache_len = self.media.gallery_cache.len();
        self.media
            .gallery_cache
            .retain(|id, _| !locked_ids.contains(id));
        purged |= self.media.gallery_cache.len() != gallery_cache_len;
        if locked_ids
            .iter()
            .any(|id| self.media.gallery.is_for_chat(id))
        {
            self.close_gallery();
            purged = true;
        }
        let gif_cache_len = self.media.inline_gif_cache.len();
        for id in &locked_ids {
            self.media.inline_gif_cache.remove_chat(id);
        }
        purged |= self.media.inline_gif_cache.len() != gif_cache_len;
        let gif_attempted_len = self.media.inline_gif_attempted.len();
        self.media
            .inline_gif_attempted
            .retain(|(chat, _, _)| !locked_ids.contains(chat));
        purged |= self.media.inline_gif_attempted.len() != gif_attempted_len;
        if self
            .export
            .phase
            .chat()
            .is_some_and(|chat| locked_ids.contains(chat))
            && !matches!(self.export.phase, ExportDialogPhase::Cancelling { .. })
        {
            self.cancel_export_dialog();
            purged = true;
        }
        if matches!(
            &self.storage.phase,
            StorageDialogPhase::Chat { chat } if locked_ids.contains(chat)
        ) {
            self.storage_step(StorageEvent::Close);
            purged = true;
        }
        if self
            .storage
            .chat_files
            .as_ref()
            .is_some_and(|files| locked_ids.contains(&files.chat_id))
        {
            self.storage.chat_files = None;
            self.storage.chat_load = LoadState::Idle;
            purged = true;
        }
        let storage_cache_len = self.storage.chat_cache.len();
        self.storage
            .chat_cache
            .retain(|id, _| !locked_ids.contains(id));
        purged |= self.storage.chat_cache.len() != storage_cache_len;
        let storage_selected_len = self.storage.selected.len();
        self.storage
            .selected
            .retain(|(id, _)| !locked_ids.contains(id));
        if self.storage.selected.len() != storage_selected_len {
            purged = true;
            if self.storage.selected.is_empty()
                && matches!(
                    self.storage.confirm,
                    StorageConfirmPhase::DeleteSingle { .. }
                        | StorageConfirmPhase::DeleteFirst { .. }
                        | StorageConfirmPhase::DeleteSecond { .. }
                )
            {
                self.storage.confirm = StorageConfirmPhase::Closed;
            }
        }
        if matches!(
            &self.storage.confirm,
            StorageConfirmPhase::ClearSingle { chat, .. }
                | StorageConfirmPhase::ClearFirst { chat, .. }
                | StorageConfirmPhase::ClearSecond { chat, .. }
                if locked_ids.contains(chat)
        ) {
            self.storage.confirm = StorageConfirmPhase::Closed;
            purged = true;
        }
        if self
            .dialogs
            .message_info
            .as_ref()
            .is_some_and(|info| locked_ids.contains(&info.chat))
        {
            self.close_message_info();
            purged = true;
        }
        if self.dialogs.context_menu.as_ref().is_some_and(|menu| {
            matches!(
                &menu.target,
                ContextMenuTarget::Chat(chat) | ContextMenuTarget::Message { chat_id: chat, .. }
                    if locked_ids.contains(chat)
            )
        }) {
            self.dialogs.context_menu.close();
            purged = true;
        }
        if self
            .dialogs
            .forward_dialog
            .as_ref()
            .is_some_and(|fwd| fwd.sources.iter().any(|(chat, _)| locked_ids.contains(chat)))
        {
            self.dialogs.forward_dialog.close();
            purged = true;
        } else if let Some(fwd) = self.dialogs.forward_dialog.as_mut() {
            let before = fwd.selected.len();
            fwd.selected.retain(|id| !locked_ids.contains(id));
            purged |= fwd.selected.len() != before;
        }
        if self
            .dialogs
            .pin_picker_for
            .as_ref()
            .is_some_and(|(chat, _)| locked_ids.contains(chat))
        {
            self.dialogs.pin_picker_for.close();
            purged = true;
        }
        if self
            .dialogs
            .report_dialog
            .as_ref()
            .is_some_and(|dialog| locked_ids.contains(&dialog.chat))
        {
            self.dialogs.report_dialog.close();
            purged = true;
        }
        if self
            .settings_ui
            .confirm_delete_chat
            .state()
            .is_some_and(|chat| locked_ids.contains(chat))
        {
            self.settings_step(SettingsEvent::CancelDeleteChat);
            purged = true;
        }
        if self
            .settings_ui
            .confirm_clear_chat
            .state()
            .is_some_and(|chat| locked_ids.contains(chat))
        {
            self.cancel_clear_chat();
            purged = true;
        }
        if self
            .settings_ui
            .confirm_delete_for_everyone
            .state()
            .is_some_and(|(chat, _)| locked_ids.contains(chat))
        {
            self.settings_step(SettingsEvent::CancelDeleteForEveryone);
            purged = true;
        }
        if self
            .settings_ui
            .confirm_bulk_delete_for_everyone
            .state()
            .is_some_and(|(chat, _)| locked_ids.contains(chat))
        {
            self.settings_step(SettingsEvent::CancelBulkDelete);
            purged = true;
        }
        if self
            .scheduled
            .list_dialog
            .as_ref()
            .is_some_and(|chat| locked_ids.contains(chat))
        {
            self.scheduled.list_dialog.close();
            purged = true;
        }
        if self
            .labels
            .chat_labels_dialog
            .as_ref()
            .is_some_and(|dialog| locked_ids.contains(&dialog.chat))
        {
            self.labels.chat_labels_dialog.close();
            purged = true;
        }
        if self
            .labels
            .message_labels_dialog
            .as_ref()
            .is_some_and(|dialog| locked_ids.contains(&dialog.chat))
        {
            self.labels.message_labels_dialog.close();
            purged = true;
        }
        if matches!(
            &self.composer.reaction,
            ReactionOverlay::Picker { chat, .. } if locked_ids.contains(chat)
        ) {
            self.close_reaction_picker();
            purged = true;
        }
        if matches!(
            &self.composer.reaction,
            ReactionOverlay::Details { chat, .. } if locked_ids.contains(chat)
        ) {
            self.close_reaction_details();
            purged = true;
        }
        let locked_pending: Vec<ChatId> = self
            .composer
            .pending_attachments_by_chat
            .keys()
            .filter(|id| locked_ids.contains(*id))
            .cloned()
            .collect();
        for id in locked_pending {
            if let Some((attachments, _)) = self.composer.pending_attachments_by_chat.remove(&id) {
                purged = true;
                for attachment in attachments {
                    if attachment.temp_file {
                        remove_file_async(attachment.path);
                    }
                }
            }
        }
        if self
            .starred
            .phase
            .chat()
            .is_some_and(|chat| locked_ids.contains(chat))
        {
            self.close_starred();
            purged = true;
        } else {
            let before = self.starred.messages.len();
            self.starred
                .messages
                .retain(|m| !locked_ids.contains(&m.chat_id));
            purged |= self.starred.messages.len() != before;
        }
        let search_hits_len = self.search.search_hits.len();
        self.search
            .search_hits
            .retain(|hit| !locked_ids.contains(&hit.chat_id));
        purged |= self.search.search_hits.len() != search_hits_len;
        let media_view_len = self.media_view.messages.len();
        self.media_view
            .messages
            .retain(|m| !locked_ids.contains(&m.chat_id));
        purged |= self.media_view.messages.len() != media_view_len;
        let media_selected_len = self.media_view.selected.len();
        self.media_view
            .selected
            .retain(|(id, _)| !locked_ids.contains(id));
        if self.media_view.selected.len() != media_selected_len {
            purged = true;
            if self.media_view.selected.is_empty() && self.media_view.confirm_delete.is_open() {
                let _ = self.media_view.confirm_delete.step(ConfirmEvent::Cancel);
            }
        }
        if let Some(overview) = self.storage.overview.as_mut() {
            let chats_len = overview.chats.len();
            overview.chats.retain(|c| !locked_ids.contains(&c.chat_id));
            let files_len = overview.large_files.len();
            overview
                .large_files
                .retain(|f| !locked_ids.contains(&f.chat_id));
            purged |= overview.chats.len() != chats_len || overview.large_files.len() != files_len;
        }
        let mut label_messages_changed = false;
        if let LabelMessagesPhase::Loaded { messages, .. } = &mut self.label_messages {
            let before = messages.len();
            messages.retain(|m| !locked_ids.contains(&m.chat_id));
            label_messages_changed = messages.len() != before;
        }
        if label_messages_changed {
            purged = true;
            self.bump_chats_version();
        }
        if self
            .communities
            .selected_community
            .as_ref()
            .is_some_and(|id| self.is_community_id_locked_hidden(id))
        {
            self.communities.selected_community.clear();
            purged = true;
        }
        if self
            .communities
            .confirm_deactivate_community
            .as_ref()
            .is_some_and(|id| self.is_community_id_locked_hidden(id))
        {
            self.communities.confirm_deactivate_community.close();
            purged = true;
        }
        if self
            .communities
            .create_subgroup_dialog
            .as_ref()
            .is_some_and(|dialog| self.is_community_id_locked_hidden(&dialog.community))
        {
            self.communities.create_subgroup_dialog.close();
            purged = true;
        }
        if self
            .communities
            .link_subgroup_dialog
            .as_ref()
            .is_some_and(|dialog| self.is_community_id_locked_hidden(&dialog.community))
        {
            self.communities.link_subgroup_dialog.close();
            purged = true;
        }
        if self
            .communities
            .members_dialog
            .as_ref()
            .is_some_and(|dialog| self.is_community_id_locked_hidden(&dialog.community))
        {
            self.communities.members_dialog.close();
            purged = true;
        }
        if self
            .communities
            .confirm_remove_member
            .as_ref()
            .is_some_and(|(community, _, _)| self.is_community_id_locked_hidden(community))
        {
            self.communities.confirm_remove_member.close();
            purged = true;
        }
        if self
            .communities
            .comments_dialog
            .as_ref()
            .is_some_and(|dialog| {
                self.is_community_id_locked_hidden(&dialog.chat)
                    || self.communities.items.iter().any(|summary| {
                        summary.announcement_chat_id.as_ref() == Some(&dialog.chat)
                            && self.is_community_locked_hidden(summary)
                    })
            })
        {
            self.communities.comments_dialog.close();
            purged = true;
        }
        if self.calls.selected.selected().is_some_and(|selected| {
            self.calls.records.iter().any(|record| {
                record.call_id == selected && self.is_call_record_locked_hidden(record)
            })
        }) {
            self.calls.selected = CallSelection::None;
            purged = true;
        }
        if self.calls.missed.is_unseen()
            && !self.calls.records.iter().any(|record| {
                record.outcome == CallOutcome::Missed && !self.is_call_record_locked_hidden(record)
            })
        {
            self.calls.missed = MissedCallsBadge::Clear;
            purged = true;
        }
        if purged {
            self.chat.timeline_rows_cache.borrow_mut().take();
        }
        purged
    }
}

pub struct LabelsState {
    pub items: Vec<ChatLabel>,
    pub load: LoadState,
    pub manage: ManageLabelsPhase,
    pub label_name_input: TextEdit,
    pub editor_target: LabelEditorTarget,
    pub label_editor_color: i32,
    pub chat_labels_dialog: DialogSlot<ChatLabelsDialogState>,
    pub message_labels_dialog: DialogSlot<MessageLabelsDialogState>,
    pub lock_access: LockAccessPhase,
    pub lock_gate_input: TextEdit,
    pub crypto_rx: Option<Receiver<ChatLockCryptoResult>>,
    pub crypto_generation: u64,
    pub verifying: bool,
    pub passcode_dialog: DialogSlot<PasscodeDialogState>,
}

impl Default for LabelsState {
    fn default() -> Self {
        Self {
            items: Vec::new(),
            load: LoadState::Idle,
            manage: ManageLabelsPhase::default(),
            label_name_input: TextEdit::default(),
            editor_target: LabelEditorTarget::default(),
            label_editor_color: 0,
            chat_labels_dialog: DialogSlot::default(),
            message_labels_dialog: DialogSlot::default(),
            lock_access: LockAccessPhase::default(),
            lock_gate_input: secret_text_edit(),
            crypto_rx: None,
            crypto_generation: 0,
            verifying: false,
            passcode_dialog: DialogSlot::default(),
        }
    }
}
