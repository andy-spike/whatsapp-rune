use super::*;

impl AppUiState {
    pub fn composer_step(&mut self, event: ComposerEvent) -> bool {
        let synced = matches!(
            event,
            ComposerEvent::SetReply(_)
                | ComposerEvent::ClearReply
                | ComposerEvent::MentionPicked { .. }
                | ComposerEvent::EndEdit
                | ComposerEvent::CancelEdit
        );
        let effect = self.composer.step(event);
        let changed = self.apply_effect(effect);
        if synced {
            self.sync_active_draft();
        }
        changed
    }

    pub fn open_reaction_picker(&mut self, chat: ChatId, message_id: MessageId) {
        self.composer_step(ComposerEvent::OpenReactionPicker { chat, message_id });
    }

    pub fn close_reaction_picker(&mut self) {
        self.composer_step(ComposerEvent::CloseReactionPicker);
    }

    pub fn open_reaction_details(
        &mut self,
        chat: ChatId,
        message_id: MessageId,
        emoji: Option<String>,
    ) {
        self.composer_step(ComposerEvent::OpenReactionDetails {
            chat,
            message_id,
            emoji,
        });
    }

    pub fn close_reaction_details(&mut self) {
        self.composer_step(ComposerEvent::CloseReactionDetails);
    }

    pub fn cancel_edit_preserving_draft(&mut self) {
        self.composer_step(ComposerEvent::CancelEdit);
    }

    pub fn start_private_reply(&mut self, chat: &ChatId, id: &MessageId) -> bool {
        let Some(msg) = self
            .message(chat, id)
            .filter(|msg| !msg.deleted && !msg.outgoing)
            .cloned()
        else {
            return false;
        };
        let target_chat = ChatId::new(msg.sender_id.0.clone());
        if &target_chat == chat {
            return false;
        }
        let mut quote = QuotedMessage::from_message(&msg, msg.sender_name.clone());
        quote.remote_jid = Some(chat.clone());
        if !self
            .chat_list
            .chats
            .iter()
            .any(|summary| summary.id == target_chat)
        {
            let contact = self.contacts.items.get(&msg.sender_id).cloned();
            let participant_name = self
                .groups
                .group_info
                .get(chat)
                .and_then(|group| {
                    group
                        .participants
                        .iter()
                        .find(|participant| participant.id == msg.sender_id)
                        .and_then(|participant| participant.name.clone())
                })
                .filter(|name| !name.trim().is_empty());
            let title = contact
                .as_ref()
                .map(ContactInfo::display_name)
                .filter(|name| !name.trim().is_empty())
                .or(participant_name)
                .or_else(|| (!msg.sender_name.trim().is_empty()).then(|| msg.sender_name.clone()))
                .unwrap_or_else(|| {
                    target_chat
                        .as_str()
                        .split('@')
                        .next()
                        .unwrap_or("")
                        .to_owned()
                });
            let initials = crate::ui::widgets::initials_of(&title);
            let avatar_path = contact.and_then(|contact| contact.avatar_path);
            self.chat_list.chats.push(ChatSummary {
                id: target_chat.clone(),
                kind: crate::domain::ChatKind::Direct,
                title,
                avatar_path,
                initials,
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
            });
            self.sort_chats();
        }
        self.select_chat(target_chat.clone());
        if self.chat.active_chat.id() != Some(&target_chat) {
            return false;
        }
        self.composer.set_reply(quote);
        self.sync_active_draft();
        self.request_focus_composer();
        true
    }

    pub fn stage_attachment_with(
        &mut self,
        path: PathBuf,
        temp_file: bool,
        kind: OutgoingMediaKind,
        gif_playback: bool,
    ) -> bool {
        if self.chat.active_chat.is_none() {
            if temp_file {
                remove_file_async(path);
            }
            return false;
        }
        let file_name = path
            .file_name()
            .and_then(|n| n.to_str())
            .filter(|n| !n.is_empty())
            .unwrap_or("attachment")
            .to_owned();
        if !self.composer.pending_attachments.is_empty() {
            for existing in &mut self.composer.pending_attachments {
                existing.view_once = false;
            }
        }
        let caption = if self.composer.pending_attachments.is_empty() && !self.composer.is_editing()
        {
            self.composer.composer_draft.text.clone()
        } else {
            String::new()
        };
        self.composer.pending_attachments.push(PendingAttachment {
            path,
            kind,
            file_name,
            temp_file,
            view_once: false,
            caption,
            hd: false,
            send_as_document: false,
            gif_playback,
            video_note: false,
        });
        if self.composer.pending_attachments.len() == 1 {
            self.composer_step(ComposerEvent::AttachmentForceSelect(0));
        }
        self.request_focus_composer();
        true
    }

