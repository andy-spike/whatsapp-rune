use super::*;

#[derive(Default)]
pub enum TypingPhase {
    #[default]
    Idle,
    Composing {
        chat: ChatId,
        last_edit: std::time::Instant,
        last_sent: std::time::Instant,
    },
}

impl TypingPhase {
    pub fn chat(&self) -> Option<&ChatId> {
        match self {
            Self::Idle => None,
            Self::Composing { chat, .. } => Some(chat),
        }
    }

    pub fn is_composing(&self) -> bool {
        matches!(self, Self::Composing { .. })
    }
}

pub enum TypingEvent {
    DraftEdited {
        chat: ChatId,
        now: std::time::Instant,
    },
    Stop,
    StopIfChat {
        chat: ChatId,
    },
    RefreshSent {
        now: std::time::Instant,
    },
    Timeout,
}

pub struct TypingStep {
    pub changed: bool,
    pub commands: Vec<UiCommand>,
}

impl TypingStep {
    fn none() -> Self {
        Self {
            changed: false,
            commands: Vec::new(),
        }
    }
}

pub struct TypingState {
    pub phase: TypingPhase,
}

impl Default for TypingState {
    fn default() -> Self {
        Self {
            phase: TypingPhase::Idle,
        }
    }
}

impl TypingState {
    pub fn sent_for(&self) -> Option<&ChatId> {
        self.phase.chat()
    }

    pub fn rebind_chat(&mut self, from: &ChatId, into: &ChatId) {
        if let TypingPhase::Composing { chat, .. } = &mut self.phase
            && chat == from
        {
            *chat = into.clone();
        }
    }

    pub fn stop_with_chat(&mut self, chat: &ChatId) -> bool {
        let step = self.step(TypingEvent::StopIfChat { chat: chat.clone() });
        !step.commands.is_empty()
    }

    pub fn step(&mut self, event: TypingEvent) -> TypingStep {
        match event {
            TypingEvent::DraftEdited { chat, now } => match &mut self.phase {
                TypingPhase::Composing {
                    chat: active_chat,
                    last_edit,
                    last_sent,
                } if active_chat == &chat => {
                    *last_edit = now;
                    let _ = last_sent;
                    TypingStep::none()
                }
                _ => {
                    let mut commands = Vec::new();
                    if let TypingPhase::Composing { chat: active, .. } = &self.phase {
                        commands.push(UiCommand::SetTyping {
                            chat: active.clone(),
                            state: PresenceState::Available,
                        });
                    }
                    commands.push(UiCommand::SetTyping {
                        chat: chat.clone(),
                        state: PresenceState::Composing,
                    });
                    self.phase = TypingPhase::Composing {
                        chat,
                        last_edit: now,
                        last_sent: now,
                    };
                    TypingStep {
                        changed: true,
                        commands,
                    }
                }
            },
            TypingEvent::Stop => {
                let mut commands = Vec::new();
                if let TypingPhase::Composing { chat, .. } = &self.phase {
                    commands.push(UiCommand::SetTyping {
                        chat: chat.clone(),
                        state: PresenceState::Available,
                    });
                }
                let changed = self.phase.is_composing();
                self.phase = TypingPhase::Idle;
                TypingStep { changed, commands }
            }
            TypingEvent::StopIfChat { chat } => {
                let matches = matches!(&self.phase, TypingPhase::Composing { chat: active, .. } if active == &chat);
                if matches {
                    let mut commands = Vec::new();
                    if let TypingPhase::Composing { chat: active, .. } = &self.phase {
                        commands.push(UiCommand::SetTyping {
                            chat: active.clone(),
                            state: PresenceState::Available,
                        });
                    }
                    self.phase = TypingPhase::Idle;
                    TypingStep {
                        changed: true,
                        commands,
                    }
                } else {
                    TypingStep::none()
                }
            }
            TypingEvent::RefreshSent { now } => {
                if let TypingPhase::Composing { last_sent, .. } = &mut self.phase {
                    *last_sent = now;
                }
                TypingStep::none()
            }
            TypingEvent::Timeout => {
                let mut commands = Vec::new();
                if let TypingPhase::Composing { chat, .. } = &self.phase {
                    commands.push(UiCommand::SetTyping {
                        chat: chat.clone(),
                        state: PresenceState::Available,
                    });
                }
                self.phase = TypingPhase::Idle;
                TypingStep {
                    changed: true,
                    commands,
                }
            }
        }
    }
}

impl AppUiState {
    pub fn typing_draft_edited(&mut self, chat: ChatId, now: std::time::Instant) {
        let step = self.typing.step(TypingEvent::DraftEdited { chat, now });
        for command in step.commands {
            self.dispatch(command);
        }
    }

    pub fn typing_stop(&mut self) {
        let step = self.typing.step(TypingEvent::Stop);
        for command in step.commands {
            self.dispatch(command);
        }
    }

    pub fn typing_stop_for_chat(&mut self, chat: &ChatId) {
        let step = self
            .typing
            .step(TypingEvent::StopIfChat { chat: chat.clone() });
        for command in step.commands {
            self.dispatch(command);
        }
    }
}
