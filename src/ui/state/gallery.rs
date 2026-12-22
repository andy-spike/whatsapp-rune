use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GalleryTab {
    Media,
    Links,
    Docs,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GalleryPhase {
    Loading,
    Loaded,
}

pub struct ChatGalleryState {
    pub chat: ChatId,
    pub tab: GalleryTab,
    pub messages: Vec<MessageItem>,
    pub phase: GalleryPhase,
    pub selected: HashSet<(ChatId, MessageId)>,
    pub confirm_delete: ConfirmPhase,
}

impl ChatGalleryState {
    pub fn is_loading(&self) -> bool {
        self.phase == GalleryPhase::Loading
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

#[derive(Default)]
pub enum GallerySlot {
    #[default]
    Closed,
    Open(ChatGalleryState),
}

impl GallerySlot {
    pub fn state(&self) -> Option<&ChatGalleryState> {
        match self {
            Self::Closed => None,
            Self::Open(gallery) => Some(gallery),
        }
    }

    pub fn state_mut(&mut self) -> Option<&mut ChatGalleryState> {
        match self {
            Self::Closed => None,
            Self::Open(gallery) => Some(gallery),
        }
    }

    pub fn is_open(&self) -> bool {
        matches!(self, Self::Open(_))
    }

    pub fn is_for_chat(&self, chat: &ChatId) -> bool {
        matches!(self, Self::Open(gallery) if &gallery.chat == chat)
    }
}

pub enum GalleryEvent {
    Open {
        chat: ChatId,
        cached: Option<Vec<MessageItem>>,
    },
    Close,
    SelectTab(GalleryTab),
    Loaded {
        chat: ChatId,
        messages: Vec<MessageItem>,
    },
    ChatRemoved {
        chat: ChatId,
    },
    ChatMerged {
        from: ChatId,
        into: ChatId,
    },
    MessageRemoved {
        chat: ChatId,
        message_id: MessageId,
    },
    MediaUpdated {
        chat: ChatId,
        message_id: MessageId,
        media: MediaMeta,
    },
    ToggleSelect {
        chat: ChatId,
        message_id: MessageId,
    },
    ClearSelection,
    RequestDelete,
    CancelDelete,
}

impl GallerySlot {
    pub fn step(&mut self, event: GalleryEvent) -> Effect {
        match event {
            GalleryEvent::Open { chat, cached } => {
                let phase = if cached.is_some() {
                    GalleryPhase::Loaded
                } else {
                    GalleryPhase::Loading
                };
                *self = Self::Open(ChatGalleryState {
                    chat: chat.clone(),
                    tab: GalleryTab::Media,
                    messages: cached.unwrap_or_default(),
                    phase,
                    selected: HashSet::new(),
                    confirm_delete: ConfirmPhase::default(),
                });
                Effect::changed(true).command(UiCommand::LoadChatGallery {
                    chat,
                    limit: crate::ui::gallery::GALLERY_LIMIT,
                })
            }
            GalleryEvent::Close => {
                let changed = self.is_open();
                *self = Self::Closed;
                Effect::changed(changed)
            }
            GalleryEvent::SelectTab(tab) => {
                if let Self::Open(gallery) = self {
                    let changed = gallery.tab != tab;
                    gallery.tab = tab;
                    return Effect::changed(changed);
                }
                Effect::none()
            }
            GalleryEvent::Loaded { chat, messages } => {
                if let Self::Open(gallery) = self
                    && gallery.chat == chat
                {
                    gallery.messages = messages;
                    gallery.phase = GalleryPhase::Loaded;
                    gallery
                        .selected
                        .retain(|key| gallery.messages.iter().any(|m| (m.chat_id.clone(), m.id.clone()) == *key));
                    return Effect::changed(true);
                }
                Effect::none()
            }
            GalleryEvent::ChatRemoved { chat } => {
                if self.is_for_chat(&chat) {
                    *self = Self::Closed;
                    return Effect::changed(true);
                }
                Effect::none()
            }
            GalleryEvent::ChatMerged { from, into } => {
                if let Self::Open(gallery) = self
                    && gallery.chat == from
                {
                    gallery.chat = into;
                    return Effect::changed(true);
                }
                Effect::none()
            }
            GalleryEvent::MessageRemoved { chat, message_id } => {
                if let Self::Open(gallery) = self
                    && gallery.chat == chat
                {
                    let before = gallery.messages.len();
                    gallery
                        .messages
                        .retain(|m| !(m.chat_id == chat && m.id == message_id));
                    gallery.selected.remove(&(chat, message_id));
                    return Effect::changed(gallery.messages.len() != before);
                }
                Effect::none()
            }
            GalleryEvent::MediaUpdated {
                chat,
                message_id,
                media,
            } => {
                if let Self::Open(gallery) = self
                    && gallery.chat == chat
                    && let Some(message) = gallery.messages.iter_mut().find(|m| m.id == message_id)
                    && let Some(slot) = message.kind.media_mut()
                    && *slot != media
                {
                    *slot = media;
                    return Effect::changed(true);
                }
                Effect::none()
            }
            GalleryEvent::ToggleSelect { chat, message_id } => {
                if let Self::Open(gallery) = self
                    && gallery.chat == chat
                {
                    if !gallery
                        .messages
                        .iter()
                        .any(|m| m.chat_id == chat && m.id == message_id)
                    {
                        return Effect::none();
                    }
                    let key = (chat, message_id);
                    if !gallery.selected.remove(&key) {
                        gallery.selected.insert(key);
                    }
                    return Effect::changed(true);
                }
                Effect::none()
            }
            GalleryEvent::ClearSelection => {
                if let Self::Open(gallery) = self {
                    let changed =
                        !gallery.selected.is_empty() || gallery.confirm_delete.is_open();
                    gallery.selected.clear();
                    let _ = gallery.confirm_delete.step(ConfirmEvent::Cancel);
                    return Effect::changed(changed);
                }
                Effect::none()
            }
            GalleryEvent::RequestDelete => {
                if let Self::Open(gallery) = self {
                    if gallery.selected.is_empty() {
                        return Effect::none();
                    }
                    return gallery.confirm_delete.step(ConfirmEvent::Request);
                }
                Effect::none()
            }
            GalleryEvent::CancelDelete => {
                if let Self::Open(gallery) = self {
                    return gallery.confirm_delete.step(ConfirmEvent::Cancel);
                }
                Effect::none()
            }
        }
    }
}

impl AppUiState {
    pub fn open_gallery(&mut self, chat: ChatId) {
        let cached = self.media.gallery_cache.get(&chat).cloned();
        let effect = self.media.gallery.step(GalleryEvent::Open { chat, cached });
        self.apply_effect(effect);
    }

    pub fn close_gallery(&mut self) {
        let effect = self.media.gallery.step(GalleryEvent::Close);
        self.apply_effect(effect);
    }

    pub fn select_gallery_tab(&mut self, tab: GalleryTab) {
        let effect = self.media.gallery.step(GalleryEvent::SelectTab(tab));
        self.apply_effect(effect);
    }

    pub fn toggle_gallery_selection(&mut self, chat: &ChatId, id: &MessageId) {
        let effect = self.media.gallery.step(GalleryEvent::ToggleSelect {
            chat: chat.clone(),
            message_id: id.clone(),
        });
        self.apply_effect(effect);
    }

    pub fn clear_gallery_selection(&mut self) {
        let effect = self.media.gallery.step(GalleryEvent::ClearSelection);
        self.apply_effect(effect);
    }

    pub fn request_gallery_delete(&mut self) {
        let effect = self.media.gallery.step(GalleryEvent::RequestDelete);
        self.apply_effect(effect);
    }

    pub fn cancel_gallery_delete(&mut self) {
        let effect = self.media.gallery.step(GalleryEvent::CancelDelete);
        self.apply_effect(effect);
    }

    pub fn request_gallery_download(&mut self, chat: &ChatId, message_id: &MessageId) -> bool {
        let Some(message) = self.media.gallery.state_mut().and_then(|gallery| {
            (gallery.chat == *chat)
                .then(|| gallery.messages.iter_mut().find(|m| &m.id == message_id))
                .flatten()
        }) else {
            return false;
        };
        let Some(media) = message.kind.media_mut() else {
            return false;
        };
        if matches!(media.status, MediaStatus::Downloading(_)) {
            return false;
        }
        media.status = MediaStatus::Downloading(0.0);
        self.dispatch(UiCommand::DownloadMedia {
            chat: chat.clone(),
            message_id: message_id.clone(),
        });
        true
    }

    pub(crate) fn request_gallery_preview(&mut self, chat: &ChatId) {
        if self.media.gallery_cache.contains_key(chat) {
            return;
        }
        if self.media.gallery.is_for_chat(chat) {
            return;
        }
        self.dispatch(UiCommand::LoadChatGallery {
            chat: chat.clone(),
            limit: crate::ui::gallery::GALLERY_LIMIT,
        });
    }
}
