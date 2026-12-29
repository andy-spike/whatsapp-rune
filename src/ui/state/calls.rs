use super::call::link_dialog::handles_link_dialog_event;
use super::call::reactions::{CALL_REACTION_LIMIT, CALL_REACTION_SECS};
use super::calls_favorites::CallFavoritesDialogState;
use super::core::{INCOMING_CALL_TIMEOUT_SECS, INCOMING_CALL_WAKE_KEY};
use super::*;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CallFilter {
    #[default]
    All,
    Missed,
}

impl CallFilter {
    pub fn label(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::Missed => "Missed",
        }
    }

    pub fn matches(self, call: &CallRecord) -> bool {
        match self {
            Self::All => true,
            Self::Missed => call.outcome == CallOutcome::Missed,
        }
    }
}

#[derive(Clone)]
pub struct CallVideoTile {
    pub key: String,
    pub sender: String,
    pub image: Image,
}

#[derive(Default)]
pub enum CallSelection {
    #[default]
    None,
    Selected(String),
}

impl CallSelection {
    pub fn selected(&self) -> Option<&str> {
        match self {
            Self::None => None,
            Self::Selected(call_id) => Some(call_id),
        }
    }

    pub fn is_selected(&self, call_id: &str) -> bool {
        self.selected() == Some(call_id)
    }
}

#[derive(Default)]
pub enum IncomingCallPhase {
    #[default]
    Idle,
    Ringing(IncomingCallAlert),
}

impl IncomingCallPhase {
    pub fn alert(&self) -> Option<&IncomingCallAlert> {
        match self {
            Self::Idle => None,
            Self::Ringing(alert) => Some(alert),
        }
    }

    pub fn is_ringing(&self) -> bool {
        matches!(self, Self::Ringing(_))
    }
}

#[derive(Default)]
pub enum CallCamerasPhase {
    #[default]
    Idle,
    Loaded(Vec<CallCamera>),
}

impl CallCamerasPhase {
    pub fn cameras(&self) -> &[CallCamera] {
        match self {
            Self::Idle => &[],
            Self::Loaded(cameras) => cameras,
        }
    }

