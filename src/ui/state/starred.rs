use super::*;

#[derive(Default)]
pub enum StarredPhase {
    #[default]
    Closed,
    Loading {
        chat: Option<ChatId>,
    },
    Loaded {
        chat: Option<ChatId>,
    },
    LoadingLabel {
        label_id: String,
    },
    LoadedLabel {
        label_id: String,
    },
}

impl StarredPhase {
    pub fn is_open(&self) -> bool {
        !matches!(self, Self::Closed)
    }

    pub fn is_loading(&self) -> bool {
        matches!(
            self,
            Self::Loading { .. } | Self::LoadingLabel { .. }
        )
    }

    pub fn is_all(&self) -> bool {
        matches!(
            self,
            Self::Loading { chat: None } | Self::Loaded { chat: None }
        )
    }

    pub fn chat(&self) -> Option<&ChatId> {
        match self {
            Self::Closed
            | Self::LoadingLabel { .. }
            | Self::LoadedLabel { .. } => None,
            Self::Loading { chat } | Self::Loaded { chat } => chat.as_ref(),
        }
    }

    pub fn label(&self) -> Option<&str> {
        match self {
            Self::LoadingLabel { label_id } | Self::LoadedLabel { label_id } => {
                Some(label_id.as_str())
            }
            _ => None,
        }
    }
}

#[allow(clippy::large_enum_variant)]
pub enum StarredEvent {
    Open {
        chat: Option<ChatId>,
    },
    OpenLabel {
        label_id: String,
    },
    Close,
    Loaded {
        chat: Option<ChatId>,
        messages: Vec<MessageItem>,
    },
    LabeledLoaded {
        label_id: String,
        messages: Vec<MessageItem>,
    },
    MessageUpserted {
        message: MessageItem,
        chat_locked: bool,
        locked_accessible: bool,
    },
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
    LabelDeleted {
        label_id: String,
    },
}

#[derive(Default)]
pub struct StarredState {
    pub phase: StarredPhase,
    pub messages: Vec<MessageItem>,
}

impl StarredState {
    pub fn is_open(&self) -> bool {
        self.phase.is_open()
    }

    pub fn is_loading(&self) -> bool {
        self.phase.is_loading()
    }

    pub fn is_all(&self) -> bool {
        self.phase.is_all()
    }

    pub fn label(&self) -> Option<&str> {
        self.phase.label()
    }

    pub fn step(&mut self, event: StarredEvent) -> Effect {
        match event {
            StarredEvent::Open { chat } => {
                self.phase = StarredPhase::Loading { chat: chat.clone() };
                self.messages.clear();
                Effect::changed(true).command(UiCommand::LoadStarredMessages {
                    chat,
                    limit: crate::ui::starred::STARRED_LIMIT,
                })
            }
            StarredEvent::OpenLabel { label_id } => {
                self.phase = StarredPhase::LoadingLabel {
                    label_id: label_id.clone(),
                };
                self.messages.clear();
                Effect::changed(true).command(UiCommand::LoadLabeledMessages {
                    label_id,
                    limit: crate::ui::starred::STARRED_LIMIT,
                })
            }
            StarredEvent::Close => {
                let changed = self.phase.is_open();
                self.phase = StarredPhase::Closed;
                self.messages.clear();
                Effect::changed(changed)
            }
            StarredEvent::Loaded { chat, messages } => match &self.phase {
                StarredPhase::Loading { chat: active } | StarredPhase::Loaded { chat: active }
                    if active == &chat =>
                {
                    self.messages = messages;
                    self.phase = StarredPhase::Loaded { chat };
                    Effect::changed(true)
                }
                _ => Effect::none(),
            },
            StarredEvent::LabeledLoaded { label_id, messages } => match &self.phase {
                StarredPhase::LoadingLabel {
                    label_id: active,
                }
                | StarredPhase::LoadedLabel {
                    label_id: active,
                } if active == &label_id => {
                    self.messages = messages;
                    self.phase = StarredPhase::LoadedLabel { label_id };
                    Effect::changed(true)
                }
                _ => Effect::none(),
            },
            StarredEvent::MessageUpserted {
                message: msg,
                chat_locked,
                locked_accessible,
            } => {
                if !self.phase.is_open() {
                    return Effect::none();
                }
                let viewing_unlocked_chat =
                    self.phase.chat() == Some(&msg.chat_id) && locked_accessible;
                if chat_locked && !viewing_unlocked_chat {
                    let before = self.messages.len();
                    self.messages
                        .retain(|m| !(m.chat_id == msg.chat_id && m.id == msg.id));
                    return Effect::changed(self.messages.len() != before);
                }
                if let Some(label_id) = self.phase.label().map(str::to_owned) {
                    let carries = !msg.deleted && msg.label_ids.iter().any(|id| id == &label_id);
                    if !carries {
                        let before = self.messages.len();
                        self.messages
                            .retain(|m| !(m.chat_id == msg.chat_id && m.id == msg.id));
                        return Effect::changed(self.messages.len() != before);
                    }
                    let existing = self
                        .messages
                        .iter()
                        .position(|m| m.chat_id == msg.chat_id && m.id == msg.id);
                    let changed = existing
                        .map(|index| self.messages[index] != msg)
                        .unwrap_or(true);
                    if changed {
                        match existing {
                            Some(index) => self.messages[index] = msg,
                            None => self.messages.push(msg),
                        }
                        self.messages.sort_by_key(|m| std::cmp::Reverse(m.cursor()));
                    }
                    return Effect::changed(changed);
                }
                let in_scope = self.phase.chat().is_none_or(|c| c == &msg.chat_id);
                if !msg.starred || msg.deleted {
                    let before = self.messages.len();
                    self.messages
                        .retain(|m| !(m.chat_id == msg.chat_id && m.id == msg.id));
                    return Effect::changed(self.messages.len() != before);
                }
                if !in_scope {
                    return Effect::none();
                }
                let existing = self
                    .messages
                    .iter()
                    .position(|m| m.chat_id == msg.chat_id && m.id == msg.id);
                let changed = existing
                    .map(|index| self.messages[index] != msg)
                    .unwrap_or(true);
                if changed {
                    match existing {
                        Some(index) => self.messages[index] = msg,
                        None => self.messages.push(msg),
                    }
                    self.messages.sort_by_key(|m| std::cmp::Reverse(m.cursor()));
                }
                Effect::changed(changed)
            }
            StarredEvent::MessageRemoved { chat, message_id } => {
                let before = self.messages.len();
                self.messages
                    .retain(|m| !(m.chat_id == chat && m.id == message_id));
                Effect::changed(self.messages.len() != before)
            }
            StarredEvent::ChatMerged { from, into } => {
                match &mut self.phase {
                    StarredPhase::Loading { chat: Some(chat) }
                    | StarredPhase::Loaded { chat: Some(chat) }
                        if chat == &from =>
                    {
                        *chat = into;
                        return Effect::changed(true);
                    }
                    _ => {}
                }
                Effect::none()
            }
            StarredEvent::ChatRemoved { chat } => {
                if self.phase.is_open() && self.phase.chat() == Some(&chat) {
                    self.phase = StarredPhase::Closed;
                    self.messages.clear();
                    return Effect::changed(true);
                }
                Effect::none()
            }
            StarredEvent::LabelDeleted { label_id } => {
                if self.phase.label() == Some(label_id.as_str()) {
                    self.phase = StarredPhase::Closed;
                    self.messages.clear();
                    return Effect::changed(true);
                }
                Effect::none()
            }
        }
    }
}

