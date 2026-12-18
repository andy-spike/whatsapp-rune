use super::*;

const EMOJI_REOPEN_COOLDOWN_SECS: f64 = 0.25;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PendingAttachment {
    pub path: PathBuf,
    pub kind: OutgoingMediaKind,
    pub file_name: String,
    pub temp_file: bool,
    pub view_once: bool,
    pub caption: String,
    pub hd: bool,
    pub send_as_document: bool,
    pub gif_playback: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ComposerPickerTab {
    #[default]
    Emoji,
    Stickers,
    Gifs,
}

pub struct PollDialogState {
    pub question: TextEdit,
    pub options: Vec<TextEdit>,
    pub multiple: bool,
    pub is_quiz: bool,
    pub correct_option: Option<usize>,
}

pub struct EventDialogState {
    pub name: TextEdit,
    pub description: TextEdit,
    pub start: TextEdit,
    pub end: TextEdit,
    pub location: TextEdit,
    pub join_link: TextEdit,
}

pub struct ContactDialogState {
    pub display_name: TextEdit,
    pub phone: TextEdit,
}

#[derive(Default)]
pub enum ComposerMode {
    #[default]
    Idle,
    Reply(QuotedMessage),
    Editing {
        chat: ChatId,
        message_id: MessageId,
        stashed_draft: String,
        stashed_reply: Option<QuotedMessage>,
    },
}

impl ComposerMode {
    pub fn is_editing(&self) -> bool {
        matches!(self, Self::Editing { .. })
    }

    pub fn editing_target(&self) -> Option<(ChatId, MessageId)> {
        match self {
            Self::Editing { chat, message_id, .. } => Some((chat.clone(), message_id.clone())),
            _ => None,
        }
    }

    pub fn reply(&self) -> Option<&QuotedMessage> {
        match self {
            Self::Reply(quote) => Some(quote),
            _ => None,
        }
    }
}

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
    pub fn is_none(self) -> bool { matches!(self, Self::None) }
    pub fn is_some(self) -> bool { matches!(self, Self::Selected(_)) }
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
    Cooling { since: f64 },
}

impl CooldownPhase {
    pub fn mark(&mut self, now: f64) { *self = Self::Cooling { since: now }; }

    pub fn is_cooling_at(&self, now: f64, duration: f64) -> bool {
        matches!(self, Self::Cooling { since } if (now - since).abs() < duration)
    }