    pub fn take_pending_attachments(&mut self) -> Vec<PendingAttachment> {
        let attachments = std::mem::take(&mut self.composer.pending_attachments);
        self.composer_step(ComposerEvent::AttachmentClear);
        attachments
    }

    pub fn clear_pending_attachments(&mut self) -> bool {
        if self.composer.pending_attachments.is_empty() {
            return false;
        }
        self.composer_step(ComposerEvent::AttachmentClear);
        for attachment in self.composer.pending_attachments.drain(..) {
            if attachment.temp_file {
                remove_file_async(attachment.path);
            }
        }
        true
    }

    pub fn sync_selected_attachment_caption(&mut self) {
        if self.composer.is_editing() {
            return;
        }
        let Some(index) = self.composer.attachment_focus.get() else {
            return;
        };
        if let Some(attachment) = self.composer.pending_attachments.get_mut(index) {
            attachment.caption = self.composer.composer_draft.text.clone();
        }
    }

    pub fn select_attachment(&mut self, index: usize) -> bool {
        if index >= self.composer.pending_attachments.len() {
            return false;
        }
        if self.composer.attachment_focus == AttachmentFocus::Selected(index) {
            return false;
        }
        self.sync_selected_attachment_caption();
        self.composer_step(ComposerEvent::AttachmentSelect(index));
        if !self.composer.is_editing() {
            let caption = self.composer.pending_attachments[index].caption.clone();
            self.composer.composer_draft = TextEdit::new(caption);
            self.request_focus_composer();
        }
        true
    }

    pub fn toggle_attachment_hd(&mut self, index: usize) {
        if let Some(attachment) = self.composer.pending_attachments.get_mut(index) {
            attachment.hd = !attachment.hd;
        }
    }

    pub fn toggle_attachment_document(&mut self, index: usize) {
        if let Some(attachment) = self.composer.pending_attachments.get_mut(index) {
            attachment.send_as_document = !attachment.send_as_document;
            if attachment.send_as_document {
                attachment.video_note = false;
            }
        }
    }

    pub fn toggle_attachment_video_note(&mut self, index: usize) {
        if let Some(attachment) = self.composer.pending_attachments.get_mut(index)
            && attachment.kind == OutgoingMediaKind::Video
            && !attachment.send_as_document
        {
            attachment.video_note = !attachment.video_note;
            if attachment.video_note {
                attachment.view_once = false;
            }
        }
    }

    pub fn remove_pending_attachment(&mut self, index: usize) {
        if index >= self.composer.pending_attachments.len() {
            return;
        }
        self.sync_selected_attachment_caption();
        let removed = self.composer.pending_attachments.remove(index);
        if removed.temp_file {
            remove_file_async(removed.path);
        }
        let remaining = self.composer.pending_attachments.len();
        let was_selected = self.composer.attachment_focus == AttachmentFocus::Selected(index);
        self.composer_step(ComposerEvent::AttachmentRemoved { index, remaining });
        if was_selected
            && !self.composer.is_editing()
            && let AttachmentFocus::Selected(next) = self.composer.attachment_focus
            && let Some(attachment) = self.composer.pending_attachments.get(next)
        {
            self.composer.composer_draft = TextEdit::new(attachment.caption.clone());
        }
    }

    pub fn select_composer_picker_tab(&mut self, tab: ComposerPickerTab) {
        self.composer_step(ComposerEvent::SelectPickerTab(tab));
    }

    pub fn toggle_poll_votes(&mut self, chat: &ChatId, message_id: &MessageId) {
        self.composer_step(ComposerEvent::TogglePollVotes {
            chat: chat.clone(),
            message_id: message_id.clone(),
        });
    }

}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LocationLookupPhase {
    Idle,
    Requesting,
    Failed(String),
}

