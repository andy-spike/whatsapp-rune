use super::*;

#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub enum ActiveChat {
    #[default]
    None,
    Open(ChatId),
}

impl ActiveChat {
    pub fn is_open(&self) -> bool {
        matches!(self, Self::Open(_))
    }

    pub fn id(&self) -> Option<&ChatId> {
        match self {
            Self::None => None,
            Self::Open(chat_id) => Some(chat_id),
        }
    }

    pub fn id_cloned(&self) -> Option<ChatId> {
        self.id().cloned()
    }

    pub fn as_ref(&self) -> Option<&ChatId> {
        self.id()
    }

    pub fn is_some(&self) -> bool { self.is_open() }
    pub fn is_none(&self) -> bool { !self.is_open() }

    pub fn open(&mut self, chat_id: ChatId) -> bool {
        let changed = self.id() != Some(&chat_id);
        *self = Self::Open(chat_id);
        changed
    }

    pub fn close(&mut self) -> bool {
        let changed = self.is_open();
        *self = Self::None;
        changed
    }

    pub fn take(&mut self) -> Option<ChatId> {
        match std::mem::take(self) {
            Self::None => None,
            Self::Open(chat_id) => Some(chat_id),
        }
    }
}

pub enum ActiveChatEvent {
    Open(ChatId),
    Close,
}

impl ActiveChat {
    pub fn step(&mut self, event: ActiveChatEvent) -> Effect {
        match event {
            ActiveChatEvent::Open(chat_id) => Effect::changed(self.open(chat_id)),
            ActiveChatEvent::Close => Effect::changed(self.close()),
        }
    }
}

#[derive(Default)]
pub enum PendingJump {
    #[default]
    None,
    Around {
        chat: ChatId,
        message_id: MessageId,
    },
    DateJump {
        chat: ChatId,
    },
}

impl PendingJump {
    pub fn matches_around(&self, chat: &ChatId, message_id: &MessageId) -> bool {
        matches!(self, Self::Around { chat: c, message_id: m } if c == chat && m == message_id)
    }

    pub fn is_date_jump(&self, chat: &ChatId) -> bool {
        matches!(self, Self::DateJump { chat: c } if c == chat)
    }

    pub fn is_around(&self) -> bool {
        matches!(self, Self::Around { .. })
    }

    pub fn is_date(&self) -> bool {
        matches!(self, Self::DateJump { .. })
    }

    pub fn rebind_chat(&mut self, from: &ChatId, into: &ChatId) {
        if let Self::Around { chat, .. } = self
            && chat == from
        {
            *chat = into.clone();
        }
    }

    pub fn clear_around_for(&mut self, chat: &ChatId) {
        if matches!(self, Self::Around { chat: active, .. } if active == chat) {
            *self = Self::None;
        }
    }
}

pub enum PendingJumpEvent {
    Around { chat: ChatId, message_id: MessageId },
    DateJump { chat: ChatId },
    ClearAround,
    ClearDateJump,
    ClearAll,
}

impl PendingJump {
    pub fn step(&mut self, event: PendingJumpEvent) -> Effect {
        match event {
            PendingJumpEvent::Around { chat, message_id } => {
                *self = Self::Around { chat, message_id };
                Effect::changed(true)
            }
            PendingJumpEvent::DateJump { chat } => {
                *self = Self::DateJump { chat };
                Effect::changed(true)
            }
            PendingJumpEvent::ClearAround => {
                let changed = self.is_around();
                if changed {
                    *self = Self::None;
                }
                Effect::changed(changed)
            }
            PendingJumpEvent::ClearDateJump => {
                let changed = self.is_date();
                if changed {
                    *self = Self::None;
                }
                Effect::changed(changed)
            }
            PendingJumpEvent::ClearAll => {
                let changed = !matches!(self, Self::None);
                *self = Self::None;
                Effect::changed(changed)
            }
        }
    }
}

#[derive(Default)]
pub enum HighlightPhase {
    #[default]
    None,
    Holding {
        message_id: MessageId,
        since: Option<f64>,
    },
    Fading(MessageId),
}

impl HighlightPhase {
    pub fn is_highlighted(&self, id: &MessageId) -> bool {
        matches!(self, Self::Holding { message_id, .. } if message_id == id)
    }

    pub fn is_fading(&self, id: &MessageId) -> bool {
        matches!(self, Self::Fading(message_id) if message_id == id)
    }

    pub fn is_active(&self) -> bool {
        matches!(self, Self::Holding { .. })
    }
}

pub enum HighlightEvent {
    Set(MessageId),
    Clear,
    Expire { now: f64, allowed: bool },
}

pub enum HighlightWake {
    None,
    Cancel,
    At(f64),
}

pub struct HighlightResult {
    pub changed: bool,
    pub wake: HighlightWake,
}

