use super::*;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SecurityCodePhase {
    #[default]
    Loading,
    Loaded,
}

impl SecurityCodePhase {
    pub fn is_loading(self) -> bool {
        matches!(self, Self::Loading)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SecurityCodeState {
    pub user: UserId,
    pub name: String,
    pub phase: SecurityCodePhase,
    pub digits: String,
    pub qr_data: Option<String>,
}

impl SecurityCodeState {
    pub fn is_loading(&self) -> bool {
        self.phase.is_loading()
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum UsernameLookupPhase {
    #[default]
    Idle,
    LookingUp {
        username: String,
    },
    KeyRequired {
        username: String,
        key_input: String,
    },
    NotFound {
        username: String,
    },
    Failed {
        username: String,
        message: String,
    },
}

impl UsernameLookupPhase {
    pub fn reset(&mut self) {
        *self = Self::Idle;
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum NewChatPhase {
    #[default]
    Closed,
    Open,
}

impl NewChatPhase {
    pub fn is_open(self) -> bool {
        matches!(self, Self::Open)
    }
}

pub enum NewChatEvent {
    Open,
    Close,
}

impl NewChatPhase {
    pub fn step(&mut self, event: NewChatEvent) -> Effect {
        let next = match event {
            NewChatEvent::Open => Self::Open,
            NewChatEvent::Close => Self::Closed,
        };
        let changed = *self != next;
        *self = next;
        Effect::changed(changed)
    }
}

impl AppUiState {
    pub fn open_security_code(&mut self, user: UserId, name: String) {
        self.contacts.security_code.open(SecurityCodeState {
            user: user.clone(),
            name,
            phase: SecurityCodePhase::Loading,
            digits: String::new(),
            qr_data: None,
        });
        self.dispatch(UiCommand::FetchSecurityCode { user });
    }

    pub fn close_security_code(&mut self) {
        self.contacts.security_code.close();
    }

    pub fn request_block_contact(&mut self, user: UserId) {
        self.contacts.confirm_block_user.open(user);
    }

    pub fn cancel_block_contact(&mut self) {
        self.contacts.confirm_block_user.close();
    }

    pub fn confirm_block_contact(&mut self) {
        if let Some(user) = self.contacts.confirm_block_user.take() {
            self.dispatch(UiCommand::SetBlocked {
                user,
                blocked: true,
            });
        }
    }

    pub fn unblock_contact(&mut self, user: UserId) {
        self.dispatch(UiCommand::SetBlocked {
            user,
            blocked: false,
        });
    }

    pub fn open_new_chat(&mut self) {
        let effect = self.contacts.new_chat_phase.step(NewChatEvent::Open);
        self.apply_effect(effect);
        self.contacts.new_chat_query = TextEdit::default();
        self.contacts.new_chat_query.focused = true;
        self.dispatch(UiCommand::LoadContacts);
    }

    pub fn close_new_chat(&mut self) {
        let effect = self.contacts.new_chat_phase.step(NewChatEvent::Close);
        self.apply_effect(effect);
        self.contacts.new_chat_query = TextEdit::default();
    }

    pub(crate) fn request_contact_side_data(&mut self, user: &UserId) {
        if self.contacts.common_groups_loaded.insert(user.clone()) {
            self.dispatch(UiCommand::LoadCommonGroups { user: user.clone() });
        }
        if !self.contacts.blocklist_load.is_loaded() && !self.contacts.blocklist_load.is_loading() {
            self.contacts.blocklist_load = LoadState::Loading;
            self.dispatch(UiCommand::LoadBlocklist);
        }
        self.request_gallery_preview(&ChatId::new(user.0.clone()));
    }

    pub(crate) fn on_presence_changed(
        &mut self,
        chat: ChatId,
        name: Option<String>,
        state: PresenceState,
    ) -> bool {
        let prev = self.contacts.presences.insert(chat.clone(), state);
        let mut typing_changed = false;
        if let Some(summary) = self.chat_list.chats.iter_mut().find(|c| c.id == chat) {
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
        typing_changed || (self.chat.active_chat.id() == Some(&chat) && prev != Some(state))
    }
}

pub struct ContactsState {
    pub new_chat_phase: NewChatPhase,
    pub new_chat_query: TextEdit,
    pub presences: HashMap<ChatId, PresenceState>,
    pub items: HashMap<UserId, ContactInfo>,
    pub contact_directory: Vec<ContactInfo>,
    pub contact_editing: EditPhase,
    pub contact_name_input: TextEdit,
    pub common_groups: HashMap<UserId, Vec<GroupInfo>>,
    pub common_groups_loaded: HashSet<UserId>,
    pub blocklist: HashSet<UserId>,
    pub blocklist_load: LoadState,
    pub confirm_block_user: DialogSlot<UserId>,
    pub security_code: DialogSlot<SecurityCodeState>,
    pub username_lookup: UsernameLookupPhase,
    pub username_key_input: TextEdit,
}

impl Default for ContactsState {
    fn default() -> Self {
        Self {
            new_chat_phase: NewChatPhase::default(),
            new_chat_query: TextEdit::default(),
            presences: HashMap::new(),
            items: HashMap::new(),
            contact_directory: Vec::new(),
            contact_editing: EditPhase::default(),
            contact_name_input: TextEdit::default(),
            common_groups: HashMap::new(),
            common_groups_loaded: HashSet::new(),
            blocklist: HashSet::new(),
            blocklist_load: LoadState::Idle,
            confirm_block_user: DialogSlot::default(),
            security_code: DialogSlot::default(),
            username_lookup: UsernameLookupPhase::default(),
            username_key_input: TextEdit::default(),
        }
    }
}

impl AppUiState {
    pub fn lookup_username(&mut self, username: String, key: Option<String>) {
        let username = username
            .trim()
            .trim_start_matches('@')
            .trim()
            .to_ascii_lowercase();
        if username.is_empty() {
            self.push_toast("Enter a username", true);
            return;
        }
        self.contacts.username_lookup = UsernameLookupPhase::LookingUp {
            username: username.clone(),
        };
        self.dispatch(UiCommand::FindByUsername { username, key });
    }

    pub fn submit_username_key(&mut self) {
        let UsernameLookupPhase::KeyRequired { username, .. } = &self.contacts.username_lookup
        else {
            return;
        };
        let username = username.clone();
        let key = self.contacts.username_key_input.text.trim().to_owned();
        if key.is_empty() {
            self.push_toast("Enter the username key", true);
            return;
        }
        self.contacts.username_key_input = TextEdit::default();
        self.lookup_username(username, Some(key));
    }
}