    pub fn allows_at(&self, now: f64, duration: f64) -> bool {
        match self { Self::Ready => true, Self::Cooling { since } => (now - since).abs() >= duration }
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

#[allow(clippy::large_enum_variant)]
pub enum ComposerEvent {
    SetReply(QuotedMessage),
    ClearReply,
    DraftEdited,
    MentionPicked {
        label: String,
        token: String,
        mention: Mention,
    },
    ResetMentionIndex,
    MoveMentionIndex {
        delta: isize,
        count: usize,
    },
    SetMentionDismissal(Option<usize>),
    ToggleViewOnce,
    SelectEmojiCategory {
        reaction: bool,
        index: usize,
    },
    StartEdit {
        chat: ChatId,
        message_id: MessageId,
        body: String,
    },
    CancelEdit,
    EndEdit,
    ClearAfterSend,
    ToggleAttachMenu,
    CloseAttachMenu,
    ToggleEmojiPicker { now: f64 },
    CloseEmojiPicker,
    CloseEmojiPickerAt { now: f64 },
    SelectPickerTab(ComposerPickerTab),
    AttachmentSelect(usize),
    AttachmentForceSelect(usize),
    AttachmentClear,
    AttachmentRemoved { index: usize, remaining: usize },
    OpenReactionPicker {
        chat: ChatId,
        message_id: MessageId,
    },
    CloseReactionPicker,
    ToggleReactionPickerExpanded,
    OpenReactionDetails {
        chat: ChatId,
        message_id: MessageId,
        emoji: Option<String>,
    },
    CloseReactionDetails,
    SetReactionDetailsFilter(Option<String>),
    TogglePollVotes {
        chat: ChatId,
        message_id: MessageId,
    },
    OpenPollDialog(PollDialogState),
    ClosePollDialog,
    OpenEventDialog(EventDialogState),
    CloseEventDialog,
    OpenContactDialog(ContactDialogState),
    CloseContactDialog,
    SetPollQuiz(bool),
    SetPollCorrectOption(usize),
    RemovePollOption(usize),
    AddPollOption,
    TogglePollMultiple,
}

pub struct ComposerState {
    pub composer_draft: TextEdit,
    pub mode: ComposerMode,
    pub pending_attachments: Vec<PendingAttachment>,
    pub pending_attachments_by_chat: HashMap<ChatId, (Vec<PendingAttachment>, AttachmentFocus)>,
    pub attachment_focus: AttachmentFocus,
    pub attach_menu: AttachMenuPhase,
    pub emoji_picker: EmojiPickerPhase,
    pub poll_votes_open: HashSet<(ChatId, MessageId)>,
    pub create_poll_dialog: DialogSlot<PollDialogState>,
    pub create_event_dialog: DialogSlot<EventDialogState>,
    pub create_contact_dialog: DialogSlot<ContactDialogState>,
    pub last_send_cooldown: CooldownPhase,
    pub drafts: HashMap<ChatId, String>,
    pub composer_picker_tab: ComposerPickerTab,
    pub stickers: Vec<StickerEntry>,
    pub stickers_load: LoadState,
    pub composer_mentions: Vec<(String, String, Mention)>,
    pub mention_index: usize,
    pub mention_dismissal: MentionDismissal,
    pub emoji_closed_cooldown: CooldownPhase,
    pub emoji_search: TextEdit,
    pub emoji_category: usize,
    pub reaction: ReactionOverlay,
    pub reaction_emoji_search: TextEdit,
    pub reaction_emoji_category: usize,
}

impl Default for ComposerState {
    fn default() -> Self {
        Self {
            composer_draft: TextEdit::default(),
            mode: ComposerMode::Idle,
            pending_attachments: Vec::new(),
            pending_attachments_by_chat: HashMap::new(),
            attachment_focus: AttachmentFocus::None,
            attach_menu: AttachMenuPhase::Closed,
            emoji_picker: EmojiPickerPhase::Closed,
            poll_votes_open: HashSet::new(),
            create_poll_dialog: DialogSlot::default(),
            create_event_dialog: DialogSlot::default(),
            create_contact_dialog: DialogSlot::default(),
            last_send_cooldown: CooldownPhase::Ready,
            drafts: HashMap::new(),
            composer_picker_tab: ComposerPickerTab::Emoji,
            stickers: Vec::new(),
            stickers_load: LoadState::Idle,
            composer_mentions: Vec::new(),
            mention_index: 0,
            mention_dismissal: MentionDismissal::Active,
            emoji_closed_cooldown: CooldownPhase::Ready,
            emoji_search: TextEdit::default(),
            emoji_category: 0,
            reaction: ReactionOverlay::Closed,
            reaction_emoji_search: TextEdit::default(),
            reaction_emoji_category: 0,
        }
    }
}

impl Drop for ComposerState {
    fn drop(&mut self) {
        let stashed = self
            .pending_attachments_by_chat
            .drain()
            .flat_map(|(_, (attachments, _))| attachments);
        for attachment in self.pending_attachments.drain(..).chain(stashed) {
            if attachment.temp_file {
                let _ = std::fs::remove_file(&attachment.path);
            }
        }
    }
}

impl ComposerState {
    pub fn is_editing(&self) -> bool {
        self.mode.is_editing()
    }

    pub fn editing_target(&self) -> Option<(ChatId, MessageId)> {
        self.mode.editing_target()
    }

    pub fn reply(&self) -> Option<&QuotedMessage> {
        self.mode.reply()
    }

    pub fn take_reply(&mut self) -> Option<QuotedMessage> {
        match std::mem::take(&mut self.mode) {
            ComposerMode::Reply(quote) => Some(quote),
            other => {
                self.mode = other;
                None
            }
        }
    }

    pub fn set_reply(&mut self, quote: QuotedMessage) {
        self.mode = ComposerMode::Reply(quote);
        self.composer_draft.focused = true;
    }

    fn start_edit(&mut self, chat: ChatId, message_id: MessageId, body: String) {
        match &mut self.mode {
            ComposerMode::Editing {
                chat: existing_chat,
                message_id: existing_id,
                ..
            } => {
                *existing_chat = chat;
                *existing_id = message_id;
            }
            _ => {
                let stashed_draft = self.composer_draft.text.clone();
                let stashed_reply = self.take_reply();
                self.mode = ComposerMode::Editing {
                    chat,
                    message_id,
                    stashed_draft,
                    stashed_reply,
                };
            }
        }
        self.composer_draft = TextEdit::new(body);
        self.composer_draft.focused = true;
    }

    fn cancel_edit(&mut self) -> bool {
        let mode = std::mem::take(&mut self.mode);
        if let ComposerMode::Editing {
            stashed_draft,
            stashed_reply,
            ..
        } = mode
        {
            self.composer_draft = TextEdit::new(stashed_draft);
            if let Some(quote) = stashed_reply {
                self.mode = ComposerMode::Reply(quote);
            }
            true
        } else {
            self.mode = mode;
            false
        }
    }

    pub fn rebind_chat(&mut self, from: &ChatId, into: &ChatId) {
        if let ComposerMode::Editing { chat, .. } = &mut self.mode
            && chat == from
        {
            *chat = into.clone();
        }
        match &mut self.reaction {
            ReactionOverlay::Picker { chat, .. } | ReactionOverlay::Details { chat, .. }
                if chat == from =>
            {
                *chat = into.clone();
            }
            _ => {}
        }
    }

    pub fn clear_stashed_reply_matching(&mut self, chat: &ChatId, id: Option<&MessageId>) {
        if let ComposerMode::Editing {
            chat: edit_chat,
            stashed_reply,
            ..
        } = &mut self.mode
            && edit_chat == chat
            && stashed_reply
                .as_ref()
                .is_some_and(|q| id.is_none_or(|target| &q.message_id == target))
        {
            *stashed_reply = None;
        }
    }

    pub fn step(&mut self, event: ComposerEvent) -> Effect {
        match event {
            ComposerEvent::SetReply(quote) => {
                self.set_reply(quote);
                Effect::changed(true)
            }
            ComposerEvent::ClearReply => {
                let had = matches!(self.mode, ComposerMode::Reply(_));
                if had {
                    self.mode = ComposerMode::Idle;
                }
                Effect::changed(had)
            }
            ComposerEvent::DraftEdited => {
                self.mention_index = 0;
                if self.mention_dismissal.dismissed_at().is_some()
                    && crate::ui::format::mention_query(
                        &self.composer_draft.text,
                        self.composer_draft.focus,
                    )
                    .map(|(at, _)| at)
                        != self.mention_dismissal.dismissed_at()
                {
                    self.mention_dismissal.clear();
                }
                Effect::changed(true)
            }
            ComposerEvent::MentionPicked {
                label,
                token,
                mention,
            } => {
                self.composer_mentions.retain(|(existing, _, _)| existing != &label);
                self.composer_mentions.push((label, token, mention));
                self.mention_index = 0;
                Effect::changed(true)
            }
            ComposerEvent::ResetMentionIndex => {
                let changed = self.mention_index != 0;
                self.mention_index = 0;
                Effect::changed(changed)
            }
            ComposerEvent::MoveMentionIndex { delta, count } => {
                if count == 0 {
                    return Effect::none();
                }
                let next = (self.mention_index as isize + delta).rem_euclid(count as isize) as usize;
                let changed = next != self.mention_index;
                self.mention_index = next;
                Effect::changed(changed)
            }
            ComposerEvent::SetMentionDismissal(at) => {
                let changed = self.mention_dismissal.dismissed_at() != at;
                self.mention_dismissal.set(at);
                Effect::changed(changed)
            }
            ComposerEvent::ToggleViewOnce => {
                let changed = if let Some(item) = self.pending_attachments.first_mut() {
                    item.view_once = !item.view_once;
                    true
                } else {
                    false
                };
                Effect::changed(changed)
            }
            ComposerEvent::SelectEmojiCategory { reaction, index } => {
                if reaction {
                    self.reaction_emoji_category = index;
                    self.reaction_emoji_search.clear();
                } else {
                    self.emoji_category = index;
                    self.emoji_search.clear();
                }
                Effect::changed(true)
            }
            ComposerEvent::StartEdit {
                chat,
                message_id,
                body,
            } => {
                self.start_edit(chat, message_id, body);
                Effect::changed(true)
            }
            ComposerEvent::CancelEdit => Effect::changed(self.cancel_edit()),
            ComposerEvent::EndEdit => {
                let was = self.is_editing();
                if was {
                    self.mode = ComposerMode::Idle;
                }
                Effect::changed(was)
            }
            ComposerEvent::ClearAfterSend => {
                let changed = !matches!(self.mode, ComposerMode::Idle)
                    || self.emoji_picker.is_open()
                    || !self.composer_draft.text.is_empty()
                    || !self.composer_mentions.is_empty()
                    || self.mention_index != 0
                    || self.mention_dismissal.dismissed_at().is_some();
                self.mode = ComposerMode::Idle;
                self.emoji_picker = EmojiPickerPhase::Closed;
                self.composer_draft.clear();
                self.composer_mentions.clear();
                self.mention_index = 0;
                self.mention_dismissal.clear();
                Effect::changed(changed)
            }
            ComposerEvent::ToggleAttachMenu => {
                self.attach_menu = match self.attach_menu {
                    AttachMenuPhase::Closed => {
                        self.emoji_picker = EmojiPickerPhase::Closed;
                        AttachMenuPhase::Open
                    }
                    AttachMenuPhase::Open => AttachMenuPhase::Closed,
                };
                Effect::changed(true)
            }
            ComposerEvent::CloseAttachMenu => {
                let changed = self.attach_menu.is_open();
                self.attach_menu = AttachMenuPhase::Closed;
                Effect::changed(changed)
            }
            ComposerEvent::ToggleEmojiPicker { now } => {
                if self.emoji_picker.is_open() {
                    self.emoji_picker = EmojiPickerPhase::Closed;
                    return Effect::changed(true);
                }
                if self
                    .emoji_closed_cooldown
                    .allows_at(now, EMOJI_REOPEN_COOLDOWN_SECS)
                {
                    self.emoji_picker = EmojiPickerPhase::Open;
                    let mut effect = Effect::changed(true);
                    if !self.stickers_load.is_loaded() {
                        effect.sides.push(SideEffect::Command(UiCommand::LoadStickers));
                    }
                    effect
                } else {
                    Effect::none()
                }
            }
            ComposerEvent::CloseEmojiPicker => {
                let changed = self.emoji_picker.is_open();
                self.emoji_picker = EmojiPickerPhase::Closed;
                Effect::changed(changed)
            }
            ComposerEvent::CloseEmojiPickerAt { now } => {
                let changed = self.emoji_picker.is_open()
                    || self.emoji_closed_cooldown != CooldownPhase::Cooling { since: now };
                self.emoji_picker = EmojiPickerPhase::Closed;
                self.emoji_closed_cooldown.mark(now);
                Effect::changed(changed)
            }
            ComposerEvent::SelectPickerTab(tab) => {
                let changed = self.composer_picker_tab != tab;
                self.composer_picker_tab = tab;
                let mut effect = Effect::changed(changed);
                if tab == ComposerPickerTab::Stickers && !self.stickers_load.is_loaded() {
                    effect.sides.push(SideEffect::Command(UiCommand::LoadStickers));
                }
                effect
            }
            ComposerEvent::AttachmentSelect(index) => {
                if self.attachment_focus == AttachmentFocus::Selected(index) {
                    return Effect::none();
                }
                self.attachment_focus = AttachmentFocus::Selected(index);
                Effect::changed(true)
            }
            ComposerEvent::AttachmentForceSelect(index) => {
                self.attachment_focus = AttachmentFocus::Selected(index);
                Effect::changed(true)
            }
            ComposerEvent::AttachmentClear => {
                let changed = self.attachment_focus.is_some();
                self.attachment_focus = AttachmentFocus::None;
                Effect::changed(changed)
            }
            ComposerEvent::AttachmentRemoved { index, remaining } => {
                if let AttachmentFocus::Selected(selected) = self.attachment_focus {
                    if selected == index {
                        self.attachment_focus = if remaining == 0 {
                            AttachmentFocus::None
                        } else {
                            AttachmentFocus::Selected(index.min(remaining - 1))
                        };
                    } else if selected > index {
                        self.attachment_focus = AttachmentFocus::Selected(selected - 1);
                    }
                }
                Effect::changed(true)
            }
            ComposerEvent::OpenReactionPicker { chat, message_id } => {
                self.reaction = ReactionOverlay::Picker {
                    chat,
                    message_id,
                    expanded: false,
                };
                self.reaction_emoji_search = TextEdit::default();
                self.reaction_emoji_category = 0;
                Effect::changed(true)
            }
            ComposerEvent::CloseReactionPicker => {
                let changed = matches!(self.reaction, ReactionOverlay::Picker { .. });
                if changed {
                    self.reaction = ReactionOverlay::Closed;
                }
                self.reaction_emoji_search = TextEdit::default();
                self.reaction_emoji_category = 0;
                Effect::changed(changed)
            }
            ComposerEvent::ToggleReactionPickerExpanded => {
                if let ReactionOverlay::Picker { expanded, .. } = &mut self.reaction {
                    *expanded = !*expanded;
                    return Effect::changed(true);
                }
                Effect::none()
            }
            ComposerEvent::OpenReactionDetails {
                chat,
                message_id,
                emoji,
            } => {
                self.reaction = ReactionOverlay::Details {
                    chat,
                    message_id,
                    emoji,
                };
                self.reaction_emoji_search = TextEdit::default();
                self.reaction_emoji_category = 0;
                Effect::changed(true)
            }
            ComposerEvent::CloseReactionDetails => {
                let changed = matches!(self.reaction, ReactionOverlay::Details { .. });
                if changed {
                    self.reaction = ReactionOverlay::Closed;
                }
                Effect::changed(changed)
            }
            ComposerEvent::SetReactionDetailsFilter(emoji) => {
                if let ReactionOverlay::Details {
                    emoji: selected, ..
                } = &mut self.reaction
                {
                    *selected = emoji;
                    return Effect::changed(true);
                }
                Effect::none()
            }
            ComposerEvent::TogglePollVotes { chat, message_id } => {
                let key = (chat, message_id);
                if !self.poll_votes_open.remove(&key) {
                    self.poll_votes_open.insert(key);
                }
                Effect::changed(true)
            }
            ComposerEvent::OpenPollDialog(dialog) => {
                self.create_poll_dialog.step(DialogEvent::Open(dialog))
            }
            ComposerEvent::ClosePollDialog => {
                self.create_poll_dialog.step(DialogEvent::Close)
            }
            ComposerEvent::OpenEventDialog(dialog) => {
                self.create_event_dialog.step(DialogEvent::Open(dialog))
            }
            ComposerEvent::CloseEventDialog => {
                self.create_event_dialog.step(DialogEvent::Close)
            }
            ComposerEvent::OpenContactDialog(dialog) => {
                self.create_contact_dialog.step(DialogEvent::Open(dialog))
            }
            ComposerEvent::CloseContactDialog => {
                self.create_contact_dialog.step(DialogEvent::Close)
            }
            ComposerEvent::SetPollQuiz(is_quiz) => {
                if let Some(dialog) = self.create_poll_dialog.as_mut() {
                    dialog.is_quiz = is_quiz;
                    if dialog.is_quiz {
                        dialog.multiple = false;
                        if dialog.correct_option.is_none() && !dialog.options.is_empty() {
                            dialog.correct_option = Some(0);
                        }
                    }
                }
                Effect::changed(true)
            }
            ComposerEvent::SetPollCorrectOption(index) => {
                if let Some(dialog) = self.create_poll_dialog.as_mut() {
                    dialog.correct_option = Some(index);
                }
                Effect::changed(true)
            }
            ComposerEvent::RemovePollOption(index) => {
                if let Some(dialog) = self.create_poll_dialog.as_mut()
                    && index < dialog.options.len()
                {
                    dialog.options.remove(index);
                    if let Some(correct) = dialog.correct_option {
                        if correct == index {
                            dialog.correct_option = (!dialog.options.is_empty())
                                .then(|| index.min(dialog.options.len() - 1));
                        } else if correct > index {
                            dialog.correct_option = Some(correct - 1);
                        }
                    }
                    return Effect::changed(true);
                }
                Effect::none()
            }
            ComposerEvent::AddPollOption => {
                if let Some(dialog) = self.create_poll_dialog.as_mut()
                    && dialog.options.len() < 12
                {
                    dialog.options.push(TextEdit::default());
                    return Effect::changed(true);
                }
                Effect::none()
            }
            ComposerEvent::TogglePollMultiple => {
                if let Some(dialog) = self.create_poll_dialog.as_mut() {
                    dialog.multiple = !dialog.multiple;
                    return Effect::changed(true);
                }
                Effect::none()
            }
        }
    }
}
