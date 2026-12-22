#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum NavSection {
    #[default]
    Chats,
    Calls,
    Status,
    Channels,
    Communities,
    Media,
}

impl NavSection {
    pub fn label(self) -> &'static str {
        match self {
            Self::Chats => "Chats",
            Self::Calls => "Calls",
            Self::Status => "Status",
            Self::Channels => "Channels",
            Self::Communities => "Communities",
            Self::Media => "Media",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            Self::Chats => "All of your conversations",
            Self::Calls => {
                "Recent voice and video calls will appear here once calls are available."
            }
            Self::Status => {
                "Share updates that disappear after 24 hours. Status updates will appear here."
            }
            Self::Channels => {
                "Follow channels for updates from people and organizations you care about."
            }
            Self::Communities => "Stay connected with communities and their announcement groups.",
            Self::Media => {
                "Photos, videos, documents and links shared across all of your chats."
            }
        }
    }
}
