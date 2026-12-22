use super::*;
use crate::domain::QuickReply;

#[derive(Clone, Debug, PartialEq)]
pub enum QuickReplyPickerPhase {
    Closed { dismissed: Option<String> },
    Open { query: String, index: usize },
}

impl Default for QuickReplyPickerPhase {
    fn default() -> Self {
        Self::Closed { dismissed: None }
    }
}

impl QuickReplyPickerPhase {
    pub fn query(&self) -> Option<&str> {
        match self {
            Self::Open { query, .. } => Some(query.as_str()),
            Self::Closed { .. } => None,
        }
    }

    pub fn index(&self) -> usize {
        match self {
            Self::Open { index, .. } => *index,
            Self::Closed { .. } => 0,
        }
    }

    pub fn is_open(&self) -> bool {
        matches!(self, Self::Open { .. })
    }
}

#[allow(clippy::large_enum_variant)]
#[derive(Clone, Debug, Default, PartialEq)]
pub enum QuickReplyEditorPhase {
    #[default]
    Closed,
    Editing {
        id: Option<String>,
        shortcut: TextEdit,
        message: TextEdit,
    },
}

impl QuickReplyEditorPhase {
    pub fn is_editing(&self) -> bool {
        matches!(self, Self::Editing { .. })
    }
}

pub enum QuickReplyEvent {
    Loaded(Vec<QuickReply>),
    StartAdd,
    StartEdit(String),
    CancelEdit,
    Save,
    Delete(String),
    SyncPicker { query: Option<String>, count: usize },
    MovePicker { delta: isize, count: usize },
    DismissPicker,
}

#[derive(Default)]
pub struct QuickRepliesState {
    pub items: Vec<QuickReply>,
    pub picker: QuickReplyPickerPhase,
    pub editor: QuickReplyEditorPhase,
}

impl QuickRepliesState {
    pub fn matching(&self) -> Vec<QuickReply> {
        let Some(query) = self.picker.query() else {
            return Vec::new();
        };
        let query = query.to_lowercase();
        let mut items: Vec<QuickReply> = self
            .items
            .iter()
            .filter(|reply| reply.shortcut.to_lowercase().starts_with(&query))
            .cloned()
            .collect();
        items.sort_by_key(|reply| reply.count.max(0));
        items.reverse();
        items
    }

