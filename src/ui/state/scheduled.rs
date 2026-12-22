use super::*;

pub struct ScheduleSendDialogState {
    pub when: TextEdit,
    pub error: Option<String>,
}

#[derive(Default)]
pub struct ScheduledState {
    pub items: Vec<ScheduledMessageItem>,
    pub schedule_dialog: DialogSlot<ScheduleSendDialogState>,
    pub list_dialog: DialogSlot<ChatId>,
}

impl AppUiState {
    pub fn scheduled_for(&self, chat: &ChatId) -> Vec<&ScheduledMessageItem> {
        self.scheduled
            .items
            .iter()
            .filter(|item| &item.chat_id == chat)
            .collect()
    }
}
