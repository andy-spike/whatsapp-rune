use super::*;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ContextMenuTarget {
    Chat(ChatId),
    Message {
        chat_id: ChatId,
        message_id: MessageId,
    },
}

#[derive(Clone, Debug)]
pub struct ContextMenuState {
    pub target: ContextMenuTarget,
    pub at: PointerPress,
}

pub struct ForwardDialogState {
    pub sources: Vec<(ChatId, Vec<MessageId>)>,
    pub query: TextEdit,
    pub selected: HashSet<ChatId>,
}

impl ForwardDialogState {
    pub fn rebind_chat(&mut self, from: &ChatId, into: &ChatId) {
        for (chat, _) in &mut self.sources {
            if chat == from {
                *chat = into.clone();
            }
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MessageInfoPhase {
    #[default]
    Loading,
    Loaded,
}

impl MessageInfoPhase {
    pub fn is_loaded(self) -> bool {
        matches!(self, Self::Loaded)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct MessageInfoState {
    pub chat: ChatId,
    pub message_id: MessageId,
    pub receipts: Vec<MessageReceiptEntry>,
    pub phase: MessageInfoPhase,
}

impl MessageInfoState {
    pub fn is_loaded(&self) -> bool {
        self.phase.is_loaded()
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum BlockAfterChoice {
    #[default]
    Skip,
    Block,
}

impl BlockAfterChoice {
    pub fn is_block(self) -> bool {
        matches!(self, Self::Block)
    }

    pub fn toggle(self) -> Self {
        match self {
            Self::Skip => Self::Block,
            Self::Block => Self::Skip,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReportSpamState {
    pub chat: ChatId,
    pub message_id: Option<MessageId>,
    pub block_after: BlockAfterChoice,
    pub name: String,
}

impl AppUiState {
    pub fn toggle_forward_target(&mut self, id: &ChatId) {
        if let Some(fd) = self.dialogs.forward_dialog.as_mut()
            && !fd.selected.remove(id)
        {
            fd.selected.insert(id.clone());
        }
    }

    pub fn open_message_info(&mut self, chat: &ChatId, message_id: &MessageId) {
        self.dialogs.message_info.open(MessageInfoState {
            chat: chat.clone(),
            message_id: message_id.clone(),
            receipts: Vec::new(),
            phase: MessageInfoPhase::Loading,
        });
        self.dispatch(UiCommand::LoadMessageInfo {
            chat: chat.clone(),
            message_id: message_id.clone(),
        });
    }

    pub fn close_message_info(&mut self) {
        self.dialogs.message_info.close();
    }

    pub fn has_blocking_modal(&self) -> bool {
        self.labels.manage.is_open()
            || self.labels.chat_labels_dialog.is_some()
            || self.labels.message_labels_dialog.is_some()
            || self.labels.passcode_dialog.is_some()
            || self.settings_ui.is_open()
            || self.camera.is_open()
            || self.export.is_open()
            || self.storage.is_open()
            || self.storage.is_confirming()
            || self.settings_ui.privacy_exceptions_dialog.is_some()
            || self.profile.panel.is_open()
            || self.contacts.new_chat_phase.is_open()
            || self.starred.is_open()
            || self.media.gallery.is_open()
            || self.media_view.confirm_delete.is_open()
            || self
                .media
                .gallery
                .state()
                .is_some_and(|gallery| gallery.confirm_delete.is_open())
            || self.contacts.security_code.is_some()
            || self.contacts.confirm_block_user.is_some()
            || self.dialogs.report_dialog.is_some()
            || self.dialogs.account_switch.is_some()
            || self.settings_ui.db_recovery.confirm_reset_session.is_open()
            || self.settings_ui.confirm_delete_chat.is_open()
            || self.settings_ui.confirm_clear_chat.is_open()
            || self.settings_ui.confirm_delete_for_everyone.is_open()
            || self.settings_ui.confirm_bulk_delete_for_everyone.is_open()
            || self.dialogs.message_info.is_some()
            || self.dialogs.pin_picker_for.is_some()
            || self.dialogs.forward_dialog.is_some()
            || self.media.lightbox.is_open()
            || self.media.video_lightbox.is_open()
            || self.composer.create_poll_dialog.is_some()
            || self.composer.create_event_dialog.is_some()
            || self.composer.create_contact_dialog.is_some()
            || self.composer.create_location_dialog.is_some()
            || self.scheduled.schedule_dialog.is_some()
            || self.scheduled.list_dialog.is_some()
            || self.groups.create_group_dialog.is_some()
            || self.groups.join_group_dialog.is_some()
            || self.communities.create_community_dialog.is_some()
            || self.communities.confirm_deactivate_community.is_some()
            || self.communities.create_subgroup_dialog.is_some()
            || self.communities.link_subgroup_dialog.is_some()
            || self.communities.comments_dialog.is_some()
            || self.groups.add_participants_dialog.is_some()
            || self.groups.confirm_leave_group.is_some()
            || self.groups.confirm_remove_participant.is_some()
            || self.groups.participant_menu.is_some()
            || self.status.status_viewer.is_some()
            || self.status.status_viewers_dialog.is_some()
            || self.status.status_post_dialog.is_some()
            || self.channels.channel_info_dialog.is_some()
            || self.channels.channel_join_dialog.is_some()
            || self.channels.channel_editor_dialog.is_some()
            || self.channels.channel_poll_dialog.is_some()
            || self.channels.confirm_leave_channel.is_some()
            || self.channels.confirm_delete_channel.is_some()
            || self.calls.confirm_clear.is_open()
            || self.calls.link_dialog.is_open()
            || self.interactive.modal_open()
    }

    pub fn open_report_dialog(
        &mut self,
        chat: ChatId,
        message_id: Option<MessageId>,
        name: String,
    ) {
        self.dialogs.report_dialog.open(ReportSpamState {
            chat,
            message_id,
            block_after: BlockAfterChoice::Skip,
            name,
        });
    }

    pub fn close_report_dialog(&mut self) {
        self.dialogs.report_dialog.close();
    }

    pub fn toggle_report_block(&mut self) {
        if let Some(dialog) = self.dialogs.report_dialog.state_mut() {
            dialog.block_after = dialog.block_after.toggle();
        }
    }

    pub fn submit_report_dialog(&mut self) {
        let Some(dialog) = self.dialogs.report_dialog.take() else {
            return;
        };
        self.dispatch(UiCommand::ReportSpam {
            chat: dialog.chat,
            message_id: dialog.message_id,
            block_after: dialog.block_after.is_block(),
        });
    }
    pub fn resolve_account_switch(&mut self, confirm_replace: bool) {
        if self.dialogs.account_switch.take().is_some() {
            self.dispatch(UiCommand::ResolveAccountSwitch { confirm_replace });
        }
    }
}

#[derive(Default)]
pub struct DialogsState {
    pub report_dialog: DialogSlot<ReportSpamState>,
    pub account_switch: DialogSlot<AccountSwitchPrompt>,
    pub pin_picker_for: DialogSlot<(ChatId, MessageId)>,
    pub context_menu: DialogSlot<ContextMenuState>,
    pub forward_dialog: DialogSlot<ForwardDialogState>,
    pub message_info: DialogSlot<MessageInfoState>,
}