    pub fn step(&mut self, event: QuickReplyEvent) -> Effect {
        match event {
            QuickReplyEvent::Loaded(items) => {
                let changed = self.items != items;
                self.items = items;
                Effect::changed(changed)
            }
            QuickReplyEvent::StartAdd => {
                let mut shortcut = TextEdit::default();
                shortcut.focused = true;
                self.editor = QuickReplyEditorPhase::Editing {
                    id: None,
                    shortcut,
                    message: TextEdit::default(),
                };
                Effect::changed(true)
            }
            QuickReplyEvent::StartEdit(id) => {
                let Some(reply) = self.items.iter().find(|reply| reply.id == id).cloned() else {
                    return Effect::none();
                };
                let mut shortcut = TextEdit::new(reply.shortcut);
                shortcut.focused = true;
                self.editor = QuickReplyEditorPhase::Editing {
                    id: Some(id),
                    shortcut,
                    message: TextEdit::new(reply.message),
                };
                Effect::changed(true)
            }
            QuickReplyEvent::CancelEdit => {
                let changed = self.editor.is_editing();
                self.editor = QuickReplyEditorPhase::Closed;
                Effect::changed(changed)
            }
            QuickReplyEvent::Save => {
                let QuickReplyEditorPhase::Editing {
                    id,
                    shortcut,
                    message,
                } = &self.editor
                else {
                    return Effect::none();
                };
                let shortcut_value = shortcut
                    .text
                    .trim()
                    .trim_start_matches('/')
                    .trim()
                    .to_owned();
                let message_value = message.text.trim().to_owned();
                if shortcut_value.is_empty() {
                    return Effect::changed(true)
                        .toast("Enter a shortcut for the quick reply", true);
                }
                if shortcut_value.chars().any(char::is_whitespace) {
                    return Effect::changed(true)
                        .toast("Quick reply shortcuts can't contain spaces", true);
                }
                if message_value.is_empty() {
                    return Effect::changed(true)
                        .toast("Enter a message for the quick reply", true);
                }
                let duplicate = self.items.iter().any(|reply| {
                    reply.shortcut.eq_ignore_ascii_case(&shortcut_value)
                        && id.as_deref() != Some(reply.id.as_str())
                });
                if duplicate {
                    return Effect::changed(true).toast("That shortcut is already in use", true);
                }
                let id = id.clone();
                self.editor = QuickReplyEditorPhase::Closed;
                Effect::changed(true).command(UiCommand::SaveQuickReply {
                    id,
                    shortcut: shortcut_value,
                    message: message_value,
                })
            }
            QuickReplyEvent::Delete(id) => {
                if self.editor.is_editing() {
                    self.editor = QuickReplyEditorPhase::Closed;
                }
                Effect::none().command(UiCommand::DeleteQuickReply { id })
            }
            QuickReplyEvent::SyncPicker { query, count } => {
                let next = match (query, &self.picker) {
                    (None, _) => QuickReplyPickerPhase::Closed { dismissed: None },
                    (Some(query), QuickReplyPickerPhase::Closed { dismissed })
                        if dismissed.as_deref() == Some(query.as_str()) =>
                    {
                        QuickReplyPickerPhase::Closed {
                            dismissed: dismissed.clone(),
                        }
                    }
                    (Some(query), QuickReplyPickerPhase::Closed { .. }) => {
                        QuickReplyPickerPhase::Open { query, index: 0 }
                    }
                    (
                        Some(query),
                        QuickReplyPickerPhase::Open {
                            query: current,
                            index,
                        },
                    ) => {
                        if current == &query {
                            QuickReplyPickerPhase::Open {
                                query,
                                index: (*index).min(count.saturating_sub(1)),
                            }
                        } else {
                            QuickReplyPickerPhase::Open { query, index: 0 }
                        }
                    }
                };
                let changed = self.picker != next;
                self.picker = next;
                Effect::changed(changed)
            }
            QuickReplyEvent::MovePicker { delta, count } => {
                let QuickReplyPickerPhase::Open { query, index } = &self.picker else {
                    return Effect::none();
                };
                if count == 0 {
                    return Effect::none();
                }
                let next = (*index as isize + delta).rem_euclid(count as isize) as usize;
                let changed = next != *index;
                self.picker = QuickReplyPickerPhase::Open {
                    query: query.clone(),
                    index: next,
                };
                Effect::changed(changed)
            }
            QuickReplyEvent::DismissPicker => {
                let QuickReplyPickerPhase::Open { query, .. } = &self.picker else {
                    return Effect::none();
                };
                self.picker = QuickReplyPickerPhase::Closed {
                    dismissed: Some(query.clone()),
                };
                Effect::changed(true)
            }
        }
    }
}

impl AppUiState {
    pub fn quick_replies_step(&mut self, event: QuickReplyEvent) -> bool {
        let effect = self.quick_replies.step(event);
        self.apply_effect(effect)
    }

    pub fn sync_quick_reply_picker(&mut self) {
        let query = crate::ui::format::command_query(
            &self.composer.composer_draft.text,
            self.composer.composer_draft.focus,
        )
        .map(|(_, query)| query.to_owned());
        let count = match &query {
            Some(query) => {
                let query = query.to_lowercase();
                self.quick_replies
                    .items
                    .iter()
                    .filter(|reply| reply.shortcut.to_lowercase().starts_with(&query))
                    .count()
            }
            None => 0,
        };
        self.quick_replies_step(QuickReplyEvent::SyncPicker { query, count });
    }
}
