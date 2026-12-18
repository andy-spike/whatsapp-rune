use super::*;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AttachmentFocus {
    #[default]
    None,
    Selected(usize),
}

impl AttachmentFocus {
    pub fn get(self) -> Option<usize> {
        match self {
            Self::Selected(index) => Some(index),
            Self::None => None,
        }
    }
    pub fn is_none(self) -> bool {
        matches!(self, Self::None)
    }
    pub fn is_some(self) -> bool {
        matches!(self, Self::Selected(_))
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AttachMenuPhase {
    #[default]
    Closed,
    Open,
}

impl AttachMenuPhase {
    pub fn is_open(self) -> bool {
        matches!(self, Self::Open)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum EmojiPickerPhase {
    #[default]
    Closed,
    Open,
}

impl EmojiPickerPhase {
    pub fn is_open(self) -> bool {
        matches!(self, Self::Open)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum CooldownPhase {
    #[default]
    Ready,
    Cooling {
        since: f64,
    },
}

impl CooldownPhase {
    pub fn mark(&mut self, now: f64) {
        *self = Self::Cooling { since: now };
    }

    pub fn is_cooling_at(&self, now: f64, duration: f64) -> bool {
        matches!(self, Self::Cooling { since } if (now - since).abs() < duration)
    }

    pub fn allows_at(&self, now: f64, duration: f64) -> bool {
        match self {
            Self::Ready => true,
            Self::Cooling { since } => (now - since).abs() >= duration,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MentionDismissal {
    #[default]
    Active,
    Dismissed(usize),
}

impl MentionDismissal {
    pub fn allows(self, at: usize) -> bool {
        !matches!(self, Self::Dismissed(pos) if pos == at)
    }

    pub fn dismissed_at(self) -> Option<usize> {
        match self {
            Self::Active => None,
            Self::Dismissed(at) => Some(at),
        }
    }
    pub fn set(&mut self, at: Option<usize>) {
        *self = at.map_or(Self::Active, Self::Dismissed);
    }

    pub fn clear(&mut self) {
        *self = Self::Active;
    }
}
#[derive(Default)]
pub enum ReactionOverlay {
    #[default]
    Closed,
    Picker {
        chat: ChatId,
        message_id: MessageId,
        expanded: bool,
    },
    Details {
        chat: ChatId,
        message_id: MessageId,
        emoji: Option<String>,
    },
}

impl ReactionOverlay {
    pub fn picker_target(&self) -> Option<(&ChatId, &MessageId, bool)> {
        match self {
            Self::Picker {
                chat,
                message_id,
                expanded,
            } => Some((chat, message_id, *expanded)),
            _ => None,
        }
    }

    pub fn is_picker_for(&self, chat: &ChatId, message_id: &MessageId) -> bool {
        matches!(self, Self::Picker { chat: c, message_id: m, .. } if c == chat && m == message_id)
    }

    pub fn is_details_for(&self, chat: &ChatId, message_id: &MessageId) -> bool {
        matches!(self, Self::Details { chat: c, message_id: m, .. } if c == chat && m == message_id)
    }

    pub fn has_picker(&self) -> bool {
        matches!(self, Self::Picker { .. })
    }

    pub fn has_details(&self) -> bool {
        matches!(self, Self::Details { .. })
    }

    pub fn details(&self) -> Option<(&ChatId, &MessageId, Option<&str>)> {
        match self {
            Self::Details {
                chat,
                message_id,
                emoji,
            } => Some((chat, message_id, emoji.as_deref())),
            _ => None,
        }
    }
}
