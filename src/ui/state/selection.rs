use super::*;

pub fn message_selectable(msg: &MessageItem) -> bool {
    !msg.deleted && !matches!(msg.kind, MessageKind::System(_))
}

#[derive(Default)]
pub enum SelectionState {
    #[default]
    Inactive,
    Selecting {
        chat: ChatId,
        ids: HashSet<MessageId>,
    },
}

impl SelectionState {
    pub fn is_active(&self) -> bool {
        matches!(self, Self::Selecting { .. })
    }

    pub fn active_for(&self, chat: &ChatId) -> bool {
        matches!(self, Self::Selecting { chat: active, .. } if active == chat)
    }

    pub fn contains(&self, chat: &ChatId, id: &MessageId) -> bool {
        matches!(self, Self::Selecting { chat: active, ids } if active == chat && ids.contains(id))
    }

    pub fn selected_set(&self) -> Option<(&ChatId, &HashSet<MessageId>)> {
        match self {
            Self::Inactive => None,
            Self::Selecting { chat, ids } => Some((chat, ids)),
        }
    }
}

pub enum SelectionEvent {
    Begin {
        chat: ChatId,
        id: MessageId,
        selectable: bool,
    },
    Toggle {
        chat: ChatId,
        id: MessageId,
        selectable: bool,
    },
    Cancel,
    MessageRemoved {
        chat: ChatId,
        message_id: MessageId,
    },
    ChatMerged {
        from: ChatId,
        into: ChatId,
    },
    ChatRemoved {
        chat: ChatId,
    },
    DeleteForEveryone {
        chat: ChatId,
        ids: Vec<MessageId>,
    },
    DeleteForMe {
        chat: ChatId,
        ids: Vec<MessageId>,
    },
}

impl SelectionState {
    pub fn step(&mut self, event: SelectionEvent) -> Effect {
        match event {
            SelectionEvent::Begin {
                chat,
                id,
                selectable,
            } => {
                if !selectable {
                    return Effect::none();
                }
                *self = Self::Selecting {
                    chat,
                    ids: HashSet::from([id]),
                };
                Effect::changed(true)
            }
            SelectionEvent::Toggle {
                chat,
                id,
                selectable,
            } => {
                if !selectable {
                    return Effect::none();
                }
                if !self.active_for(&chat) {
                    *self = Self::Selecting {
                        chat: chat.clone(),
                        ids: HashSet::new(),
                    };
                }
                if let Self::Selecting { ids, .. } = self
                    && !ids.remove(&id)
                {
                    ids.insert(id);
                }
                Effect::changed(true)
            }
            SelectionEvent::Cancel => {
                let changed = self.is_active();
                *self = Self::Inactive;
                Effect::changed(changed)
            }
            SelectionEvent::MessageRemoved { chat, message_id } => {
                if let Self::Selecting { chat: active, ids } = self
                    && active == &chat
                {
                    let changed = ids.remove(&message_id);
                    return Effect::changed(changed);
                }
                Effect::none()
            }
            SelectionEvent::ChatMerged { from, into } => {
                if let Self::Selecting { chat, .. } = self
                    && chat == &from
                {
                    *chat = into;
                    return Effect::changed(true);
                }
                Effect::none()
            }
            SelectionEvent::ChatRemoved { chat } => {
                if self.active_for(&chat) {
                    *self = Self::Inactive;
                    return Effect::changed(true);
                }
                Effect::none()
            }
            SelectionEvent::DeleteForEveryone { chat, ids } => {
                let mut effect = Effect::none();
                for message_id in ids {
                    effect
                        .sides
                        .push(SideEffect::Command(UiCommand::DeleteMessage {
                            chat: chat.clone(),
                            message_id,
                            for_everyone: true,
                        }));
                }
                if self.active_for(&chat) {
                    *self = Self::Inactive;
                    effect.changed = true;
                }
                effect
            }
            SelectionEvent::DeleteForMe { chat, ids } => {
                let mut effect = Effect::none();
                for message_id in ids {
                    effect
                        .sides
                        .push(SideEffect::Command(UiCommand::DeleteMessage {
                            chat: chat.clone(),
                            message_id,
                            for_everyone: false,
                        }));
                }
                effect.changed = true;
                *self = Self::Inactive;
                effect
            }
        }
    }
}

impl AppUiState {
    pub fn selection_step(&mut self, event: SelectionEvent) -> bool {
        let effect = self.chat.selection.step(event);
        self.apply_effect(effect)
    }

    pub fn selection_active_for(&self, chat: &ChatId) -> bool {
        self.chat.selection.active_for(chat)
    }

