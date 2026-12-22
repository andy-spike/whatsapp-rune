use super::*;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ChannelJoinPhase {
    Input,
    Preview { preview: ChannelInvitePreview },
}

pub struct ChannelJoinDialogState {
    pub input: TextEdit,
    pub phase: ChannelJoinPhase,
}

pub struct ChannelFollowersDialogState {
    pub channel: ChatId,
    pub query: TextEdit,
}

pub struct ChannelAdminsDialogState {
    pub channel: ChatId,
    pub query: TextEdit,
}

pub struct ChannelTransferDialogState {
    pub channel: ChatId,
    pub user: UserId,
    pub user_name: String,
    pub expected_name: String,
    pub confirmation: TextEdit,
}

pub struct ChannelEditPostDialogState {
    pub channel: ChatId,
    pub server_id: u64,
    pub text: TextEdit,
}

pub struct ChannelMediaDialogState {
    pub channel: ChatId,
    pub path: Option<PathBuf>,
    pub caption: TextEdit,
}

#[derive(Default)]
pub enum ChannelEditorTarget {
    #[default]
    New,
    Existing(ChatId),
}

impl ChannelEditorTarget {
    pub fn is_existing(&self) -> bool {
        matches!(self, Self::Existing(_))
    }

    pub fn chat(&self) -> Option<&ChatId> {
        match self {
            Self::New => None,
            Self::Existing(chat) => Some(chat),
        }
    }
}

pub struct ChannelEditorDialogState {
    pub target: ChannelEditorTarget,
    pub name: TextEdit,
    pub description: TextEdit,
}

pub struct ChannelPollDialogState {
    pub question: TextEdit,
    pub options: Vec<TextEdit>,
    pub multiple: bool,
}

impl AppUiState {
    pub fn request_channels(&mut self) {
        let effect = self.channels.load.step(LoadEvent::Start);
        self.apply_effect(effect);
        self.dispatch(UiCommand::LoadChannels);
    }

    pub fn select_channel(&mut self, channel: ChatId) {
        self.channels.selected_channel.select(channel.clone());
        self.channels.channel_draft = TextEdit::default();
        let phase = self
            .channels
            .channel_feeds
            .get(&channel)
            .copied()
            .unwrap_or_default()
            .start_initial();
        self.channels.channel_feeds.insert(channel.clone(), phase);
        self.dispatch(UiCommand::LoadChannelPosts {
            channel: channel.clone(),
            before_server_id: None,
        });
        self.dispatch(UiCommand::SubscribeChannelLive { channel });
    }

    pub fn request_older_channel_posts(&mut self, channel: ChatId, before_server_id: u64) {
        let phase = self
            .channels
            .channel_feeds
            .get(&channel)
            .copied()
            .unwrap_or_default()
            .start_older();
        self.channels.channel_feeds.insert(channel.clone(), phase);
        self.dispatch(UiCommand::LoadChannelPosts {
            channel,
            before_server_id: Some(before_server_id),
        });
    }

    pub fn channel_is_loading_initial(&self, channel: &ChatId) -> bool {
        self.channels
            .channel_feeds
            .get(channel)
            .is_some_and(|phase| phase.is_loading_initial())
    }

    pub fn channel_is_loading_older(&self, channel: &ChatId) -> bool {
        self.channels
            .channel_feeds
            .get(channel)
            .is_some_and(|phase| phase.is_loading_older())
    }

    pub fn channel_oldest_server_id(&self, channel: &ChatId) -> Option<u64> {
        self.channels
            .channel_posts
            .get(channel)
            .and_then(|posts| posts.iter().map(|post| post.server_id).min())
    }

    pub fn selected_channel_summary(&self) -> Option<&ChannelSummary> {
        let id = self.channels.selected_channel.selected()?;
        self.channels.items.iter().find(|channel| &channel.id == id)
    }

    pub fn set_channel_muted_local(&mut self, channel: &ChatId, muted: bool) {
        if let Some(summary) = self
            .channels
            .items
            .iter_mut()
            .find(|summary| &summary.id == channel)
        {
            summary.muted = muted;
        }
    }

    pub fn toggle_channel_reaction(&mut self, channel: ChatId, server_id: u64, emoji: &str) {
        let mut outgoing = emoji.to_owned();
        if let Some(post) = self
            .channels
            .channel_posts
            .get_mut(&channel)
            .and_then(|posts| posts.iter_mut().find(|post| post.server_id == server_id))
        {
            let remove = post.my_reaction.as_deref() == Some(emoji);
            if let Some(previous) = post.my_reaction.clone() {
                let mut drop_entry = None;
                if let Some(entry) = post.reactions.iter_mut().find(|r| r.emoji == previous) {
                    entry.count = entry.count.saturating_sub(1);
                    if entry.count == 0 {
                        drop_entry = Some(previous);
                    }
                }
                if let Some(previous) = drop_entry {
                    post.reactions.retain(|reaction| reaction.emoji != previous);
                }
            }
            if remove {
                post.my_reaction = None;
                outgoing.clear();
            } else {
                if let Some(entry) = post.reactions.iter_mut().find(|r| r.emoji == emoji) {
                    entry.count = entry.count.saturating_add(1);
                } else {
                    post.reactions.push(ChannelReactionCount {
                        emoji: emoji.to_owned(),
                        count: 1,
                    });
                }
                post.my_reaction = Some(emoji.to_owned());
            }
        }
        self.dispatch(UiCommand::ReactToChannelPost {
            channel,
            server_id,
            emoji: outgoing,
        });
    }

