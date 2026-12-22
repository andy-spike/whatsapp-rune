use std::collections::HashSet;

use super::super::*;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum GlobalMediaPhase {
    #[default]
    Closed,
    Loading,
    Loaded,
}

impl GlobalMediaPhase {
    pub fn is_open(self) -> bool {
        !matches!(self, Self::Closed)
    }

    pub fn is_loading(self) -> bool {
        matches!(self, Self::Loading)
    }
}

pub struct GlobalMediaState {
    pub phase: GlobalMediaPhase,
    pub filter: MediaViewFilter,
    pub sort: MediaViewSort,
    pub messages: Vec<MessageItem>,
    pub has_more: bool,
    pub loading_more: bool,
    pub selected: HashSet<(ChatId, MessageId)>,
    pub confirm_delete: ConfirmPhase,
}

impl Default for GlobalMediaState {
    fn default() -> Self {
        Self {
            phase: GlobalMediaPhase::Closed,
            filter: MediaViewFilter::All,
            sort: MediaViewSort::Newest,
            messages: Vec::new(),
            has_more: false,
            loading_more: false,
            selected: HashSet::new(),
            confirm_delete: ConfirmPhase::default(),
        }
    }
}

impl GlobalMediaState {
    pub fn is_open(&self) -> bool {
        self.phase.is_open()
    }

    pub fn is_loading(&self) -> bool {
        self.phase.is_loading()
    }

    pub fn selected_messages(&self) -> Vec<MessageItem> {
        self.messages
            .iter()
            .filter(|m| self.selected.contains(&(m.chat_id.clone(), m.id.clone())))
            .cloned()
            .collect()
    }

    pub fn is_selected(&self, chat: &ChatId, id: &MessageId) -> bool {
        self.selected.contains(&(chat.clone(), id.clone()))
    }
}

pub const GLOBAL_MEDIA_PAGE_SIZE: usize = 60;

pub enum GlobalMediaEvent {
    Open,
    Close,
    SetFilter(MediaViewFilter),
    SetSort(MediaViewSort),
    LoadMore,
    Loaded {
        filter: MediaViewFilter,
        sort: MediaViewSort,
        before: Option<MediaViewCursor>,
        messages: Vec<MessageItem>,
        has_more: bool,
    },
    ToggleSelect {
        chat: ChatId,
        message_id: MessageId,
    },
    ClearSelection,
    RequestDelete,
    CancelDelete,
    MessageRemoved {
        chat: ChatId,
        message_id: MessageId,
    },
    MediaUpdated {
        chat: ChatId,
        message_id: MessageId,
        media: MediaMeta,
    },
    ChatRemoved {
        chat: ChatId,
    },
    ChatMerged {
        from: ChatId,
        into: ChatId,
    },
}

impl GlobalMediaState {
    fn reload_effect(&mut self, filter: MediaViewFilter, sort: MediaViewSort) -> Effect {
        self.filter = filter;
        self.sort = sort;
        self.phase = GlobalMediaPhase::Loading;
        self.messages.clear();
        self.selected.clear();
        self.has_more = false;
        self.loading_more = false;
        let _ = self.confirm_delete.step(ConfirmEvent::Cancel);
        Effect::changed(true).command(UiCommand::LoadGlobalMedia {
            filter: self.filter,
            sort: self.sort,
            before: None,
            limit: GLOBAL_MEDIA_PAGE_SIZE,
        })
    }

