use super::*;

use crate::domain::QuickReply;

impl Core {
    pub fn quick_replies(&self) -> Vec<QuickReply> {
        self.checked(self.store.list_quick_replies())
            .unwrap_or_default()
    }

    pub fn emit_quick_replies(&self) {
        self.emit(BackendEvent::QuickRepliesLoaded(self.quick_replies()));
    }
}
