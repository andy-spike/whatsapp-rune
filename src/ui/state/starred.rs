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
}

impl StarredPhase {
    pub fn is_open(&self) -> bool {
        !matches!(self, Self::Closed)
    }

    pub fn is_loading(&self) -> bool {
        matches!(self, Self::Loading { .. })
    }

    pub fn is_all(&self) -> bool {
        matches!(self, Self::Loading { chat: None } | Self::Loaded { chat: None })
    }

    pub fn chat(&self) -> Option<&ChatId> {
        match self {
            Self::Closed => None,
            Self::Loading { chat } | Self::Loaded { chat } => chat.as_ref(),
        }
    }
}

#[allow(clippy::large_enum_variant)]
pub enum StarredEvent {
    Open {
        chat: Option<ChatId>,
    },
    Close,
    Loaded {
        chat: Option<ChatId>,
        messages: Vec<MessageItem>,
    },
    MessageUpserted(MessageItem),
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
            StarredEvent::MessageUpserted(msg) => {
                if !self.phase.is_open() {
                    return Effect::none();
                }
                let in_scope = self
                    .phase
                    .chat()
                    .is_none_or(|c| c == &msg.chat_id);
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
                    self.messages.sort_by(|a, b| {
                        b.timestamp
                            .cmp(&a.timestamp)
                            .then_with(|| b.id.cmp(&a.id))
                    });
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

    pub fn close_starred(&mut self) {
        self.starred_step(StarredEvent::Close);
    }
}
