use super::*;

pub struct CreateCommunityDialogState {
    pub name: TextEdit,
    pub description: TextEdit,
    pub create_general_chat: bool,
}

pub struct CreateSubgroupDialogState {
    pub community: ChatId,
    pub name: TextEdit,
    pub query: TextEdit,
    pub selected: HashSet<UserId>,
    pub hidden: bool,
}

pub struct LinkSubgroupDialogState {
    pub community: ChatId,
    pub hidden: bool,
}

pub struct CommunityMembersDialogState {
    pub community: ChatId,
    pub query: TextEdit,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CommentsPhase {
    #[default]
    Loading,
    Loaded,
}

impl CommentsPhase {
    pub fn is_loading(self) -> bool {
        matches!(self, Self::Loading)
    }
}

pub struct CommentsDialogState {
    pub chat: ChatId,
    pub parent_message_id: MessageId,
    pub parent_preview: String,
    pub comments: Vec<CommentItem>,
    pub input: TextEdit,
    pub phase: CommentsPhase,
}

impl CommentsDialogState {
    pub fn is_loading(&self) -> bool {
        self.phase.is_loading()
    }
}

impl AppUiState {
    pub fn is_community_locked_hidden(&self, community: &CommunitySummary) -> bool {
        self.is_chat_locked_hidden(&community.id)
            || community
                .announcement_chat_id
                .as_ref()
                .is_some_and(|chat| self.is_chat_locked_hidden(chat))
    }

    pub fn is_community_id_locked_hidden(&self, community: &ChatId) -> bool {
        if self.is_chat_locked_hidden(community) {
            return true;
        }
        self.communities
            .items
            .iter()
            .find(|summary| &summary.id == community)
            .is_some_and(|summary| self.is_community_locked_hidden(summary))
    }

    pub fn selected_community(&self) -> Option<&CommunitySummary> {
        let selected = self.communities.selected_community.as_ref()?;
        self.communities
            .items
            .iter()
            .find(|summary| &summary.id == selected)
            .filter(|summary| !self.is_community_locked_hidden(summary))
    }

    pub fn select_community(&mut self, community: ChatId) {
        if self.is_community_id_locked_hidden(&community) {
            return;
        }
        self.communities
            .selected_community
            .select(community.clone());
        self.dispatch(UiCommand::LoadCommunitySubgroups { community });
    }

    pub fn open_community_chat(&mut self, chat: ChatId) {
        if self.is_chat_locked_hidden(&chat) {
            return;
        }
        self.chat_list.nav_section = NavSection::Chats;
        self.select_chat(chat);
    }

    pub fn open_create_community(&mut self) {
        let mut name = TextEdit::default();
        name.focused = true;
        self.communities
            .create_community_dialog
            .open(CreateCommunityDialogState {
                name,
                description: TextEdit::default(),
                create_general_chat: true,
            });
    }

    pub fn close_create_community(&mut self) {
        self.communities.create_community_dialog.close();
    }

    pub fn submit_create_community(&mut self) {
        let Some(dialog) = self.communities.create_community_dialog.as_ref() else {
            return;
        };
        let name = dialog.name.text.trim().to_owned();
        if name.is_empty() {
            self.push_toast("Enter a community name", true);
            return;
        }
        let description = {
            let trimmed = dialog.description.text.trim().to_owned();
            (!trimmed.is_empty()).then_some(trimmed)
        };
        let create_general_chat = dialog.create_general_chat;
        self.communities.create_community_dialog.close();
        self.dispatch(UiCommand::CreateCommunity {
            name,
            description,
            create_general_chat,
        });
    }

    pub fn request_deactivate_community(&mut self, community: ChatId) {
        if self.is_community_id_locked_hidden(&community) {
            return;
        }
        self.communities
            .confirm_deactivate_community
            .open(community);
    }

    pub fn cancel_deactivate_community(&mut self) {
        self.communities.confirm_deactivate_community.close();
    }

    pub fn confirm_deactivate_community(&mut self) {
        let Some(community) = self.communities.confirm_deactivate_community.take() else {
            return;
        };
        if self.is_community_id_locked_hidden(&community) {
            return;
        }
        if self.communities.selected_community.is_selected(&community) {
            self.communities.selected_community.clear();
        }
        self.communities.community_subgroups.remove(&community);
        self.dispatch(UiCommand::DeactivateCommunity { community });
    }