    pub fn is_message_selected(&self, chat: &ChatId, id: &MessageId) -> bool {
        self.chat.selection.contains(chat, id)
    }

    pub fn begin_message_selection(&mut self, chat: &ChatId, id: &MessageId) -> bool {
        let selectable = self.message(chat, id).is_some_and(message_selectable);
        if !selectable {
            return false;
        }
        self.selection_step(SelectionEvent::Begin {
            chat: chat.clone(),
            id: id.clone(),
            selectable,
        });
        true
    }

    pub fn toggle_message_selection(&mut self, chat: &ChatId, id: &MessageId) {
        let selectable = self.message(chat, id).is_some_and(message_selectable);
        if !selectable {
            return;
        }
        self.selection_step(SelectionEvent::Toggle {
            chat: chat.clone(),
            id: id.clone(),
            selectable,
        });
    }

    pub fn cancel_message_selection(&mut self) {
        self.selection_step(SelectionEvent::Cancel);
    }

    pub fn selected_message_ids_in_order(&self, chat: &ChatId) -> Vec<MessageId> {
        let Some((selected_chat, selected)) = self.chat.selection.selected_set() else {
            return Vec::new();
        };
        if selected_chat != chat || selected.is_empty() {
            return Vec::new();
        }
        let mut ids: Vec<MessageId> = self
            .chat
            .messages
            .get(chat)
            .map(|list| {
                list.iter()
                    .filter(|msg| selected.contains(&msg.id) && !msg.deleted)
                    .map(|msg| msg.id.clone())
                    .collect()
            })
            .unwrap_or_default();
        if ids.len() < selected.len() {
            let mut remaining: Vec<MessageId> = selected
                .iter()
                .filter(|id| !ids.contains(id))
                .filter(|id| self.message(chat, id).is_some_and(|msg| !msg.deleted))
                .cloned()
                .collect();
            remaining.sort();
            ids.extend(remaining);
        }
        ids
    }

    fn selected_starrable_ids(&self, chat: &ChatId) -> Vec<MessageId> {
        self.selected_message_ids_in_order(chat)
            .into_iter()
            .filter(|id| self.message(chat, id).is_some_and(|msg| !msg.view_once))
            .collect()
    }

    pub fn selected_should_star(&self, chat: &ChatId) -> bool {
        let ids = self.selected_starrable_ids(chat);
        if ids.is_empty() {
            return true;
        }
        ids.iter()
            .any(|id| self.message(chat, id).is_some_and(|msg| !msg.starred))
    }

    pub fn toggle_selected_stars(&mut self, chat: &ChatId) -> bool {
        let ids = self.selected_starrable_ids(chat);
        if ids.is_empty() {
            return false;
        }
        let starred = ids
            .iter()
            .any(|id| self.message(chat, id).is_some_and(|msg| !msg.starred));
        let mut effect = Effect::none();
        for id in &ids {
            if let Some(msg) = self.message_mut(chat, id) {
                msg.starred = starred;
            }
            effect
                .sides
                .push(SideEffect::Command(UiCommand::SetStarred {
                    chat: chat.clone(),
                    message_id: id.clone(),
                    starred,
                }));
        }
        self.apply_effect(effect);
        true
    }

    pub fn selected_can_delete_for_everyone(&self, chat: &ChatId) -> bool {
        let Some((selected_chat, selected)) = self.chat.selection.selected_set() else {
            return false;
        };
        if selected_chat != chat || selected.is_empty() {
            return false;
        }
        let admin = self.is_own_user_group_admin(chat);
        selected.iter().all(|id| {
            self.message(chat, id)
                .is_some_and(|msg| !msg.deleted && (msg.outgoing || admin))
        })
    }

    pub fn request_delete_selected_for_everyone(&mut self, chat: &ChatId) -> bool {
        if !self.selected_can_delete_for_everyone(chat) {
            return false;
        }
        let ids = self.selected_message_ids_in_order(chat);
        if ids.is_empty() {
            return false;
        }
        self.settings_step(SettingsEvent::RequestBulkDelete(chat.clone(), ids));
        true
    }

    pub fn confirm_delete_selected_for_everyone(&mut self) -> bool {
        let Some((chat, ids)) = self
            .settings_ui
            .confirm_bulk_delete_for_everyone
            .take_state()
        else {
            return false;
        };
        self.selection_step(SelectionEvent::DeleteForEveryone { chat, ids });
        true
    }

    pub fn delete_selected_for_me(&mut self, chat: &ChatId) -> bool {
        let ids = self.selected_message_ids_in_order(chat);
        if ids.is_empty() {
            return false;
        }
        self.selection_step(SelectionEvent::DeleteForMe {
            chat: chat.clone(),
            ids,
        });
        true
    }
}
