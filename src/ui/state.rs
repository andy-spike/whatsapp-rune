use std::cell::RefCell;
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::PathBuf;

use rune::{Image, ImageCache, ImageId, Live, PointerPress, TextEdit};

use crate::bridge::{AppBridge, BackendEvent, UiCommand};
use crate::domain::{
    AppSettings, AuthPrompt, ChatFilter, ChatId, ChatSummary, ConnectionState, ContactInfo,
    GroupInfo, MessageId, MessageItem, PresenceState, QuotedMessage, SearchHit, UserId,
};

pub const DEFAULT_MESSAGE_PAGE_SIZE: usize = 50;
const PINNED_IMAGE_CAPACITY: usize = 256;

#[derive(Default)]
pub struct ImagePinCache {
    order: VecDeque<(ImageId, Image)>,
    ids: HashSet<ImageId>,
}

impl ImagePinCache {
    pub fn pin(&mut self, image: &Image) {
        let id = image.id();
        if self.ids.contains(&id) {
            return;
        }
        if self.order.len() >= PINNED_IMAGE_CAPACITY
            && let Some((evicted, _)) = self.order.pop_front()
        {
            self.ids.remove(&evicted);
        }
        self.ids.insert(id);
        self.order.push_back((id, image.clone()));
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ToastEntry {
    pub id: u64,
    pub message: String,
    pub is_error: bool,
}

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

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LightboxState {
    pub chat_id: ChatId,
    pub message_id: MessageId,
    pub path: PathBuf,
    pub caption: Option<String>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum VoiceRecordingAction {
    #[default]
    None,
    Send,
    Cancel,
}

pub struct ForwardDialogState {
    pub from_chat: ChatId,
    pub message_ids: Vec<MessageId>,
    pub query: TextEdit,
    pub selected: HashSet<ChatId>,
}

pub struct AppUiState {
    pub connection: ConnectionState,
    pub auth: AuthPrompt,
    pub pairing_phone_mode: bool,
    pub phone_input: TextEdit,

    pub chats: Vec<ChatSummary>,
    pub filter: ChatFilter,
    pub active_chat: Option<ChatId>,
    pub search_input: TextEdit,
    pub search_active: bool,
    pub search_request_id: u64,
    pub search_hits: Vec<SearchHit>,
    pub quick_switcher_open: bool,
    pub quick_switcher_input: TextEdit,
    pub quick_switcher_index: usize,

    pub messages: HashMap<ChatId, Vec<MessageItem>>,
    pub has_more: HashMap<ChatId, bool>,
    pub loading_older: HashSet<ChatId>,
    pub highlighted_message: Option<MessageId>,
    pub composer_draft: TextEdit,
    pub drafts: HashMap<ChatId, String>,
    pub reply_to: Option<QuotedMessage>,
    pub editing_message: Option<(ChatId, MessageId)>,
    pub emoji_picker_open: bool,
    pub emoji_search: TextEdit,
    pub emoji_category: usize,
    pub reaction_picker_for: Option<(ChatId, MessageId)>,
    pub typing_sent_for: Option<ChatId>,

    pub presences: HashMap<ChatId, PresenceState>,
    pub contacts: HashMap<UserId, ContactInfo>,
    pub group_info: HashMap<ChatId, GroupInfo>,
    pub info_drawer_open: bool,
    pub settings_open: bool,
    pub confirm_logout: bool,
    pub settings: AppSettings,

    pub context_menu: Option<ContextMenuState>,
    pub forward_dialog: Option<ForwardDialogState>,
    pub lightbox: Option<LightboxState>,
    pub lightbox_zoom: f32,
    pub toasts: Vec<ToastEntry>,
    pub next_toast_id: u64,
    pub recording_voice: bool,
    pub recording_elapsed_secs: f32,
    pub recording_level: Live<f32>,
    pub voice_recording_action: VoiceRecordingAction,
    pub playing_audio: Option<(ChatId, MessageId)>,
    pub image_cache: Option<ImageCache>,
    pub pinned_images: RefCell<ImagePinCache>,

    pub window_focused: bool,
    pub window_visible: bool,

    pub bridge: Option<AppBridge>,
    pub dispatched_commands: Vec<UiCommand>,
}

impl Default for AppUiState {
    fn default() -> Self {
        Self {
            connection: ConnectionState::Unlinked,
            auth: AuthPrompt::None,
            pairing_phone_mode: false,
            phone_input: TextEdit::default(),
            chats: Vec::new(),
            filter: ChatFilter::All,
            active_chat: None,
            search_input: TextEdit::default(),
            search_active: false,
            search_request_id: 0,
            search_hits: Vec::new(),
            quick_switcher_open: false,
            quick_switcher_input: TextEdit::default(),
            quick_switcher_index: 0,
            messages: HashMap::new(),
            has_more: HashMap::new(),
            loading_older: HashSet::new(),
            highlighted_message: None,
            composer_draft: TextEdit::default(),
            drafts: HashMap::new(),
            reply_to: None,
            editing_message: None,
            emoji_picker_open: false,
            emoji_search: TextEdit::default(),
            emoji_category: 0,
            reaction_picker_for: None,
            typing_sent_for: None,
            presences: HashMap::new(),
            contacts: HashMap::new(),
            group_info: HashMap::new(),
            info_drawer_open: false,
            settings_open: false,
            confirm_logout: false,
            settings: AppSettings::default(),
            context_menu: None,
            forward_dialog: None,
            lightbox: None,
            lightbox_zoom: 1.0,
            toasts: Vec::new(),
            next_toast_id: 1,
            recording_voice: false,
            recording_elapsed_secs: 0.0,
            recording_level: Live::new(0.0),
            voice_recording_action: VoiceRecordingAction::None,
            playing_audio: None,
            image_cache: None,
            pinned_images: RefCell::new(ImagePinCache::default()),
            window_focused: true,
            window_visible: true,
            bridge: None,
            dispatched_commands: Vec::new(),
        }
    }
}

impl AppUiState {
    pub fn pin_image(&self, image: &Image) {
        self.pinned_images.borrow_mut().pin(image);
    }

    pub fn dispatch(&mut self, command: UiCommand) {
        if let Some(bridge) = &self.bridge {
            let _ = bridge.send(command);
        } else {
            self.dispatched_commands.push(command);
        }
    }

    pub fn select_chat(&mut self, chat_id: ChatId) {
        if self.active_chat.as_ref() == Some(&chat_id) {
            return;
        }
        if let Some(prev) = self.active_chat.take() {
            if self.composer_draft.text.is_empty() {
                self.drafts.remove(&prev);
            } else {
                self.drafts.insert(prev.clone(), self.composer_draft.text.clone());
            }
            if self.typing_sent_for.as_ref() == Some(&prev) {
                self.typing_sent_for = None;
                self.dispatch(UiCommand::SetTyping {
                    chat: prev,
                    state: PresenceState::Available,
                });
            }
        }

        let restored = self.drafts.get(&chat_id).cloned().unwrap_or_default();
        self.composer_draft = TextEdit::new(restored);
        self.reply_to = None;
        self.editing_message = None;
        self.emoji_picker_open = false;
        self.reaction_picker_for = None;
        self.context_menu = None;
        self.highlighted_message = None;
        self.active_chat = Some(chat_id.clone());

        if let Some(chat) = self.chats.iter_mut().find(|c| c.id == chat_id)
            && chat.unread_count > 0
        {
            chat.unread_count = 0;
            self.dispatch(UiCommand::MarkRead {
                chat: chat_id.clone(),
            });
        }

        self.dispatch(UiCommand::OpenChat {
            chat: chat_id.clone(),
        });

        if !self.messages.contains_key(&chat_id) {
            self.dispatch(UiCommand::LoadMessages {
                chat: chat_id,
                before: None,
                limit: DEFAULT_MESSAGE_PAGE_SIZE,
            });
        }
    }

    pub fn active_chat_summary(&self) -> Option<&ChatSummary> {
        let id = self.active_chat.as_ref()?;
        self.chats.iter().find(|c| &c.id == id)
    }

    pub fn is_active_chat_group(&self) -> bool {
        let Some(chat_id) = self.active_chat.as_ref() else {
            return false;
        };
        self.active_chat_summary()
            .map_or(chat_id.as_str().ends_with("@g.us"), |c| {
                c.kind == crate::domain::ChatKind::Group
            })
    }

    pub fn chat_mut(&mut self, chat_id: &ChatId) -> Option<&mut ChatSummary> {
        self.chats.iter_mut().find(|c| &c.id == chat_id)
    }

    pub fn sort_chats(&mut self) {
        self.chats.sort_by(|a, b| a.sort_key().cmp(&b.sort_key()));
    }

    pub fn message(&self, chat_id: &ChatId, id: &MessageId) -> Option<&MessageItem> {
        self.messages.get(chat_id)?.iter().find(|m| &m.id == id)
    }

    pub fn message_mut(&mut self, chat_id: &ChatId, id: &MessageId) -> Option<&mut MessageItem> {
        self.messages
            .get_mut(chat_id)?
            .iter_mut()
            .find(|m| &m.id == id)
    }

    pub fn open_lightbox(&mut self, state: LightboxState) {
        self.lightbox = Some(state);
        self.lightbox_zoom = 1.0;
    }

    pub fn close_lightbox(&mut self) {
        self.lightbox = None;
        self.lightbox_zoom = 1.0;
    }

    pub fn active_messages(&self) -> &[MessageItem] {
        self.active_chat
            .as_ref()
            .and_then(|id| self.messages.get(id))
            .map(Vec::as_slice)
            .unwrap_or(&[])
    }

    pub fn filtered_chats(&self) -> Vec<&ChatSummary> {
        let mut list: Vec<&ChatSummary> = self
            .chats
            .iter()
            .filter(|c| self.filter.matches(c))
            .collect();
        list.sort_by(|a, b| a.sort_key().cmp(&b.sort_key()));
        list
    }

    pub fn total_unread(&self) -> u32 {
        self.chats
            .iter()
            .filter(|c| !c.archived)
            .map(|c| c.unread_count)
            .sum()
    }

    pub fn push_toast(&mut self, message: impl Into<String>, is_error: bool) {
        let id = self.next_toast_id;
        self.next_toast_id = self.next_toast_id.wrapping_add(1);
        self.toasts.push(ToastEntry {
            id,
            message: message.into(),
            is_error,
        });
        if self.toasts.len() > 4 {
            self.toasts.remove(0);
        }
    }

    pub fn dismiss_toast(&mut self, id: u64) {
        self.toasts.retain(|t| t.id != id);
    }

    pub fn trigger_search(&mut self, query: String, chat: Option<ChatId>) {
        self.search_request_id = self.search_request_id.wrapping_add(1);
        let trimmed = query.trim();
        if trimmed.is_empty() {
            self.search_active = false;
            self.search_hits.clear();
            return;
        }
        self.search_active = true;
        self.dispatch(UiCommand::Search {
            request_id: self.search_request_id,
            query: trimmed.to_owned(),
            chat,
            limit: 40,
        });
    }

    pub fn request_older_messages(&mut self, chat_id: &ChatId) {
        if self.loading_older.contains(chat_id) {
            return;
        }
        if self.has_more.get(chat_id).copied() == Some(false) {
            return;
        }
        let before = self
            .messages
            .get(chat_id)
            .and_then(|list| list.first())
            .map(MessageItem::cursor);
        self.loading_older.insert(chat_id.clone());
        self.dispatch(UiCommand::LoadMessages {
            chat: chat_id.clone(),
            before,
            limit: DEFAULT_MESSAGE_PAGE_SIZE,
        });
    }

    fn reset_account(&mut self) {
        let old = std::mem::take(self);
        *self = Self {
            settings: old.settings,
            toasts: old.toasts,
            next_toast_id: old.next_toast_id,
            search_request_id: old.search_request_id,
            image_cache: old.image_cache,
            window_focused: old.window_focused,
            window_visible: old.window_visible,
            bridge: old.bridge,
            dispatched_commands: old.dispatched_commands,
            ..Self::default()
        };
    }

    pub fn apply_event(&mut self, event: BackendEvent) -> bool {
        match event {
            BackendEvent::ConnectionChanged(state) => {
                let auth_cleared = matches!(state, ConnectionState::Connected)
                    && !matches!(self.auth, AuthPrompt::None);
                if auth_cleared {
                    self.auth = AuthPrompt::None;
                }
                if self.connection == state && !auth_cleared {
                    return false;
                }
                self.connection = state;
                true
            }
            BackendEvent::Auth(prompt) => {
                self.auth = prompt;
                true
            }
            BackendEvent::LoggedOut => {
                self.reset_account();
                true
            }
            BackendEvent::ChatsLoaded { filter, chats } => {
                if filter == self.filter || self.chats.is_empty() {
                    self.chats = chats;
                } else {
                    for chat in chats {
                        upsert_chat_vec(&mut self.chats, chat);
                    }
                }
                self.sort_chats();
                true
            }
            BackendEvent::ChatUpserted(chat) => {
                let is_active = self.active_chat.as_ref() == Some(&chat.id);
                let new_matches = self.filter.matches(&chat);
                let new_unread = !chat.archived && chat.unread_count > 0;
                if let Some(existing) = self.chats.iter().find(|c| c.id == chat.id) {
                    let prev_matches = self.filter.matches(existing);
                    let prev_unread = !existing.archived && existing.unread_count > 0;
                    let mut compared = chat.clone();
                    if compared.typing_users.is_empty() {
                        compared.typing_users = existing.typing_users.clone();
                    }
                    if existing == &compared {
                        return false;
                    }
                    upsert_chat_vec(&mut self.chats, chat);
                    self.sort_chats();
                    return is_active
                        || prev_matches
                        || new_matches
                        || prev_unread != new_unread;
                }
                self.chats.push(chat);
                self.sort_chats();
                is_active || new_matches || new_unread
            }
            BackendEvent::ChatRemoved(chat_id) => {
                let before = self.chats.len();
                self.chats.retain(|c| c.id != chat_id);
                self.messages.remove(&chat_id);
                self.has_more.remove(&chat_id);
                if self.active_chat.as_ref() == Some(&chat_id) {
                    self.active_chat = None;
                }
                self.chats.len() != before
            }
            BackendEvent::MessagesLoaded {
                chat,
                before,
                messages,
                has_more,
            } => {
                let visible = self.active_chat.as_ref() == Some(&chat);
                self.loading_older.remove(&chat);
                self.has_more.insert(chat.clone(), has_more);
                let entry = self.messages.entry(chat).or_default();
                if before.is_some() {
                    for msg in messages {
                        upsert_message_vec(entry, msg);
                    }
                } else {
                    *entry = messages;
                }
                entry.sort_by_key(MessageItem::cursor);
                visible
            }
            BackendEvent::MessagesAroundLoaded {
                chat,
                anchor,
                messages,
            } => {
                let visible = self.active_chat.as_ref() == Some(&chat);
                self.loading_older.remove(&chat);
                self.messages.insert(chat, messages);
                self.highlighted_message = Some(anchor);
                visible
            }
            BackendEvent::MessageUpserted(msg) => {
                let visible = self.active_chat.as_ref() == Some(&msg.chat_id);
                let entry = self.messages.entry(msg.chat_id.clone()).or_default();
                upsert_message_vec(entry, msg);
                entry.sort_by_key(MessageItem::cursor);
                visible
            }
            BackendEvent::MessageRemoved { chat, message_id } => {
                let visible = self.active_chat.as_ref() == Some(&chat);
                let mut removed = false;
                if let Some(list) = self.messages.get_mut(&chat) {
                    let before = list.len();
                    list.retain(|m| m.id != message_id);
                    removed = list.len() != before;
                }
                visible && removed
            }
            BackendEvent::ReceiptChanged {
                chat,
                message_ids,
                receipt,
            } => {
                let mut any_changed = false;
                if let Some(list) = self.messages.get_mut(&chat) {
                    for msg in list.iter_mut() {
                        if message_ids.contains(&msg.id) {
                            let next = msg.receipt.advance(receipt);
                            if next != msg.receipt {
                                msg.receipt = next;
                                any_changed = true;
                            }
                        }
                    }
                }
                any_changed && self.active_chat.as_ref() == Some(&chat)
            }
            BackendEvent::MediaUpdated {
                chat,
                message_id,
                media,
            } => {
                let mut updated = false;
                if let Some(msg) = self.message_mut(&chat, &message_id)
                    && let Some(slot) = msg.kind.media_mut()
                    && *slot != media
                {
                    *slot = media;
                    updated = true;
                }
                updated && self.active_chat.as_ref() == Some(&chat)
            }
            BackendEvent::SearchResults { request_id, hits } => {
                if request_id == self.search_request_id {
                    self.search_hits = hits;
                    true
                } else {
                    false
                }
            }
            BackendEvent::PresenceChanged {
                chat,
                user: _,
                name,
                state,
            } => {
                let prev = self.presences.insert(chat.clone(), state);
                let mut typing_changed = false;
                if let Some(summary) = self.chats.iter_mut().find(|c| c.id == chat) {
                    let label = name.unwrap_or_else(|| summary.title.clone());
                    match state {
                        PresenceState::Composing | PresenceState::Recording => {
                            if !summary.typing_users.contains(&label) {
                                summary.typing_users.push(label);
                                typing_changed = true;
                            }
                        }
                        _ => {
                            let before = summary.typing_users.len();
                            summary.typing_users.retain(|u| u != &label);
                            typing_changed = summary.typing_users.len() != before;
                        }
                    }
                }
                typing_changed || (self.active_chat.as_ref() == Some(&chat) && prev != Some(state))
            }
            BackendEvent::ContactInfoLoaded(info) => {
                let visible = self.info_drawer_open
                    || self
                        .active_chat
                        .as_ref()
                        .is_some_and(|c| c.as_str() == info.id.as_str());
                let changed = self.contacts.get(&info.id) != Some(&info);
                self.contacts.insert(info.id.clone(), info);
                changed && visible
            }
            BackendEvent::GroupInfoLoaded(info) => {
                let visible = self.active_chat.as_ref() == Some(&info.id);
                let changed = self.group_info.get(&info.id) != Some(&info);
                self.group_info.insert(info.id.clone(), info);
                changed && visible
            }
            BackendEvent::SettingsLoaded(settings) => {
                if self.settings == settings {
                    return false;
                }
                self.settings = settings;
                true
            }
            BackendEvent::Notify(_) => false,
            BackendEvent::Error { chat: _, message } => {
                self.push_toast(message, true);
                true
            }
        }
    }
}

fn upsert_chat_vec(chats: &mut Vec<ChatSummary>, chat: ChatSummary) {
    if let Some(existing) = chats.iter_mut().find(|c| c.id == chat.id) {
        let typing = std::mem::take(&mut existing.typing_users);
        *existing = chat;
        if existing.typing_users.is_empty() {
            existing.typing_users = typing;
        }
    } else {
        chats.push(chat);
    }
}

fn upsert_message_vec(messages: &mut Vec<MessageItem>, msg: MessageItem) {
    if let Some(existing) = messages.iter_mut().find(|m| m.id == msg.id) {
        *existing = msg;
    } else {
        messages.push(msg);
    }
}
