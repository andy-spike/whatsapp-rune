use super::*;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RequestPhase {
    #[default]
    Idle,
    Pending,
}

impl RequestPhase {
    pub fn is_pending(self) -> bool {
        matches!(self, Self::Pending)
    }
}

#[derive(Default)]
pub enum RevealRequest {
    #[default]
    Idle,
    Pending {
        chat: ChatId,
        message_id: MessageId,
    },
}

impl RevealRequest {
    pub fn take(&mut self) -> Option<(ChatId, MessageId)> {
        match std::mem::take(self) {
            Self::Idle => None,
            Self::Pending { chat, message_id } => Some((chat, message_id)),
        }
    }

    pub fn rebind_chat(&mut self, from: &ChatId, into: &ChatId) {
        if let Self::Pending { chat, .. } = self
            && chat == from
        {
            *chat = into.clone();
        }
    }

    pub fn pending_for(&self, chat: &ChatId) -> bool {
        matches!(self, Self::Pending { chat: c, .. } if c == chat)
    }
}

pub enum ViewRequestEvent {
    RequestScrollBottom,
    ClearScrollBottom,
    RequestFocusComposer,
    ClearFocusComposer,
    RequestReveal { chat: ChatId, message_id: MessageId },
    ClearReveal,
}

pub struct ViewRequests {
    pub scroll_bottom: RequestPhase,
    pub focus_composer: RequestPhase,
    pub reveal: RevealRequest,
}

impl Default for ViewRequests {
    fn default() -> Self {
        Self {
            scroll_bottom: RequestPhase::Idle,
            focus_composer: RequestPhase::Idle,
            reveal: RevealRequest::Idle,
        }
    }
}

impl ViewRequests {
    pub fn step(&mut self, event: ViewRequestEvent) -> Effect {
        match event {
            ViewRequestEvent::RequestScrollBottom => {
                let changed = self.scroll_bottom != RequestPhase::Pending;
                self.scroll_bottom = RequestPhase::Pending;
                Effect::changed(changed)
            }
            ViewRequestEvent::ClearScrollBottom => {
                let changed = self.scroll_bottom == RequestPhase::Pending;
                self.scroll_bottom = RequestPhase::Idle;
                Effect::changed(changed)
            }
            ViewRequestEvent::RequestFocusComposer => {
                let changed = self.focus_composer != RequestPhase::Pending;
                self.focus_composer = RequestPhase::Pending;
                Effect::changed(changed)
            }
            ViewRequestEvent::ClearFocusComposer => {
                let changed = self.focus_composer == RequestPhase::Pending;
                self.focus_composer = RequestPhase::Idle;
                Effect::changed(changed)
            }
            ViewRequestEvent::RequestReveal { chat, message_id } => {
                self.reveal = RevealRequest::Pending { chat, message_id };
                Effect::changed(true)
            }
            ViewRequestEvent::ClearReveal => {
                let changed = !matches!(self.reveal, RevealRequest::Idle);
                self.reveal = RevealRequest::Idle;
                Effect::changed(changed)
            }
        }
    }

    pub fn take_reveal(&mut self) -> Option<(ChatId, MessageId)> {
        self.reveal.take()
    }

    pub fn rebind_chat(&mut self, from: &ChatId, into: &ChatId) {
        self.reveal.rebind_chat(from, into);
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum InfoDrawerPhase {
    #[default]
    Closed,
    Open,
}

impl InfoDrawerPhase {
    pub fn is_open(self) -> bool {
        matches!(self, Self::Open)
    }
}

pub enum InfoDrawerEvent {
    Open,
    Close,
    Toggle,
}

impl InfoDrawerPhase {
    pub fn step(&mut self, event: InfoDrawerEvent) -> Effect {
        let next = match event {
            InfoDrawerEvent::Open => Self::Open,
            InfoDrawerEvent::Close => Self::Closed,
            InfoDrawerEvent::Toggle => {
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
