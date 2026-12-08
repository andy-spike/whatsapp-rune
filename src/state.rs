//! Application state for the WhatsApp Rune desktop shell.

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ConnectionStatus {
    Unlinked,
    Connecting,
    Connected,
}

impl ConnectionStatus {
    pub fn label(&self) -> &'static str {
        match self {
            Self::Unlinked => "Not linked",
            Self::Connecting => "Connecting...",
            Self::Connected => "Connected",
        }
    }
}

#[derive(Clone, Debug)]
pub struct Message {
    pub id: u64,
    pub body: String,
    pub timestamp: String,
    pub outgoing: bool,
}

#[derive(Clone, Debug)]
pub struct Conversation {
    pub id: u64,
    pub name: String,
    pub initials: String,
    pub unread: u32,
    pub messages: Vec<Message>,
}

impl Conversation {
    pub fn preview(&self) -> &str {
        self.messages
            .last()
            .map(|m| m.body.as_str())
            .unwrap_or("No messages yet")
    }

    pub fn last_timestamp(&self) -> &str {
        self.messages
            .last()
            .map(|m| m.timestamp.as_str())
            .unwrap_or("")
    }
}

pub struct State {
    pub status: ConnectionStatus,
    pub conversations: Vec<Conversation>,
    pub active_chat_id: u64,
    pub force_light: bool,
}

impl Default for State {
    fn default() -> Self {
        let conversations = vec![
            Conversation {
                id: 1,
                name: "Saved Notes".into(),
                initials: "SN".into(),
                unread: 0,
                messages: vec![
                    Message {
                        id: 101,
                        body: "Rune desktop shell initialized.".into(),
                        timestamp: "17:20".into(),
                        outgoing: false,
                    },
                    Message {
                        id: 102,
                        body: "Next up: wire the WhatsApp multi-device protocol & SQLite store."
                            .into(),
                        timestamp: "17:21".into(),
                        outgoing: true,
                    },
                ],
            },
            Conversation {
                id: 2,
                name: "Desktop Integration".into(),
                initials: "DI".into(),
                unread: 2,
                messages: vec![
                    Message {
                        id: 201,
                        body: "Native D-Bus notifications via rune-notify are ready to hook up."
                            .into(),
                        timestamp: "17:18".into(),
                        outgoing: false,
                    },
                    Message {
                        id: 202,
                        body: "System tray + background keep-alive can run alongside the UI."
                            .into(),
                        timestamp: "17:19".into(),
                        outgoing: false,
                    },
                ],
            },
        ];

        Self {
            status: ConnectionStatus::Unlinked,
            conversations,
            active_chat_id: 1,
            force_light: false,
        }
    }
}

impl State {
    pub fn select_chat(&mut self, id: u64) {
        self.active_chat_id = id;
        if let Some(chat) = self.conversations.iter_mut().find(|c| c.id == id) {
            chat.unread = 0;
        }
    }

    pub fn active_chat(&self) -> Option<&Conversation> {
        self.conversations
            .iter()
            .find(|c| c.id == self.active_chat_id)
    }
}
