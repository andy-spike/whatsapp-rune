use super::*;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SearchFilter {
    #[default]
    None,
    Only(SearchMediaFilter),
}

impl SearchFilter {
    pub fn value(self) -> Option<SearchMediaFilter> {
        match self {
            Self::None => None,
            Self::Only(filter) => Some(filter),
        }
    }

    pub fn is_only(self, filter: SearchMediaFilter) -> bool {
        self == Self::Only(filter)
    }

    pub fn is_set(self) -> bool {
        !matches!(self, Self::None)
    }

    pub fn toggle(self, filter: SearchMediaFilter) -> Self {
        if self.is_only(filter) {
            Self::None
        } else {
            Self::Only(filter)
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum GlobalSearchPhase {
    #[default]
    Closed,
    Active {
        request_id: u64,
    },
}

impl GlobalSearchPhase {
    pub fn is_active(self) -> bool {
        matches!(self, Self::Active { .. })
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ChatSearchPhase {
    #[default]
    Closed,
    Idle,
    Searching,
}

impl ChatSearchPhase {
    pub fn is_open(self) -> bool {
        !matches!(self, Self::Closed)
    }

    pub fn is_searching(self) -> bool {
        matches!(self, Self::Searching)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DateJumpPhase {
    #[default]
    Closed,
    Open,
}

#[derive(Default)]
pub struct ChatSearchState {
    pub phase: ChatSearchPhase,
    pub query: TextEdit,
    pub request_id: u64,
    pub hits: Vec<SearchHit>,
    pub index: usize,
    pub date_popover: DateJumpPhase,
    pub date_input: TextEdit,
}

impl ChatSearchState {
    pub fn is_open(&self) -> bool {
        self.phase.is_open()
    }

    pub fn is_searching(&self) -> bool {
        self.phase.is_searching()
    }

    pub fn is_date_open(&self) -> bool {
        matches!(self.date_popover, DateJumpPhase::Open)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum QuickSwitcherPhase {
    #[default]
    Closed,
    Open,
}

impl QuickSwitcherPhase {
    pub fn is_open(self) -> bool {
        matches!(self, Self::Open)
    }
}

pub struct QuickSwitcherState {
    pub phase: QuickSwitcherPhase,
    pub input: TextEdit,
    pub index: usize,
}

impl Default for QuickSwitcherState {
    fn default() -> Self {
        Self {
            phase: QuickSwitcherPhase::Closed,
            input: TextEdit::default(),
            index: 0,
        }
    }
}

pub enum QuickSwitcherEvent {
    Open,
    Close,
    Move { delta: isize, len: usize },
    ResetIndex,
}

impl QuickSwitcherState {
    pub fn is_open(&self) -> bool {
        self.phase.is_open()
    }

    pub fn step(&mut self, event: QuickSwitcherEvent) -> Effect {
        match event {
            QuickSwitcherEvent::Open => {
                self.phase = QuickSwitcherPhase::Open;
                self.index = 0;
                self.input = TextEdit::default();
                self.input.focused = true;
                Effect::changed(true)
            }
            QuickSwitcherEvent::Close => {
                self.phase = QuickSwitcherPhase::Closed;
                self.index = 0;
                self.input = TextEdit::default();
                Effect::changed(true)
            }
            QuickSwitcherEvent::ResetIndex => {
                let changed = self.index != 0;
                self.index = 0;
                Effect::changed(changed)
            }
            QuickSwitcherEvent::Move { delta, len } => {
                if len == 0 {
                    let changed = self.index != 0;
                    self.index = 0;
                    return Effect::changed(changed);
                }
                let next = (self.index as isize + delta).clamp(0, len as isize - 1) as usize;
                let changed = next != self.index;
                self.index = next;
                Effect::changed(changed)
            }
        }
    }
}

pub enum SearchEvent {
    Trigger {
        query: String,
        chat: Option<ChatId>,
    },
    TypeQuery(String),
    Blur,
    ToggleFilter(SearchMediaFilter),
    Results {
        request_id: u64,
        hits: Vec<SearchHit>,
    },
    Clear,
    ChatOpen,
    ChatClose,
    ChatTrigger {
        chat: ChatId,
    },
    ChatResults {
        request_id: u64,
        hits: Vec<SearchHit>,
    },
    ChatStep {
        delta: isize,
    },
    ChatDateToggle,
    ClearChatQuery,
}

pub struct SearchState {
    pub search_input: TextEdit,
    pub search_filter: SearchFilter,
    pub phase: GlobalSearchPhase,
    pub search_request_id: u64,
    pub search_hits: Vec<SearchHit>,
    pub search_cursor: usize,
    pub quick_switcher: QuickSwitcherState,
    pub chat_search: ChatSearchState,
}

impl Default for SearchState {
    fn default() -> Self {
        Self {
            search_input: TextEdit::default(),
            search_filter: SearchFilter::None,
            phase: GlobalSearchPhase::Closed,
            search_request_id: 0,
            search_hits: Vec::new(),
            search_cursor: 0,
            quick_switcher: QuickSwitcherState::default(),
            chat_search: ChatSearchState::default(),
        }
    }
}

impl SearchState {
    pub fn is_active(&self) -> bool {
        self.phase.is_active()
    }

    fn trigger_global(&mut self, query: String, chat: Option<ChatId>) -> Effect {
        self.search_request_id = self.search_request_id.wrapping_add(1);
        let request_id = self.search_request_id;
        self.search_hits.clear();
        let trimmed = query.trim();
        let filter = if chat.is_none() {
            self.search_filter.value()
        } else {
            None
        };
        if trimmed.is_empty() && filter.is_none() {
            self.phase = GlobalSearchPhase::Closed;
            return Effect::changed(true);
        }
        self.phase = GlobalSearchPhase::Active { request_id };
        Effect::changed(true).command(UiCommand::Search {
            request_id,
            query: trimmed.to_owned(),
            chat,
            filter,
            limit: 40,
        })
    }

    pub fn step(&mut self, event: SearchEvent) -> Effect {
        match event {
            SearchEvent::Trigger { query, chat } => self.trigger_global(query, chat),
            SearchEvent::TypeQuery(query) => {
                self.search_cursor = 0;
                self.trigger_global(query, None)
            }
            SearchEvent::Blur => {
                let changed = self.search_input.focused;
                self.search_input.focused = false;
                Effect::changed(changed)
            }
            SearchEvent::ToggleFilter(filter) => {
                self.search_filter = self.search_filter.toggle(filter);
                self.search_cursor = 0;
                let query = self.search_input.text.clone();
                let mut result = self.trigger_global(query, None);
                result.changed = true;
                result
            }
            SearchEvent::Results { request_id, hits } => match self.phase {
                GlobalSearchPhase::Active { request_id: active } if active == request_id => {
                    self.search_hits = hits;
                    Effect::changed(true)
                }
                _ => Effect::none(),
            },
            SearchEvent::Clear => {
                self.search_cursor = 0;
                let focused = self.search_input.focused;
                self.search_input = TextEdit::default();
                self.search_input.focused = focused;
                self.search_filter = SearchFilter::None;
                let mut effect = self.trigger_global(String::new(), None);
                effect.changed = true;
                effect
            }
            SearchEvent::ChatOpen => {
                if !self.chat_search.is_open() {
                    self.chat_search.phase = ChatSearchPhase::Idle;
                    self.chat_search.query.focused = true;
                }
                Effect::changed(true)
            }
            SearchEvent::ChatClose => {
                self.chat_search = ChatSearchState::default();
                Effect::changed(true)
            }
            SearchEvent::ChatTrigger { chat } => {
                self.search_request_id = self.search_request_id.wrapping_add(1);
                let request_id = self.search_request_id;
                self.chat_search.request_id = request_id;
                self.chat_search.hits.clear();
                self.chat_search.index = 0;
                let trimmed = self.chat_search.query.text.trim().to_owned();
                if trimmed.is_empty() {
                    self.chat_search.phase = ChatSearchPhase::Idle;
                    return Effect::changed(true);
                }
                self.chat_search.phase = ChatSearchPhase::Searching;
                Effect::changed(true).command(UiCommand::Search {
                    request_id,
                    query: trimmed,
                    chat: Some(chat),
                    filter: None,
                    limit: 60,
                })
            }
            SearchEvent::ChatResults { request_id, hits } => {
                if self.chat_search.is_open() && request_id == self.chat_search.request_id {
                    self.chat_search.phase = ChatSearchPhase::Idle;
                    self.chat_search.hits = hits;
                    self.chat_search.index = 0;
                    Effect::changed(true)
                } else {
                    Effect::none()
                }
            }
            SearchEvent::ChatStep { delta } => {
                let len = self.chat_search.hits.len();
                if len == 0 || !self.chat_search.is_open() {
                    return Effect::none();
                }
                let next =
                    (self.chat_search.index as isize + delta).rem_euclid(len as isize) as usize;
                self.chat_search.index = next;
                Effect::changed(true)
            }
            SearchEvent::ChatDateToggle => {
                match self.chat_search.date_popover {
                    DateJumpPhase::Closed => {
                        self.chat_search.date_popover = DateJumpPhase::Open;
                        let mut edit = TextEdit::default();
                        edit.focused = true;
                        self.chat_search.date_input = edit;
                    }
                    DateJumpPhase::Open => {
                        self.chat_search.date_popover = DateJumpPhase::Closed;
                        self.chat_search.date_input = TextEdit::default();
                    }
                }
                Effect::changed(true)
            }
            SearchEvent::ClearChatQuery => {
                self.chat_search.query = TextEdit::default();
                Effect::changed(true)
            }
        }
    }
}

impl AppUiState {
    pub fn search_step(&mut self, event: SearchEvent) -> bool {
        let effect = self.search.step(event);
        self.apply_effect(effect)
    }

    pub fn quick_switcher_step(&mut self, event: QuickSwitcherEvent) -> bool {
        let effect = self.search.quick_switcher.step(event);
        self.apply_effect(effect)
    }

    pub fn open_quick_switcher(&mut self) {
        self.quick_switcher_step(QuickSwitcherEvent::Open);
    }

    pub fn close_quick_switcher(&mut self) {
        self.quick_switcher_step(QuickSwitcherEvent::Close);
    }

    pub fn move_quick_switcher(&mut self, delta: isize, len: usize) {
        self.quick_switcher_step(QuickSwitcherEvent::Move { delta, len });
    }

    pub fn reset_quick_switcher_index(&mut self) {
        self.quick_switcher_step(QuickSwitcherEvent::ResetIndex);
    }

    pub fn trigger_search(&mut self, query: String, chat: Option<ChatId>) {
        self.search_step(SearchEvent::Trigger { query, chat });
    }

    pub fn toggle_search_filter(&mut self, filter: SearchMediaFilter) {
        self.search_step(SearchEvent::ToggleFilter(filter));
    }

    pub fn trigger_chat_search(&mut self) {
        let Some(chat) = self.chat.active_chat.id_cloned() else {
            return;
        };
        self.set_highlighted_message(None);
        self.chat.pending_jump.step(PendingJumpEvent::ClearAround);
        self.search_step(SearchEvent::ChatTrigger { chat });
    }

    fn chat_search_selected_hit(&self) -> Option<SearchHit> {
        let search = &self.search.chat_search;
        search.hits.get(search.index).cloned()
    }

    pub fn step_chat_search(&mut self, delta: isize) -> Option<SearchHit> {
        if !self.search.chat_search.is_open() || self.search.chat_search.hits.is_empty() {
            return None;
        }
        self.search_step(SearchEvent::ChatStep { delta });
        self.chat_search_selected_hit()
    }

    pub(crate) fn on_search_results(&mut self, request_id: u64, hits: Vec<SearchHit>) -> bool {
        let chat_match =
            self.search.chat_search.is_open() && request_id == self.search.chat_search.request_id;
        if chat_match {
            self.search_step(SearchEvent::ChatResults { request_id, hits });
            if let Some(first) = self.search.chat_search.hits.first().cloned() {
                self.set_highlighted_message(Some(first.message_id.clone()));
                let loaded = self
                    .chat
                    .messages
                    .get(&first.chat_id)
                    .is_some_and(|l| l.iter().any(|m| m.id == first.message_id));
                if loaded {
                    self.request_reveal(first.chat_id, first.message_id);
                } else {
                    self.request_messages_around(
                        first.chat_id,
                        first.message_id,
                        DEFAULT_MESSAGE_PAGE_SIZE,
                    );
                }
            } else {
                self.set_highlighted_message(None);
            }
            true
        } else {
            self.search_step(SearchEvent::Results { request_id, hits })
        }
    }
}
