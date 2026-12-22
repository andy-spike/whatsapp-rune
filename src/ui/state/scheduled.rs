use super::*;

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
        let Some(pending) = self
            .scheduled
            .pending
            .take()
            .filter(|pending| pending.chat == chat)
        else {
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