    pub fn is_loaded(&self) -> bool {
        matches!(self, Self::Loaded(_))
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MissedCallsBadge {
    #[default]
    Clear,
    Unseen,
}

impl MissedCallsBadge {
    pub fn is_unseen(self) -> bool {
        matches!(self, Self::Unseen)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CallViewMode {
    Compact,
    #[default]
    Expanded,
    Fullscreen,
}

#[allow(clippy::large_enum_variant)]
#[derive(Default)]
pub enum ActiveCallPhase {
    #[default]
    Idle,
    Active {
        call: ActiveCallState,
        mode: CallViewMode,
        elapsed_secs: u64,
    },
}

impl ActiveCallPhase {
    pub fn call(&self) -> Option<&ActiveCallState> {
        match self {
            Self::Idle => None,
            Self::Active { call, .. } => Some(call),
        }
    }

    pub fn is_active(&self) -> bool {
        matches!(self, Self::Active { .. })
    }

    pub fn view_mode(&self) -> CallViewMode {
        match self {
            Self::Active { mode, .. } => *mode,
            Self::Idle => CallViewMode::Expanded,
        }
    }

    pub fn is_expanded(&self) -> bool {
        matches!(self, Self::Active { mode: CallViewMode::Expanded, .. })
    }

    pub fn is_fullscreen(&self) -> bool {
        matches!(self, Self::Active { mode: CallViewMode::Fullscreen, .. })
    }

    pub fn elapsed_secs(&self) -> u64 {
        match self {
            Self::Active { elapsed_secs, .. } => *elapsed_secs,
            Self::Idle => 0,
        }
    }
}

pub enum CallEvent {
    RecordsLoaded { calls: Vec<CallRecord>, in_calls_section: bool, has_new_missed: bool },
    Select(String),
    ClearSelectionIf(String),
    SetFilter(CallFilter),
    ToggleExpanded,
    SetExpanded(bool),
    SetViewMode(CallViewMode),
    ActiveUpdated(Option<ActiveCallState>),
    ActiveTimer { connected_at: Option<i64>, now: i64 },
    IncomingRinging(IncomingCallAlert),
    IncomingEnded { call_id: String, reason: String, in_calls_section: bool, mark_missed: bool },
    IncomingTimeout,
    ClearIncoming,
    AcceptIncoming,
    AcceptIncomingVideo { with_video: bool },
    SilenceIncoming,
    DeclineIncoming,
    StartCallVideo,
    StopCallVideo,
    StartScreenShare,
    StopScreenShare,
    AcceptCallVideo,
    DismissVideoPrompt,
    CamerasLoaded(Vec<CallCamera>),
    RequestClearLogs,
    CancelClearLogs,
    MarkMissedSeen,
    OpenLinkDialog,
    CloseLinkDialog,
    CreateCallLink { is_video: bool },
    CallLinkCreated { url: String, is_video: bool },
    PreviewCallLink { request: String },
    CallLinkPreviewFinished { preview: Option<CallLinkPreviewInfo> },
    JoinPreviewedCallLink,
    CallLinkBack,
    ToggleReactionPicker,
    CloseReactionPicker,
    SendReaction { emoji: String },
    ToggleHandRaised,
    Reaction { call_id: String, participant: UserId, name: String, emoji: Option<String> },
    ExpireReactions { now: f64 },
}

pub struct CallsState {
    pub active: ActiveCallPhase,
    pub link_dialog: CallLinkDialogPhase,
    pub records: Vec<CallRecord>,
    pub load: LoadState,
    pub selected: CallSelection,
    pub call_filter: CallFilter,
    pub incoming: IncomingCallPhase,
    pub incoming_started_clock: Option<f64>,
    pub missed: MissedCallsBadge,
    pub confirm_clear: ConfirmPhase,
    pub cameras: CallCamerasPhase,
    pub video_remote: Option<Image>,
    pub video_local: Option<Image>,
    pub video_tiles: HashMap<String, CallVideoTile>,
    pub dismissed_video_prompt: u64,
    pub reaction_picker: CallReactionPickerPhase,
    pub reactions: Vec<CallReactionFloat>,
    pub next_reaction_id: u64,
    pub favorites_dialog: DialogSlot<CallFavoritesDialogState>,
}

impl Default for CallsState {
    fn default() -> Self {
        Self {
            active: ActiveCallPhase::default(),
            link_dialog: CallLinkDialogPhase::default(),
            records: Vec::new(),
            load: LoadState::Idle,
            selected: CallSelection::default(),
            call_filter: CallFilter::All,
            incoming: IncomingCallPhase::default(),
            incoming_started_clock: None,
            missed: MissedCallsBadge::default(),
            confirm_clear: ConfirmPhase::default(),
            cameras: CallCamerasPhase::default(),
            video_remote: None,
            video_local: None,
            video_tiles: HashMap::new(),
            dismissed_video_prompt: 0,
            reaction_picker: CallReactionPickerPhase::Closed,
            reactions: Vec::new(),
            next_reaction_id: 1,
            favorites_dialog: DialogSlot::default(),
        }
    }
}

impl CallsState {
    pub fn step(&mut self, event: CallEvent) -> Effect {
        if handles_link_dialog_event(&event) {
            return self.step_link_dialog(event);
        }
        match event {
            CallEvent::RecordsLoaded { calls, in_calls_section, has_new_missed } => {
                let selected_removed = self
                    .selected
                    .selected()
                    .is_some_and(|selected| !calls.iter().any(|call| call.call_id == selected));
                let mark_unseen = has_new_missed && !in_calls_section && !self.missed.is_unseen();
                let changed = self.records != calls
                    || !self.load.is_loaded()
                    || selected_removed
                    || mark_unseen;
                self.records = calls;
                self.load = LoadState::Loaded;
                if selected_removed {
                    self.selected = CallSelection::None;
                }
                if mark_unseen {
                    self.missed = MissedCallsBadge::Unseen;
                }
                Effect::changed(changed)
            }
            CallEvent::Select(call_id) => {
                self.selected = CallSelection::Selected(call_id);
                Effect::changed(true)
            }
            CallEvent::ClearSelectionIf(call_id) => {
                if self.selected.is_selected(&call_id) {
                    self.selected = CallSelection::None;
                    Effect::changed(true)
                } else {
                    Effect::none()
                }
            }
            CallEvent::SetFilter(filter) => {
                let changed = self.call_filter != filter;
                self.call_filter = filter;
                Effect::changed(changed)
            }
            CallEvent::ToggleExpanded => {
                if let ActiveCallPhase::Active { mode, .. } = &mut self.active {
                    let next = match *mode {
                        CallViewMode::Compact | CallViewMode::Fullscreen => CallViewMode::Expanded,
                        CallViewMode::Expanded => CallViewMode::Compact,
                    };
                    let changed = *mode != next;
                    *mode = next;
                    return Effect::changed(changed);
                }
                Effect::none()
            }
            CallEvent::SetExpanded(expanded) => {
                let next = if expanded {
                    CallViewMode::Expanded
                } else {
                    CallViewMode::Compact
                };
                if let ActiveCallPhase::Active { mode, .. } = &mut self.active {
                    let changed = *mode != next;
                    *mode = next;
                    return Effect::changed(changed);
                }
                Effect::none()
            }
            CallEvent::SetViewMode(next) => {
                if let ActiveCallPhase::Active { mode, .. } = &mut self.active {
                    let changed = *mode != next;
                    *mode = next;
                    return Effect::changed(changed);
                }
                Effect::none()
            }
            CallEvent::ActiveUpdated(call) => {
                let old = self.active.call().cloned();
                let changed = old != call;
                match call {
                    Some(active) => {
                        let was_idle = !self.active.is_active();
                        let same_call = old
                            .as_ref()
                            .is_some_and(|old| old.call_id == active.call_id);
                        if !same_call {
                            self.video_remote = None;
                            self.video_local = None;
                            self.video_tiles.clear();
                            self.dismissed_video_prompt = 0;
                            self.reaction_picker = CallReactionPickerPhase::Closed;
                            self.reactions.clear();
                        }
                        let (mut mode, mut elapsed_secs) = match &self.active {
                            ActiveCallPhase::Active {
                                mode,
                                elapsed_secs,
                                ..
                            } => (*mode, *elapsed_secs),
                            ActiveCallPhase::Idle => (CallViewMode::Expanded, 0),
                        };
                        if was_idle {
                            mode = CallViewMode::Expanded;
                            elapsed_secs = 0;
                        }
                        if active.connected_at.is_none() {
                            elapsed_secs = 0;
                        }
                        if let IncomingCallPhase::Ringing(alert) = &self.incoming
                            && alert.call_id == active.call_id
                        {
                            self.incoming = IncomingCallPhase::Idle;
                            self.incoming_started_clock = None;
                        }
                        self.active = ActiveCallPhase::Active {
                            call: active,
                            mode,
                            elapsed_secs,
                        };
                    }
                    None => {
                        self.active = ActiveCallPhase::Idle;
                        self.video_remote = None;
                        self.video_local = None;
                        self.video_tiles.clear();
                        self.dismissed_video_prompt = 0;
                        self.reaction_picker = CallReactionPickerPhase::Closed;
                        self.reactions.clear();
                    }
                }
                Effect::changed(changed)
            }
            CallEvent::ActiveTimer { connected_at, now } => match connected_at {
                Some(connected_at) => {
                    let elapsed = now.saturating_sub(connected_at).max(0) as u64;
                    if let ActiveCallPhase::Active { elapsed_secs, .. } = &mut self.active {
                        let changed = *elapsed_secs != elapsed;
                        *elapsed_secs = elapsed;
                        return Effect::changed(changed);
                    }
                    Effect::none()
                }
                None => {
                    if let ActiveCallPhase::Active { elapsed_secs, .. } = &mut self.active {
                        let had = *elapsed_secs != 0;
                        *elapsed_secs = 0;
                        return Effect::changed(had);
                    }
                    Effect::none()
                }
            },
            CallEvent::IncomingRinging(alert) => {
                self.incoming = IncomingCallPhase::Ringing(alert);
                self.incoming_started_clock = None;
                Effect::changed(true)
            }
            CallEvent::IncomingEnded { call_id, reason, in_calls_section, mark_missed } => {
                let mut changed = false;
                if matches!(&self.incoming, IncomingCallPhase::Ringing(alert) if alert.call_id == call_id)
                {
                    self.incoming = IncomingCallPhase::Idle;
                    self.incoming_started_clock = None;
                    changed = true;
                }
                if reason == "missed" && mark_missed && !in_calls_section && !self.missed.is_unseen() {
                    self.missed = MissedCallsBadge::Unseen;
                    changed = true;
                }
                Effect::changed(changed)
            }
            CallEvent::IncomingTimeout | CallEvent::ClearIncoming => {
                if self.incoming.is_ringing() {
                    self.incoming = IncomingCallPhase::Idle;
                    self.incoming_started_clock = None;
                    Effect::changed(true)
                } else {
                    Effect::none()
                }
            }
            CallEvent::AcceptIncoming
            | CallEvent::AcceptIncomingVideo { .. } => {
                let with_video = matches!(event, CallEvent::AcceptIncomingVideo { with_video: true });
                self.incoming_started_clock = None;
                match std::mem::take(&mut self.incoming) {
                    IncomingCallPhase::Idle => Effect::none(),
                    IncomingCallPhase::Ringing(alert) => {
                        Effect::changed(true).command(UiCommand::AcceptCall {
                            call_id: alert.call_id,
                            with_video,
                        })
                    }
                }
            }
            CallEvent::StartCallVideo => {
                if matches!(self.active, ActiveCallPhase::Active { .. }) {
                    Effect::changed(true).command(UiCommand::StartCallVideo)
                } else {
                    Effect::none()
                }
            }
            CallEvent::StopCallVideo => {
                if matches!(self.active, ActiveCallPhase::Active { .. }) {
                    Effect::changed(true).command(UiCommand::StopCallVideo)
                } else {
                    Effect::none()
                }
            }
            CallEvent::StartScreenShare => {
                if matches!(self.active, ActiveCallPhase::Active { .. }) {
                    Effect::changed(true).command(UiCommand::StartCallScreenShare)
                } else {
                    Effect::none()
                }
            }
            CallEvent::StopScreenShare => {
                if matches!(self.active, ActiveCallPhase::Active { .. }) {
                    Effect::changed(true).command(UiCommand::StopCallScreenShare)
                } else {
                    Effect::none()
                }
            }
            CallEvent::AcceptCallVideo => {
                if matches!(self.active, ActiveCallPhase::Active { .. }) {
                    Effect::changed(true).command(UiCommand::AcceptCallVideo)
                } else {
                    Effect::none()
                }
            }
            CallEvent::DismissVideoPrompt => {
                if let Some(call) = self.active.call() {
                    let prompt = call.video_prompt;
                    if prompt != self.dismissed_video_prompt {
                        self.dismissed_video_prompt = prompt;
                        return Effect::changed(true);
                    }
                }
                Effect::none()
            }
            CallEvent::CamerasLoaded(cameras) => {
                let changed = !matches!(&self.cameras, CallCamerasPhase::Loaded(old) if old == &cameras);
                self.cameras = CallCamerasPhase::Loaded(cameras);
                Effect::changed(changed)
            }
            CallEvent::SilenceIncoming => {
                self.incoming_started_clock = None;
                match std::mem::take(&mut self.incoming) {
                    IncomingCallPhase::Idle => Effect::none(),
                    IncomingCallPhase::Ringing(alert) => {
                        Effect::changed(true).command(UiCommand::SilenceIncomingCall {
                            call_id: alert.call_id,
                        })
                    }
                }
            }
            CallEvent::DeclineIncoming => {
                self.incoming_started_clock = None;
                match std::mem::take(&mut self.incoming) {
                    IncomingCallPhase::Idle => Effect::none(),
                    IncomingCallPhase::Ringing(alert) => {
                        Effect::changed(true).command(UiCommand::DeclineIncomingCall {
                            call_id: alert.call_id,
                        })
                    }
                }
            }
            CallEvent::RequestClearLogs => {
                let changed = !self.confirm_clear.is_open();
                self.confirm_clear = ConfirmPhase::Confirming;
                Effect::changed(changed)
            }
            CallEvent::CancelClearLogs => {
                let changed = self.confirm_clear.is_open();
                self.confirm_clear = ConfirmPhase::Closed;
                Effect::changed(changed)
            }
            CallEvent::MarkMissedSeen => {
                let changed = self.missed.is_unseen();
                self.missed = MissedCallsBadge::Clear;
                Effect::changed(changed)
            }
            CallEvent::ToggleReactionPicker => {
                let supported = self
                    .active
                    .call()
                    .is_some_and(|call| call.is_group);
                if !supported {
                    return Effect::none();
                }
                let next = if self.reaction_picker.is_open() {
                    CallReactionPickerPhase::Closed
                } else {
                    CallReactionPickerPhase::Open
                };
                let changed = self.reaction_picker != next;
                self.reaction_picker = next;
                Effect::changed(changed)
            }
            CallEvent::CloseReactionPicker => {
                let changed = self.reaction_picker.is_open();
                self.reaction_picker = CallReactionPickerPhase::Closed;
                Effect::changed(changed)
            }
            CallEvent::SendReaction { emoji } => {
                let supported = self
                    .active
                    .call()
                    .is_some_and(|call| call.is_group);
                if !supported {
                    return Effect::none();
                }
                self.reaction_picker = CallReactionPickerPhase::Closed;
                Effect::changed(true).command(UiCommand::SendCallReaction { emoji })
            }
            CallEvent::ToggleHandRaised => {
                let Some(raised) = self.active.call().filter(|call| call.is_group).map(|call| !call.hand_raised)
                else {
                    return Effect::none();
                };
                Effect::changed(true).command(UiCommand::SetCallHandRaised(raised))
            }
            CallEvent::Reaction {
                call_id,
                participant,
                name,
                emoji,
            } => {
                if self.active.call().map(|call| call.call_id.as_str()) != Some(call_id.as_str()) {
                    return Effect::none();
                }
                match emoji {
                    Some(emoji) if !emoji.is_empty() => {
                        self.next_reaction_id = self.next_reaction_id.wrapping_add(1).max(1);
                        self.reactions.push(CallReactionFloat {
                            id: self.next_reaction_id,
                            participant,
                            name,
                            emoji,
                            created_at: None,
                        });
                        if self.reactions.len() > CALL_REACTION_LIMIT {
                            let extra = self.reactions.len() - CALL_REACTION_LIMIT;
                            self.reactions.drain(..extra);
                        }
                        Effect::changed(true)
                    }
                    _ => {
                        let before = self.reactions.len();
                        self.reactions.retain(|entry| entry.participant != participant);
                        Effect::changed(self.reactions.len() != before)
                    }
                }
            }
            CallEvent::ExpireReactions { now } => {
                for reaction in &mut self.reactions {
                    if reaction.created_at.is_none() {
                        reaction.created_at = Some(now);
                    }
                }
                let before = self.reactions.len();
                self.reactions.retain(|reaction| {
                    reaction
                        .created_at
                        .is_some_and(|at| now - at < CALL_REACTION_SECS)
                });
                Effect::changed(self.reactions.len() != before)
            }
                    _ => Effect::none(),
        }
    }
}

impl AppUiState {
    pub fn calls_step(&mut self, event: CallEvent) -> bool {
        let closes_camera = matches!(
            &event,
            CallEvent::AcceptIncoming
                | CallEvent::AcceptIncomingVideo { .. }
                | CallEvent::AcceptCallVideo
                | CallEvent::StartCallVideo
                | CallEvent::StartScreenShare
                | CallEvent::JoinPreviewedCallLink
        );
        if closes_camera && self.camera.is_open() {
            self.close_camera_dialog();
        }
        let effect = self.calls.step(event);
        self.apply_effect(effect)
    }

    pub(crate) fn is_call_record_locked_hidden(&self, record: &CallRecord) -> bool {
        if self.locked_chats_accessible() {
            return false;
        }
        self.is_chat_locked_hidden(&record.chat_target())
            || (!record.is_group
                && record.chat_id.is_some()
                && self.is_chat_locked_hidden(&ChatId::new(record.peer_id.as_str())))
    }

    pub(crate) fn is_incoming_call_locked_hidden(&self, call: &IncomingCallAlert) -> bool {
        if self.locked_chats_accessible() {
            return false;
        }
        call.group_jid
            .as_ref()
            .is_some_and(|group| self.is_chat_locked_hidden(group))
            || self.is_chat_locked_hidden(&ChatId::new(call.caller.as_str()))
    }

    pub(crate) fn is_active_call_locked_hidden(&self, call: &ActiveCallState) -> bool {
        if self.locked_chats_accessible() {
            return false;
        }
        if call
            .peer_chat
            .as_ref()
            .is_some_and(|chat| self.is_chat_locked_hidden(chat))
        {
            return true;
        }
        if !call.is_group
            && call.participants.iter().any(|p| {
                self.session.own_user_id.as_ref() != Some(&p.user_id)
                    && self.is_chat_locked_hidden(&ChatId::new(p.user_id.as_str()))
            })
        {
            return true;
        }
        self.calls.records.iter().any(|record| {
            record.call_id == call.call_id && self.is_call_record_locked_hidden(record)
        })
    }

    pub fn select_call(&mut self, call_id: String) {
        self.calls_step(CallEvent::Select(call_id));
    }

    pub fn selected_call_record(&self) -> Option<&CallRecord> {
        let selected = self.calls.selected.selected()?;
        self.calls
            .records
            .iter()
            .find(|call| call.call_id == selected && !self.is_call_record_locked_hidden(call))
    }

    pub fn filtered_calls(&self) -> Vec<&CallRecord> {
        let mut calls: Vec<&CallRecord> = self
            .calls
            .records
            .iter()
            .filter(|call| {
                !self.is_call_record_locked_hidden(call) && self.calls.call_filter.matches(call)
            })
            .collect();
        calls.sort_by(|a, b| {
            b.started_at
                .cmp(&a.started_at)
                .then_with(|| a.call_id.cmp(&b.call_id))
        });
        calls
    }

    pub fn message_call_peer(&mut self, chat_id: ChatId) {
        self.chat_list.nav_section = NavSection::Chats;
        if matches!(
            self.chat_list.filter,
            ChatFilter::Archived | ChatFilter::Locked
        ) {
            self.lock_chat_access();
            self.chat_list.filter = ChatFilter::All;
            self.dispatch(UiCommand::LoadChats {
                filter: ChatFilter::All,
            });
        }
        self.select_chat(chat_id);
    }

    pub fn request_clear_call_logs(&mut self) {
        self.calls_step(CallEvent::RequestClearLogs);
    }

    pub fn cancel_clear_call_logs(&mut self) {
        self.calls_step(CallEvent::CancelClearLogs);
    }

    pub fn silence_incoming_call(&mut self) {
        if self.calls_step(CallEvent::SilenceIncoming) {
            self.push_toast("Incoming call silenced", false);
        }
    }

    pub fn decline_incoming_call(&mut self) {
        self.calls_step(CallEvent::DeclineIncoming);
    }

    pub fn remove_call_log(&mut self, call_id: String) {
        self.calls_step(CallEvent::ClearSelectionIf(call_id.clone()));
        self.dispatch(UiCommand::DeleteCallLog { call_id });
    }

    pub fn poll_active_call(&mut self, now: f64, tx: &mut Tx) -> bool {
        let changed = self.calls.poll_call_reactions(now, tx);
        let connected_at = self.calls.active.call().and_then(|call| call.connected_at);
        if let Some(connected_at) = connected_at {
            let elapsed = crate::ui::format::now_ts()
                .saturating_sub(connected_at)
                .max(0) as u64;
            let timer_changed = self.calls.active.elapsed_secs() != elapsed;
            if timer_changed {
                self.calls_step(CallEvent::ActiveTimer {
                    connected_at: Some(connected_at),
                    now: crate::ui::format::now_ts(),
                });
            }
            tx.wake_at_key(CALL_TIMER_WAKE_KEY, now + 0.5);
            changed || timer_changed
        } else {
            let had_elapsed = self.calls.active.elapsed_secs() != 0;
            if had_elapsed {
                self.calls_step(CallEvent::ActiveTimer {
                    connected_at: None,
                    now: crate::ui::format::now_ts(),
                });
            }
            tx.cancel_wake(CALL_TIMER_WAKE_KEY);
            changed || had_elapsed
        }
    }

    pub fn poll_incoming_call(&mut self, t: f64, tx: &mut Tx) -> bool {
        if !self.calls.incoming.is_ringing() || self.runtime.bridge.is_none() {
            tx.cancel_wake(INCOMING_CALL_WAKE_KEY);
            return false;
        }
        let started = *self.calls.incoming_started_clock.get_or_insert(t);
        if t - started >= INCOMING_CALL_TIMEOUT_SECS {
            tx.cancel_wake(INCOMING_CALL_WAKE_KEY);
            return self.calls_step(CallEvent::IncomingTimeout);
        }
        tx.wake_at_key(INCOMING_CALL_WAKE_KEY, started + INCOMING_CALL_TIMEOUT_SECS);
        false
    }
}