pub struct LocationDialogState {
    pub input: TextEdit,
    pub name: TextEdit,
    pub address: TextEdit,
    pub error: Option<String>,
    pub lookup: LocationLookupPhase,
}

impl LocationDialogState {
    pub fn new(input: TextEdit) -> Self {
        Self {
            input,
            name: TextEdit::default(),
            address: TextEdit::default(),
            error: None,
            lookup: LocationLookupPhase::Idle,
        }
    }

    pub fn is_looking_up(&self) -> bool {
        self.lookup == LocationLookupPhase::Requesting
    }
}

impl AppUiState {
    pub fn poll_location_lookup(&mut self) -> bool {
        let outcome = match &self.runtime.location_lookup {
            Some(rx) => match rx.try_recv() {
                Ok(Ok(coords)) => Some(Ok(coords)),
                Ok(Err(message)) => Some(Err(message)),
                Err(std::sync::mpsc::TryRecvError::Disconnected) => Some(Err(
                    "Couldn't get your current location. Try again.".to_owned(),
                )),
                Err(std::sync::mpsc::TryRecvError::Empty) => None,
            },
            None => None,
        };
        let Some(outcome) = outcome else {
            return false;
        };
        self.runtime.location_lookup = None;
        let Some(dialog) = self.composer.create_location_dialog.as_mut() else {
            return true;
        };
        match outcome {
            Ok(coords) => {
                dialog.input = TextEdit::new(coords.formatted());
                dialog.error = None;
                dialog.lookup = LocationLookupPhase::Idle;
            }
            Err(message) => {
                dialog.error = Some(message.clone());
                dialog.lookup = LocationLookupPhase::Failed(message);
            }
        }
        true
    }

    pub fn location_dialog_parsed(&self) -> Option<Result<Coordinates, LocationParseError>> {
        let dialog = self.composer.create_location_dialog.as_ref()?;
        let input = dialog.input.text.trim();
        (!input.is_empty()).then(|| parse_location_input(input))
    }
}

pub struct ScheduleSendDialogState {
    pub when: TextEdit,
    pub error: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PendingSchedule {
    pub chat: ChatId,
    pub draft_text: String,
}

#[derive(Default)]
pub struct ScheduledState {
    pub items: Vec<ScheduledMessageItem>,
    pub schedule_dialog: DialogSlot<ScheduleSendDialogState>,
    pub list_dialog: DialogSlot<ChatId>,
    pub pending: Option<PendingSchedule>,
}

impl AppUiState {
    pub fn apply_schedule_result(&mut self, chat: ChatId, outcome: ScheduledSendOutcome) -> bool {
        if self
            .scheduled
            .pending
            .as_ref()
            .is_none_or(|pending| pending.chat != chat)
        {
            return false;
        }
        let Some(pending) = self.scheduled.pending.take() else {
            return false;
        };
        if outcome == ScheduledSendOutcome::Failed {
            return false;
        }
        let active = self.chat.active_chat.id() == Some(&chat);
        let composer_matches = active
            && !self.composer.is_editing()
            && self.composer.pending_attachments.is_empty()
            && self.composer.composer_draft.text.trim() == pending.draft_text.trim();
        if composer_matches {
            self.composer_step(ComposerEvent::ClearAfterSend);
            self.clear_draft_after_send(&chat);
            self.request_focus_composer();
            return true;
        }
        let stored = self
            .composer
            .draft_entries
            .get(&chat)
            .map(|draft| draft.text.trim().to_owned())
            .or_else(|| self.composer.drafts.get(&chat).map(|text| text.trim().to_owned()));
        if stored.as_deref() == Some(pending.draft_text.trim()) {
            self.composer.drafts.remove(&chat);
            self.composer.draft_entries.remove(&chat);
            self.bump_chats_version();
            self.dispatch(UiCommand::SaveDraft {
                chat: chat.clone(),
                draft: None,
            });
            return true;
        }
        false
    }

    pub fn scheduled_for(&self, chat: &ChatId) -> Vec<&ScheduledMessageItem> {
        self.scheduled
            .items
            .iter()
            .filter(|item| &item.chat_id == chat)
            .collect()
    }
}