impl AppUiState {
    pub fn starred_step(&mut self, event: StarredEvent) -> bool {
        let effect = self.starred.step(event);
        self.apply_effect(effect)
    }

    pub fn open_starred(&mut self, chat: Option<ChatId>) {
        self.starred_step(StarredEvent::Open { chat });
    }

    pub fn open_labeled_messages(&mut self, label_id: String) {
        self.starred_step(StarredEvent::OpenLabel { label_id });
    }

    pub fn close_starred(&mut self) {
        self.starred_step(StarredEvent::Close);
    }

    pub(crate) fn filter_starred_messages(
        &self,
        chat: &Option<ChatId>,
        messages: Vec<MessageItem>,
    ) -> Vec<MessageItem> {
        match chat {
            None => messages
                .into_iter()
                .filter(|m| self.chat_by_id(&m.chat_id).is_none_or(|c| !c.locked))
                .collect(),
            Some(chat_id) => {
                if self.chat_by_id(chat_id).is_some_and(|c| c.locked)
                    && !self.locked_chats_accessible()
                {
                    Vec::new()
                } else {
                    messages
                }
            }
        }
    }

    pub(crate) fn filter_labeled_messages(&self, messages: Vec<MessageItem>) -> Vec<MessageItem> {
        messages
            .into_iter()
            .filter(|m| self.chat_by_id(&m.chat_id).is_none_or(|c| !c.locked))
            .collect()
    }
}

#[derive(Default)]
pub enum LabelMessagesPhase {
    #[default]
    Idle,
    Loading {
        label_id: String,
    },
    Loaded {
        label_id: String,
        messages: Vec<MessageItem>,
    },
}

pub enum LabelMessagesEvent {
    Select { label_id: String },
    Loaded {
        label_id: String,
        messages: Vec<MessageItem>,
    },
    Clear,
}

impl LabelMessagesPhase {
    pub fn label(&self) -> Option<&str> {
        match self {
            Self::Loading { label_id } | Self::Loaded { label_id, .. } => Some(label_id.as_str()),
            Self::Idle => None,
        }
    }

    pub fn messages_for(&self, label_id: &str) -> &[MessageItem] {
        match self {
            Self::Loaded {
                label_id: active,
                messages,
            } if active == label_id => messages,
            _ => &[],
        }
    }

    pub fn count_for(&self, label_id: &str) -> usize {
        self.messages_for(label_id).len()
    }

    pub fn step(&mut self, event: LabelMessagesEvent) -> Effect {
        match event {
            LabelMessagesEvent::Select { label_id } => {
                let changed = self.label() != Some(label_id.as_str());
                *self = Self::Loading {
                    label_id: label_id.clone(),
                };
                Effect::changed(changed).command(UiCommand::LoadLabeledMessages {
                    label_id,
                    limit: crate::ui::starred::STARRED_LIMIT,
                })
            }
            LabelMessagesEvent::Loaded { label_id, messages } => {
                if self.label() != Some(label_id.as_str()) {
                    return Effect::none();
                }
                let changed = match self {
                    Self::Loaded {
                        messages: old, ..
                    } => old != &messages,
                    _ => true,
                };
                *self = Self::Loaded { label_id, messages };
                Effect::changed(changed)
            }
            LabelMessagesEvent::Clear => {
                let changed = !matches!(self, Self::Idle);
                *self = Self::Idle;
                Effect::changed(changed)
            }
        }
    }
}

impl AppUiState {
    pub fn label_messages_step(&mut self, event: LabelMessagesEvent) -> bool {
        let effect = self.label_messages.step(event);
        let changed = self.apply_effect(effect);
        if changed {
            self.bump_chats_version();
        }
        changed
    }
}