impl HighlightPhase {
    pub fn step(&mut self, event: HighlightEvent) -> HighlightResult {
        match event {
            HighlightEvent::Set(message_id) => {
                let changed = !self.is_highlighted(&message_id);
                if changed {
                    *self = Self::Holding {
                        message_id,
                        since: None,
                    };
                }
                HighlightResult {
                    changed,
                    wake: HighlightWake::None,
                }
            }
            HighlightEvent::Clear => {
                let changed = !matches!(self, Self::None);
                *self = Self::None;
                HighlightResult {
                    changed,
                    wake: HighlightWake::None,
                }
            }
            HighlightEvent::Expire { now, allowed } => {
                if !allowed || !self.is_active() {
                    if let Self::Holding { since, .. } = self {
                        *since = None;
                    }
                    return HighlightResult {
                        changed: false,
                        wake: HighlightWake::Cancel,
                    };
                }
                let Self::Holding { message_id, since } = self else {
                    return HighlightResult {
                        changed: false,
                        wake: HighlightWake::Cancel,
                    };
                };
                let message_id = message_id.clone();
                let started = match since {
                    Some(at) => *at,
                    None => {
                        *since = Some(now);
                        now
                    }
                };
                let until = started + HIGHLIGHT_HOLD_SECS;
                if now < until {
                    return HighlightResult {
                        changed: false,
                        wake: HighlightWake::At(until),
                    };
                }
                *self = Self::Fading(message_id);
                HighlightResult {
                    changed: true,
                    wake: HighlightWake::Cancel,
                }
            }
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AtBottomPhase {
    #[default]
    AtBottom,
    Above,
}

impl AtBottomPhase {
    pub fn is_at_bottom(self) -> bool {
        matches!(self, Self::AtBottom)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FarFromBottomPhase {
    #[default]
    Near,
    Far,
}

impl FarFromBottomPhase {
    pub fn is_far(self) -> bool {
        matches!(self, Self::Far)
    }
}

pub enum TimelineEvent {
    AtBottom(bool),
    MarkAtBottom,
    FarFromBottom(bool),
    UnseenIncrement,
    ClearUnseen,
}

pub struct TimelineState {
    pub at_bottom: AtBottomPhase,
    pub far: FarFromBottomPhase,
    pub unseen_below: u32,
}

impl Default for TimelineState {
    fn default() -> Self {
        Self {
            at_bottom: AtBottomPhase::AtBottom,
            far: FarFromBottomPhase::Near,
            unseen_below: 0,
        }
    }
}

impl TimelineState {
    pub fn is_at_bottom(&self) -> bool {
        self.at_bottom.is_at_bottom()
    }

    pub fn is_far(&self) -> bool {
        self.far.is_far()
    }

    pub fn step(&mut self, event: TimelineEvent) -> Effect {
        match event {
            TimelineEvent::AtBottom(at) => {
                let next = if at {
                    AtBottomPhase::AtBottom
                } else {
                    AtBottomPhase::Above
                };
                let changed = self.at_bottom != next || (at && self.unseen_below > 0);
                self.at_bottom = next;
                if at {
                    self.unseen_below = 0;
                }
                Effect::changed(changed)
            }
            TimelineEvent::MarkAtBottom => {
                let changed = self.at_bottom != AtBottomPhase::AtBottom;
                self.at_bottom = AtBottomPhase::AtBottom;
                Effect::changed(changed)
            }
            TimelineEvent::FarFromBottom(far) => {
                let next = if far {
                    FarFromBottomPhase::Far
                } else {
                    FarFromBottomPhase::Near
                };
                let changed = self.far != next;
                self.far = next;
                Effect::changed(changed)
            }
            TimelineEvent::UnseenIncrement => {
                self.unseen_below = self.unseen_below.saturating_add(1);
                Effect::changed(true)
            }
            TimelineEvent::ClearUnseen => {
                let changed = self.unseen_below != 0;
                self.unseen_below = 0;
                Effect::changed(changed)
            }
        }
    }
}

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

impl AppUiState {
    pub fn request_scroll_bottom(&mut self) {
        let effect = self
            .chat
            .requests
            .step(ViewRequestEvent::RequestScrollBottom);
        self.apply_effect(effect);
    }

    pub fn clear_scroll_bottom(&mut self) {
        let effect = self
            .chat
            .requests
            .step(ViewRequestEvent::ClearScrollBottom);
        self.apply_effect(effect);
    }

    pub fn request_focus_composer(&mut self) {
        let effect = self
            .chat
            .requests
            .step(ViewRequestEvent::RequestFocusComposer);
        self.apply_effect(effect);
    }

    pub fn clear_focus_composer(&mut self) {
        let effect = self
            .chat
            .requests
            .step(ViewRequestEvent::ClearFocusComposer);
        self.apply_effect(effect);
    }

    pub fn request_reveal(&mut self, chat: ChatId, message_id: MessageId) {
        let effect = self
            .chat
            .requests
            .step(ViewRequestEvent::RequestReveal { chat, message_id });
        self.apply_effect(effect);
    }

    pub fn clear_reveal(&mut self) {
        let effect = self.chat.requests.step(ViewRequestEvent::ClearReveal);
        self.apply_effect(effect);
    }

    pub fn take_reveal(&mut self) -> Option<(ChatId, MessageId)> {
        self.chat.requests.take_reveal()
    }

    pub fn set_highlighted_message(&mut self, message_id: Option<MessageId>) {
        let event = match message_id {
            Some(id) => HighlightEvent::Set(id),
            None => HighlightEvent::Clear,
        };
        let _ = self.chat.highlight.step(event);
    }

    pub fn info_drawer_step(&mut self, event: InfoDrawerEvent) -> bool {
        let effect = self.chat.info_drawer.step(event);
        self.apply_effect(effect)
    }

    pub(crate) fn reset_active_chat_ephemeral(&mut self) {
        self.composer.mode = ComposerMode::Idle;
        self.clear_pending_attachments();
        self.chat.selection.step(SelectionEvent::Cancel);
        self.settings_step(SettingsEvent::CancelBulkDelete);
        self.dialogs.message_info.close();
        self.composer.emoji_picker = EmojiPickerPhase::Closed;
        self.composer.attach_menu = AttachMenuPhase::Closed;
        self.composer.poll_votes_open.clear();
        self.composer.create_poll_dialog.close();
        self.composer.create_event_dialog.close();
        self.composer.create_contact_dialog.close();
        self.composer.composer_picker_tab = ComposerPickerTab::Emoji;
        self.composer.composer_mentions.clear();
        self.composer.mention_index = 0;
        self.composer.mention_dismissal.clear();
        self.close_reaction_picker();
        self.close_reaction_details();
        self.dialogs.context_menu.close();
        self.dialogs.pin_picker_for.close();
        self.media.pending_view_once_open.clear();
        self.set_highlighted_message(None);
        self.clear_reveal();
        self.chat.pending_jump.step(PendingJumpEvent::ClearAll);
        self.search.chat_search = ChatSearchState::default();
        self.contacts.contact_editing = EditPhase::Viewing;
        self.contacts.contact_name_input = TextEdit::default();
        self.groups.group_subject_editing = EditPhase::Viewing;
        self.groups.group_subject_input = TextEdit::default();
        self.groups.group_description_editing = EditPhase::Viewing;
        self.groups.group_description_input = TextEdit::default();
        self.groups.add_participants_dialog.close();
        self.groups.participant_menu.close();
        self.groups.confirm_leave_group.close();
        self.groups.confirm_remove_participant.close();
        self.communities.comments_dialog.close();
        self.chat.timeline = TimelineState::default();
    }

    pub fn mark_active_chat_read(&mut self) -> bool {
        let Some(chat_id) = self.chat.active_chat.id_cloned() else {
            return false;
        };
        if !self.chat.timeline.is_at_bottom()
            || self.chat.viewing_around.contains(&chat_id)
            || self.chat_list.manually_marked_unread.contains(&chat_id)
        {
            return false;
        }
        let had_unread = self.chat_list.chats
            .iter_mut()
            .find(|c| c.id == chat_id)
            .is_some_and(|c| {
                if c.unread_count > 0 {
                    c.unread_count = 0;
                    true
                } else {
                    false
                }
            });
        if had_unread {
            self.dispatch(UiCommand::MarkRead { chat: chat_id });
        }
        had_unread
    }

    pub fn select_chat(&mut self, chat_id: ChatId) {
        self.chat_list.manually_marked_unread.remove(&chat_id);
        if self.chat.active_chat.id() == Some(&chat_id) {
            self.mark_active_chat_read();
            self.request_focus_composer();
            return;
        }
        self.cancel_voice_recording(true);
        if let Some(prev) = self.chat.active_chat.take() {
            if self.composer.pending_attachments.is_empty() {
                if let ComposerMode::Editing { stashed_draft, .. } = &mut self.composer.mode {
                    let stashed = std::mem::take(stashed_draft);
                    if stashed.is_empty() {
                        self.composer.drafts.remove(&prev);
                    } else {
                        self.composer.drafts.insert(prev.clone(), stashed);
                    }
                } else if self.composer.composer_draft.text.is_empty() {
                    self.composer.drafts.remove(&prev);
                } else {
                    self.composer
                        .drafts
                        .insert(prev.clone(), self.composer.composer_draft.text.clone());
                }
            } else {
                let editing = self.composer.is_editing();
                let caption = self.composer.composer_draft.text.clone();
                if !editing
                    && let Some(index) = self.composer.attachment_focus.get()
                    && let Some(attachment) = self.composer.pending_attachments.get_mut(index)
                {
                    attachment.caption = caption;
                }
                let attachments = std::mem::take(&mut self.composer.pending_attachments);
                let focus = match self.composer.attachment_focus {
                    AttachmentFocus::Selected(index) if index < attachments.len() => AttachmentFocus::Selected(index),
                    _ if attachments.is_empty() => AttachmentFocus::None,
                    _ => AttachmentFocus::Selected(0),
                };
                self.composer.attachment_focus = AttachmentFocus::None;
                if let Some((old, _)) = self
                    .composer
                    .pending_attachments_by_chat
                    .insert(prev.clone(), (attachments, focus))
                {
                    for attachment in old.into_iter().filter(|item| item.temp_file) {
                        let _ = std::fs::remove_file(&attachment.path);
                    }
                }
                self.composer.drafts.remove(&prev);
            }
            if self.typing.stop_with_chat(&prev) {
                self.dispatch(UiCommand::SetTyping {
                    chat: prev,
                    state: PresenceState::Available,
                });
            }
        }

        let restored = self.composer.drafts.get(&chat_id).cloned().unwrap_or_default();
        self.composer.composer_draft = TextEdit::new(restored);
        self.reset_active_chat_ephemeral();
        if let Some((attachments, focus)) = self.composer.pending_attachments_by_chat.remove(&chat_id) {
            self.composer.drafts.remove(&chat_id);
            let focus = match focus {
                AttachmentFocus::Selected(index) if index < attachments.len() => AttachmentFocus::Selected(index),
                _ if attachments.is_empty() => AttachmentFocus::None,
                _ => AttachmentFocus::Selected(0),
            };
            let caption = focus.get().and_then(|index| attachments.get(index)).map(|attachment| attachment.caption.clone()).unwrap_or_default();
            self.composer.composer_draft = TextEdit::new(caption);
            self.composer.pending_attachments = attachments;
            self.composer.attachment_focus = focus;
        }
        self.request_scroll_bottom();
        self.request_focus_composer();
        self.stop_audio_playback();
        self.close_video_lightbox();
        self.chat.active_chat.step(ActiveChatEvent::Open(chat_id.clone()));

        if let Some(chat) = self.chat_list.chats.iter_mut().find(|c| c.id == chat_id) {
            if chat.unread_count > 0 {
                chat.unread_count = 0;
                self.dispatch(UiCommand::MarkRead {
                    chat: chat_id.clone(),
                });
            }
        } else {
            self.dispatch(UiCommand::MarkRead {
                chat: chat_id.clone(),
            });
        }

        self.dispatch(UiCommand::OpenChat {
            chat: chat_id.clone(),
        });

        if self.chat.info_drawer.is_open() {
            if self.is_active_chat_group() {
                self.dispatch(UiCommand::FetchGroupInfo {
                    chat: chat_id.clone(),
                });
            } else {
                self.dispatch(UiCommand::FetchContactInfo {
                    user: UserId::new(chat_id.as_str()),
                });
            }
            self.request_gallery_preview(&chat_id);
        }

        if !self.chat.history_loaded.contains(&chat_id) || self.chat.viewing_around.contains(&chat_id) {
            self.chat.viewing_around.remove(&chat_id);
            self.dispatch(UiCommand::LoadMessages {
                chat: chat_id,
                before: None,
                limit: DEFAULT_MESSAGE_PAGE_SIZE,
            });
        }
        let _ = self.schedule_gif_prefetch();
    }

    pub fn active_chat_summary(&self) -> Option<&ChatSummary> {
        let id = self.chat.active_chat.id()?;
        self.chat_list.chats.iter().find(|c| &c.id == id)
    }

    pub fn is_active_chat_group(&self) -> bool {
        let Some(chat_id) = self.chat.active_chat.id() else {
            return false;
        };
        self.active_chat_summary()
            .map_or(chat_id.as_str().ends_with("@g.us"), |c| {
                c.kind == crate::domain::ChatKind::Group
            })
    }
}

#[derive(Default)]
pub struct ChatState {
    pub active_chat: ActiveChat,
    pub messages: HashMap<ChatId, Vec<MessageItem>>,
    pub messages_version: HashMap<ChatId, u64>,
    pub history_loaded: HashSet<ChatId>,
    pub history_prefetched: HashSet<ChatId>,
    pub viewing_around: HashSet<ChatId>,
    pub pending_jump: PendingJump,
    pub has_more: HashMap<ChatId, bool>,
    pub loading_older: HashSet<ChatId>,
    pub fetching_remote_history: HashSet<ChatId>,
    pub remote_history_exhausted: HashSet<ChatId>,
    pub highlight: HighlightPhase,
    pub requests: ViewRequests,
    pub timeline: TimelineState,
    pub selection: SelectionState,
    pub info_drawer: InfoDrawerPhase,
}