    pub fn vote_channel_poll(
        &mut self,
        channel: ChatId,
        server_id: u64,
        option_names: Vec<String>,
    ) {
        if let Some(post) = self
            .channels
            .channel_posts
            .get_mut(&channel)
            .and_then(|posts| posts.iter_mut().find(|post| post.server_id == server_id))
            && let ChannelPostKind::Poll {
                options, my_votes, ..
            } = &mut post.kind
        {
            let previous = std::mem::take(my_votes);
            for option in options.iter_mut() {
                let was = previous.iter().any(|name| name == &option.name);
                let now = option_names.iter().any(|name| name == &option.name);
                if was && !now {
                    option.vote_count = option.vote_count.saturating_sub(1);
                } else if !was && now {
                    option.vote_count = option.vote_count.saturating_add(1);
                }
            }
            *my_votes = option_names.clone();
        }
        self.dispatch(UiCommand::VoteChannelPoll {
            channel,
            server_id,
            option_names,
        });
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ChannelFeedPhase {
    #[default]
    Unloaded,
    LoadingInitial,
    Loaded {
        has_more: bool,
    },
    LoadingOlder {
        has_more: bool,
    },
}

impl ChannelFeedPhase {
    pub fn is_loading_initial(self) -> bool {
        matches!(self, Self::LoadingInitial)
    }

    pub fn is_loading_older(self) -> bool {
        matches!(self, Self::LoadingOlder { .. })
    }

    pub fn was_loading(self) -> bool {
        matches!(self, Self::LoadingInitial | Self::LoadingOlder { .. })
    }

    pub fn has_more(self) -> Option<bool> {
        match self {
            Self::Loaded { has_more } | Self::LoadingOlder { has_more } => Some(has_more),
            _ => None,
        }
    }

    pub fn start_initial(self) -> Self {
        Self::LoadingInitial
    }

    pub fn start_older(self) -> Self {
        match self {
            Self::Loaded { has_more } | Self::LoadingOlder { has_more } => {
                Self::LoadingOlder { has_more }
            }
            _ => Self::LoadingOlder { has_more: false },
        }
    }

    pub fn finish(batch_full: bool) -> Self {
        Self::Loaded {
            has_more: batch_full,
        }
    }
}

pub struct ChannelsState {
    pub items: Vec<ChannelSummary>,
    pub load: LoadState,
    pub selected_channel: SelectedSlot<ChatId>,
    pub channel_posts: HashMap<ChatId, Vec<ChannelPost>>,
    pub channel_feeds: HashMap<ChatId, ChannelFeedPhase>,
    pub channel_draft: TextEdit,
    pub channel_join_dialog: DialogSlot<ChannelJoinDialogState>,
    pub channel_editor_dialog: DialogSlot<ChannelEditorDialogState>,
    pub channel_poll_dialog: DialogSlot<ChannelPollDialogState>,
    pub confirm_leave_channel: DialogSlot<ChatId>,
    pub confirm_delete_channel: DialogSlot<ChatId>,
    pub channel_info_dialog: DialogSlot<ChatId>,
    pub channel_followers_dialog: DialogSlot<ChannelFollowersDialogState>,
    pub channel_admins_dialog: DialogSlot<ChannelAdminsDialogState>,
    pub confirm_demote_admin: DialogSlot<(ChatId, UserId, String)>,
    pub channel_transfer_dialog: DialogSlot<ChannelTransferDialogState>,
    pub channel_edit_post_dialog: DialogSlot<ChannelEditPostDialogState>,
    pub channel_media_dialog: DialogSlot<ChannelMediaDialogState>,
    pub channel_followers: HashMap<ChatId, Vec<ChannelFollower>>,
    pub channel_followers_load: HashMap<ChatId, LoadState>,
    pub channel_admin_info: HashMap<ChatId, ChannelAdminInfo>,
    pub channel_admin_info_load: HashMap<ChatId, LoadState>,
}

impl Default for ChannelsState {
    fn default() -> Self {
        Self {
            items: Vec::new(),
            load: LoadState::Idle,
            selected_channel: SelectedSlot::default(),
            channel_posts: HashMap::new(),
            channel_feeds: HashMap::new(),
            channel_draft: TextEdit::default(),
            channel_join_dialog: DialogSlot::default(),
            channel_editor_dialog: DialogSlot::default(),
            channel_poll_dialog: DialogSlot::default(),
            confirm_leave_channel: DialogSlot::default(),
            confirm_delete_channel: DialogSlot::default(),
            channel_info_dialog: DialogSlot::default(),
            channel_followers_dialog: DialogSlot::default(),
            channel_admins_dialog: DialogSlot::default(),
            confirm_demote_admin: DialogSlot::default(),
            channel_transfer_dialog: DialogSlot::default(),
            channel_edit_post_dialog: DialogSlot::default(),
            channel_media_dialog: DialogSlot::default(),
            channel_followers: HashMap::new(),
            channel_followers_load: HashMap::new(),
            channel_admin_info: HashMap::new(),
            channel_admin_info_load: HashMap::new(),
        }
    }
}