    pub fn step(&mut self, event: GlobalMediaEvent) -> Effect {
        match event {
            GlobalMediaEvent::Open => self.reload_effect(MediaViewFilter::All, self.sort),
            GlobalMediaEvent::Close => {
                let changed = self.phase.is_open()
                    || !self.selected.is_empty()
                    || self.confirm_delete.is_open();
                self.phase = GlobalMediaPhase::Closed;
                self.messages.clear();
                self.selected.clear();
                self.has_more = false;
                self.loading_more = false;
                self.confirm_delete.step(ConfirmEvent::Cancel);
                Effect::changed(changed)
            }
            GlobalMediaEvent::SetFilter(filter) => {
                if !self.phase.is_open() {
                    return Effect::none();
                }
                if self.filter == filter {
                    return Effect::none();
                }
                self.reload_effect(filter, self.sort)
            }
            GlobalMediaEvent::SetSort(sort) => {
                if !self.phase.is_open() {
                    return Effect::none();
                }
                if self.sort == sort {
                    return Effect::none();
                }
                self.reload_effect(self.filter, sort)
            }
            GlobalMediaEvent::LoadMore => {
                if self.phase != GlobalMediaPhase::Loaded || !self.has_more || self.loading_more {
                    return Effect::none();
                }
                let Some(cursor) = self
                    .messages
                    .last()
                    .map(|message| MediaViewCursor::for_message(message, self.sort))
                else {
                    return Effect::none();
                };
                self.loading_more = true;
                Effect::changed(true).command(UiCommand::LoadGlobalMedia {
                    filter: self.filter,
                    sort: self.sort,
                    before: Some(cursor),
                    limit: GLOBAL_MEDIA_PAGE_SIZE,
                })
            }
            GlobalMediaEvent::Loaded {
                filter,
                sort,
                before,
                messages,
                has_more,
            } => {
                if !self.phase.is_open() || filter != self.filter || sort != self.sort {
                    return Effect::none();
                }
                if before.is_some() {
                    for message in messages {
                        let key = (message.chat_id.clone(), message.id.clone());
                        if let Some(existing) = self
                            .messages
                            .iter_mut()
                            .find(|m| m.chat_id == key.0 && m.id == key.1)
                        {
                            *existing = message;
                        } else {
                            self.messages.push(message);
                        }
                    }
                } else {
                    self.messages = messages;
                    self.selected
                        .retain(|key| self.messages.iter().any(|m| (m.chat_id.clone(), m.id.clone()) == *key));
                }
                self.phase = GlobalMediaPhase::Loaded;
                self.has_more = has_more;
                self.loading_more = false;
                Effect::changed(true)
            }
            GlobalMediaEvent::ToggleSelect { chat, message_id } => {
                if !self
                    .messages
                    .iter()
                    .any(|m| m.chat_id == chat && m.id == message_id)
                {
                    return Effect::none();
                }
                let key = (chat, message_id);
                if !self.selected.remove(&key) {
                    self.selected.insert(key);
                }
                Effect::changed(true)
            }
            GlobalMediaEvent::ClearSelection => {
                let changed = !self.selected.is_empty() || self.confirm_delete.is_open();
                self.selected.clear();
                let _ = self.confirm_delete.step(ConfirmEvent::Cancel);
                Effect::changed(changed)
            }
            GlobalMediaEvent::RequestDelete => {
                if self.selected.is_empty() {
                    return Effect::none();
                }
                self.confirm_delete.step(ConfirmEvent::Request)
            }
            GlobalMediaEvent::CancelDelete => self.confirm_delete.step(ConfirmEvent::Cancel),
            GlobalMediaEvent::MessageRemoved { chat, message_id } => {
                let before = self.messages.len();
                self.messages
                    .retain(|m| !(m.chat_id == chat && m.id == message_id));
                let selected_removed = self.selected.remove(&(chat, message_id));
                let changed = self.messages.len() != before || selected_removed;
                if changed && self.selected.is_empty() && self.confirm_delete.is_open() {
                    let _ = self.confirm_delete.step(ConfirmEvent::Cancel);
                }
                Effect::changed(changed)
            }
            GlobalMediaEvent::MediaUpdated {
                chat,
                message_id,
                media,
            } => {
                let mut changed = false;
                if let Some(message) = self
                    .messages
                    .iter_mut()
                    .find(|m| m.chat_id == chat && m.id == message_id)
                    && let Some(slot) = message.kind.media_mut()
                    && *slot != media
                {
                    *slot = media;
                    changed = true;
                }
                Effect::changed(changed)
            }
            GlobalMediaEvent::ChatRemoved { chat } => {
                let before = self.messages.len();
                self.messages.retain(|m| m.chat_id != chat);
                self.selected.retain(|(c, _)| c != &chat);
                Effect::changed(self.messages.len() != before)
            }
            GlobalMediaEvent::ChatMerged { from, into } => {
                let mut changed = false;
                for message in &mut self.messages {
                    if message.chat_id == from {
                        message.chat_id = into.clone();
                        changed = true;
                    }
                }
                let moved: Vec<(ChatId, MessageId)> = self
                    .selected
                    .iter()
                    .filter(|(c, _)| c == &from)
                    .map(|(_, m)| (into.clone(), m.clone()))
                    .collect();
                if !moved.is_empty() {
                    self.selected.retain(|(c, _)| c != &from);
                    self.selected.extend(moved);
                    changed = true;
                }
                Effect::changed(changed)
            }
        }
    }
}

impl AppUiState {
    pub fn media_view_step(&mut self, event: GlobalMediaEvent) -> bool {
        let effect = self.media_view.step(event);
        self.apply_effect(effect)
    }

    pub fn open_global_media(&mut self) {
        self.chat_list.nav_section = NavSection::Media;
        self.media_view_step(GlobalMediaEvent::Open);
    }

    pub fn close_global_media(&mut self) {
        self.media_view_step(GlobalMediaEvent::Close);
    }

    pub fn toggle_global_media_selection(&mut self, chat: &ChatId, id: &MessageId) {
        self.media_view_step(GlobalMediaEvent::ToggleSelect {
            chat: chat.clone(),
            message_id: id.clone(),
        });
    }
}