    pub fn open_create_subgroup(&mut self, community: ChatId) {
        if self.is_community_id_locked_hidden(&community) {
            return;
        }
        let mut name = TextEdit::default();
        name.focused = true;
        self.communities
            .create_subgroup_dialog
            .open(CreateSubgroupDialogState {
                community,
                name,
                query: TextEdit::default(),
                selected: HashSet::new(),
                hidden: false,
            });
        self.dispatch(UiCommand::LoadContacts);
    }

    pub fn close_create_subgroup(&mut self) {
        self.communities.create_subgroup_dialog.close();
    }

    pub fn submit_create_subgroup(&mut self) {
        let Some(community) = self
            .communities
            .create_subgroup_dialog
            .as_ref()
            .map(|dialog| dialog.community.clone())
        else {
            return;
        };
        if self.is_community_id_locked_hidden(&community) {
            self.communities.create_subgroup_dialog.close();
            return;
        }
        let Some(dialog) = self.communities.create_subgroup_dialog.as_ref() else {
            return;
        };
        let name = dialog.name.text.trim().to_owned();
        if name.is_empty() {
            self.push_toast("Enter a group name", true);
            return;
        }
        let hidden = dialog.hidden;
        let mut participants: Vec<UserId> = self
            .contacts
            .contact_directory
            .iter()
            .filter(|contact| dialog.selected.contains(&contact.id))
            .map(|contact| contact.id.clone())
            .collect();
        let mut rest: Vec<UserId> = dialog
            .selected
            .iter()
            .filter(|id| !participants.contains(id))
            .cloned()
            .collect();
        rest.sort_by(|a, b| a.as_str().cmp(b.as_str()));
        participants.extend(rest);
        self.communities.create_subgroup_dialog.close();
        self.dispatch(UiCommand::CreateCommunitySubgroup {
            community,
            name,
            participants,
            hidden,
        });
    }

    pub fn open_link_subgroup(&mut self, community: ChatId) {
        if self.is_community_id_locked_hidden(&community) {
            return;
        }
        self.communities
            .link_subgroup_dialog
            .open(LinkSubgroupDialogState {
                community,
                hidden: false,
            });
    }

    pub fn close_link_subgroup(&mut self) {
        self.communities.link_subgroup_dialog.close();
    }

    pub fn link_subgroup(&mut self, community: ChatId, subgroup: ChatId) {
        if self.is_community_id_locked_hidden(&community) || self.is_chat_locked_hidden(&subgroup) {
            self.communities.link_subgroup_dialog.close();
            return;
        }
        let hidden = self
            .communities
            .link_subgroup_dialog
            .as_ref()
            .is_some_and(|dialog| dialog.hidden);
        self.communities.link_subgroup_dialog.close();
        self.dispatch(UiCommand::LinkCommunitySubgroup {
            community,
            subgroup,
            hidden,
        });
    }

    pub fn open_community_members(&mut self, community: ChatId) {
        if self.is_community_id_locked_hidden(&community) {
            return;
        }
        let mut query = TextEdit::default();
        query.focused = true;
        self.communities
            .members_dialog
            .open(CommunityMembersDialogState { community: community.clone(), query });
        self.communities
            .community_members_load
            .insert(community.clone(), LoadState::Loading);
        self.dispatch(UiCommand::LoadCommunityMembers { community });
    }

    pub fn close_community_members(&mut self) {
        self.communities.members_dialog.close();
    }

    pub fn request_remove_community_member(
        &mut self,
        community: ChatId,
        user: UserId,
        name: String,
    ) {
        if self.is_community_id_locked_hidden(&community) {
            return;
        }
        self.communities
            .confirm_remove_member
            .open((community, user, name));
    }

    pub fn cancel_remove_community_member(&mut self) {
        self.communities.confirm_remove_member.close();
    }

    pub fn confirm_remove_community_member(&mut self) {
        let Some((community, user, _)) = self.communities.confirm_remove_member.as_ref().cloned()
        else {
            return;
        };
        if self.is_community_id_locked_hidden(&community) {
            self.communities.confirm_remove_member.close();
            return;
        }
        if !self.begin_destructive(DestructiveAction::RemoveCommunityMember(
            community.clone(),
            user.clone(),
        )) {
            return;
        }
        self.dispatch(UiCommand::RemoveCommunityMember { community, user });
    }

