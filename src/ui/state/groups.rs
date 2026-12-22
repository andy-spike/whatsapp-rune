use super::*;

pub struct CreateGroupDialogState {
    pub name: TextEdit,
    pub query: TextEdit,
    pub avatar_path: Option<PathBuf>,
    pub selected: HashSet<UserId>,
}

pub enum JoinGroupPhase {
    Input,
    Preview { preview: GroupInvitePreview },
    Pending { chat: ChatId, name: String },
}

pub struct JoinGroupDialogState {
    pub input: TextEdit,
    pub phase: JoinGroupPhase,
}

pub struct AddParticipantsDialogState {
    pub chat: ChatId,
    pub query: TextEdit,
    pub selected: HashSet<UserId>,
    pub share_history: bool,
}

pub struct MemberLabelDialogState {
    pub chat: ChatId,
    pub input: TextEdit,
}

impl AppUiState {
    pub fn is_group_chat(&self, chat: &ChatId) -> bool {
        self.chat_list
            .chats
            .iter()
            .find(|summary| &summary.id == chat)
            .map_or_else(
                || chat.as_str().ends_with("@g.us"),
                |summary| summary.kind == crate::domain::ChatKind::Group,
            )
    }

    pub fn is_own_user_group_admin(&self, chat: &ChatId) -> bool {
        let Some(own) = self.session.own_user_id.as_ref() else {
            return false;
        };
        self.groups.group_info.get(chat).is_some_and(|group| {
            group.participants.iter().any(|participant| {
                &participant.id == own && (participant.is_admin || participant.is_super_admin)
            })
        })
    }

    pub fn is_announcement_chat(&self, chat: &ChatId) -> bool {
        self.groups
            .group_info
            .get(chat)
            .is_some_and(|group| group.is_announcement_group)
            || self
                .communities
                .items
                .iter()
                .any(|community| community.announcement_chat_id.as_ref() == Some(chat))
    }
}

pub struct GroupsState {
    pub create_group_dialog: DialogSlot<CreateGroupDialogState>,
    pub join_group_dialog: DialogSlot<JoinGroupDialogState>,
    pub group_info: HashMap<ChatId, GroupInfo>,
    pub group_invite_links: HashMap<ChatId, String>,
    pub group_join_requests: HashMap<ChatId, Vec<GroupJoinRequest>>,
    pub group_join_requests_loaded: HashSet<ChatId>,
    pub reported_messages: HashMap<ChatId, Vec<ReportedGroupMessageEntry>>,
    pub reported_messages_loaded: HashSet<ChatId>,
    pub member_label_dialog: DialogSlot<MemberLabelDialogState>,
    pub group_subject_editing: EditPhase,
    pub group_subject_input: TextEdit,
    pub group_description_editing: EditPhase,
    pub group_description_input: TextEdit,
    pub add_participants_dialog: DialogSlot<AddParticipantsDialogState>,
    pub participant_menu: DialogSlot<(ChatId, UserId)>,
    pub confirm_remove_participant: DialogSlot<(ChatId, UserId, String)>,
    pub confirm_leave_group: DialogSlot<ChatId>,
}

impl Default for GroupsState {
    fn default() -> Self {
        Self {
            create_group_dialog: DialogSlot::default(),
            join_group_dialog: DialogSlot::default(),
            group_info: HashMap::new(),
            group_invite_links: HashMap::new(),
            group_join_requests: HashMap::new(),
            group_join_requests_loaded: HashSet::new(),
            reported_messages: HashMap::new(),
            reported_messages_loaded: HashSet::new(),
            member_label_dialog: DialogSlot::default(),
            group_subject_editing: EditPhase::Viewing,
            group_subject_input: TextEdit::default(),
            group_description_editing: EditPhase::Viewing,
            group_description_input: TextEdit::default(),
            add_participants_dialog: DialogSlot::default(),
            participant_menu: DialogSlot::default(),
            confirm_remove_participant: DialogSlot::default(),
            confirm_leave_group: DialogSlot::default(),
        }
    }
}
