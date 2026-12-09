//! Shared UI state owned by the Rune main thread.
//!
//! All Wave 1 & Wave 2 UI modules render from `&AppUiState` and mutate `&mut AppUiState`
//! through Rune event closures (`|s: &mut AppUiState| ...`). Commands flow out via
//! [`AppUiState::dispatch`] (either across [`AppBridge`] or into `dispatched_commands` in tests).

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

use rune::{ImageCache, Live, PointerPress, TextEdit};

use crate::bridge::{AppBridge, BackendEvent, UiCommand};
use crate::domain::{
    AppSettings, AuthPrompt, ChatFilter, ChatId, ChatSummary, ConnectionState, ContactInfo,
    GroupInfo, MessageId, MessageItem, PresenceState, QuotedMessage, SearchHit, UserId,
};

pub const DEFAULT_MESSAGE_PAGE_SIZE: usize = 50;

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

/// How the voice-recording bar ended a recording, so the runtime knows whether to send it.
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
    // Connection & linking
    pub connection: ConnectionState,
    pub auth: AuthPrompt,
    pub pairing_phone_mode: bool,
    pub phone_input: TextEdit,

    // Sidebar & search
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

    // Messages & composer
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

    // Presence, contacts, groups & drawers
    pub presences: HashMap<ChatId, PresenceState>,
    pub contacts: HashMap<UserId, ContactInfo>,
    pub group_info: HashMap<ChatId, GroupInfo>,
    pub info_drawer_open: bool,
    pub settings_open: bool,
    pub confirm_logout: bool,
    pub settings: AppSettings,

    // Overlays, media & voice recording
    pub context_menu: Option<ContextMenuState>,
    pub forward_dialog: Option<ForwardDialogState>,
    pub lightbox: Option<LightboxState>,
    pub lightbox_zoom: f32,
    pub toasts: Vec<ToastEntry>,
    pub next_toast_id: u64,
    pub recording_voice: bool,
    pub recording_elapsed_secs: f32,
    pub recording_level: Live<f32>,
    /// Set by the recording bar's buttons; the runtime consumes it and resets it to `None`.
    pub voice_recording_action: VoiceRecordingAction,
    pub playing_audio: Option<(ChatId, MessageId)>,
    pub image_cache: Option<ImageCache>,

    // Window (kept in sync by the desktop runtime)
    pub window_focused: bool,
    pub window_visible: bool,

    // Backend bridge (None in standalone headless tests; commands record to dispatched_commands)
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
            window_focused: true,
            window_visible: true,
            bridge: None,
            dispatched_commands: Vec::new(),
        }
    }
}

impl AppUiState {
    /// Sends a command to the backend worker if attached, otherwise records it for unit tests.
    pub fn dispatch(&mut self, command: UiCommand) {
        if let Some(bridge) = &self.bridge {
            let _ = bridge.send(command);
        } else {
            self.dispatched_commands.push(command);
        }
    }

    /// Selects a conversation, preserving per-chat drafts and requesting initial history.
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

    /// Drops everything belonging to the account (drafts and contacts included), keeping the
    /// window, settings and backend handles.
    fn reset_account(&mut self) {
        let old = std::mem::take(self);
        *self = Self {
            settings: old.settings,
            toasts: old.toasts,
            next_toast_id: old.next_toast_id,
            // Kept so a late search answer stays stale.
            search_request_id: old.search_request_id,
            image_cache: old.image_cache,
            window_focused: old.window_focused,
            window_visible: old.window_visible,
            bridge: old.bridge,
            dispatched_commands: old.dispatched_commands,
            ..Self::default()
        };
    }

    /// Applies one event from the backend worker to UI state.
    pub fn apply_event(&mut self, event: BackendEvent) {
        match event {
            BackendEvent::ConnectionChanged(state) => {
                if matches!(state, ConnectionState::Connected) {
                    self.auth = AuthPrompt::None;
                }
                self.connection = state;
            }
            BackendEvent::Auth(prompt) => {
                self.auth = prompt;
            }
            BackendEvent::LoggedOut => self.reset_account(),
            BackendEvent::ChatsLoaded { filter, chats } => {
                if filter == self.filter || self.chats.is_empty() {
                    self.chats = chats;
                } else {
                    for chat in chats {
                        upsert_chat_vec(&mut self.chats, chat);
                    }
                }
                self.sort_chats();
            }
            BackendEvent::ChatUpserted(chat) => {
                upsert_chat_vec(&mut self.chats, chat);
                self.sort_chats();
            }
            BackendEvent::ChatRemoved(chat_id) => {
                self.chats.retain(|c| c.id != chat_id);
                self.messages.remove(&chat_id);
                self.has_more.remove(&chat_id);
                if self.active_chat.as_ref() == Some(&chat_id) {
                    self.active_chat = None;
                }
            }
            BackendEvent::MessagesLoaded {
                chat,
                before,
                messages,
                has_more,
            } => {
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
            }
            BackendEvent::MessagesAroundLoaded {
                chat,
                anchor,
                messages,
            } => {
                self.loading_older.remove(&chat);
                self.messages.insert(chat, messages);
                self.highlighted_message = Some(anchor);
            }
            BackendEvent::MessageUpserted(msg) => {
                let entry = self.messages.entry(msg.chat_id.clone()).or_default();
                upsert_message_vec(entry, msg);
                entry.sort_by_key(MessageItem::cursor);
            }
            BackendEvent::MessageRemoved { chat, message_id } => {
                if let Some(list) = self.messages.get_mut(&chat) {
                    list.retain(|m| m.id != message_id);
                }
            }
            BackendEvent::ReceiptChanged {
                chat,
                message_ids,
                receipt,
            } => {
                if let Some(list) = self.messages.get_mut(&chat) {
                    for msg in list.iter_mut() {
                        if message_ids.contains(&msg.id) {
                            msg.receipt = msg.receipt.advance(receipt);
                        }
                    }
                }
            }
            BackendEvent::MediaUpdated {
                chat,
                message_id,
                media,
            } => {
                if let Some(msg) = self.message_mut(&chat, &message_id)
                    && let Some(slot) = msg.kind.media_mut()
                {
                    *slot = media;
                }
            }
            BackendEvent::SearchResults { request_id, hits } => {
                if request_id == self.search_request_id {
                    self.search_hits = hits;
                }
            }
            BackendEvent::PresenceChanged {
                chat,
                user: _,
                name,
                state,
            } => {
                self.presences.insert(chat.clone(), state);
                if let Some(summary) = self.chats.iter_mut().find(|c| c.id == chat) {
                    let label = name.unwrap_or_else(|| summary.title.clone());
                    match state {
                        PresenceState::Composing | PresenceState::Recording => {
                            if !summary.typing_users.contains(&label) {
                                summary.typing_users.push(label);
                            }
                        }
                        _ => {
                            summary.typing_users.retain(|u| u != &label);
                        }
                    }
                }
            }
            BackendEvent::ContactInfoLoaded(info) => {
                self.contacts.insert(info.id.clone(), info);
            }
            BackendEvent::GroupInfoLoaded(info) => {
                self.group_info.insert(info.id.clone(), info);
            }
            BackendEvent::SettingsLoaded(settings) => {
                self.settings = settings;
            }
            BackendEvent::Notify(_) => {
                // Handled by desktop notification router in AppSpec::poll.
            }
            BackendEvent::Error { chat: _, message } => {
                self.push_toast(message, true);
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