    pub fn unlink_subgroup(&mut self, community: ChatId, subgroup: ChatId) {
        if self.is_community_id_locked_hidden(&community) || self.is_chat_locked_hidden(&subgroup) {
            return;
        }
        self.dispatch(UiCommand::UnlinkCommunitySubgroup {
            community,
            subgroup,
        });
    }

    pub fn join_subgroup(&mut self, community: ChatId, subgroup: ChatId) {
        if self.is_community_id_locked_hidden(&community) || self.is_chat_locked_hidden(&subgroup) {
            return;
        }
        self.dispatch(UiCommand::JoinCommunitySubgroup {
            community,
            subgroup,
        });
    }

    pub fn open_comments(&mut self, chat: ChatId, parent_message_id: MessageId) {
        if self.is_chat_locked_hidden(&chat) {
            return;
        }
        let parent_preview = self
            .message(&chat, &parent_message_id)
            .map(|message| message.kind.preview())
            .unwrap_or_default();
        let mut input = TextEdit::default();
        input.focused = true;
        self.communities.comments_dialog.open(CommentsDialogState {
            chat: chat.clone(),
            parent_message_id: parent_message_id.clone(),
            parent_preview,
            comments: Vec::new(),
            input,
            phase: CommentsPhase::Loading,
        });
        self.dispatch(UiCommand::LoadMessageComments {
            chat,
            parent_message_id,
        });
    }

    pub fn close_comments_dialog(&mut self) {
        self.communities.comments_dialog.close();
    }

    pub fn submit_comment_dialog(&mut self) {
        let Some(chat) = self
            .communities
            .comments_dialog
            .as_ref()
            .map(|dialog| dialog.chat.clone())
        else {
            return;
        };
        if self.is_chat_locked_hidden(&chat) {
            self.communities.comments_dialog.close();
            return;
        }
        let Some(dialog) = self.communities.comments_dialog.as_mut() else {
            return;
        };
        let text = dialog.input.text.trim().to_owned();
        if text.is_empty() {
            return;
        }
        let parent_message_id = dialog.parent_message_id.clone();
        dialog.input = TextEdit::default();
        dialog.input.focused = true;
        self.dispatch(UiCommand::SendMessageComment {
            chat,
            parent_message_id,
            text,
        });
    }

    pub fn comment_count(&self, chat: &ChatId, message_id: &MessageId) -> usize {
        if self.is_chat_locked_hidden(chat) {
            return 0;
        }
        self.communities
            .comment_counts
            .get(&(chat.clone(), message_id.clone()))
            .copied()
            .unwrap_or(0)
    }
}

pub struct CommunitiesState {
    pub items: Vec<CommunitySummary>,
    pub load: LoadState,
    pub selected_community: SelectedSlot<ChatId>,
    pub community_subgroups: HashMap<ChatId, Vec<CommunitySubgroup>>,
    pub create_community_dialog: DialogSlot<CreateCommunityDialogState>,
    pub confirm_deactivate_community: DialogSlot<ChatId>,
    pub create_subgroup_dialog: DialogSlot<CreateSubgroupDialogState>,
    pub link_subgroup_dialog: DialogSlot<LinkSubgroupDialogState>,
    pub members_dialog: DialogSlot<CommunityMembersDialogState>,
    pub confirm_remove_member: DialogSlot<(ChatId, UserId, String)>,
    pub community_members: HashMap<ChatId, Vec<GroupParticipant>>,
    pub community_members_load: HashMap<ChatId, LoadState>,
    pub comments_dialog: DialogSlot<CommentsDialogState>,
    pub comment_counts: HashMap<(ChatId, MessageId), usize>,
}

impl Default for CommunitiesState {
    fn default() -> Self {
        Self {
            items: Vec::new(),
            load: LoadState::Idle,
            selected_community: SelectedSlot::default(),
            community_subgroups: HashMap::new(),
            create_community_dialog: DialogSlot::default(),
            confirm_deactivate_community: DialogSlot::default(),
            create_subgroup_dialog: DialogSlot::default(),
            link_subgroup_dialog: DialogSlot::default(),
            members_dialog: DialogSlot::default(),
            confirm_remove_member: DialogSlot::default(),
            community_members: HashMap::new(),
            community_members_load: HashMap::new(),
            comments_dialog: DialogSlot::default(),
            comment_counts: HashMap::new(),
        }
    }
}
