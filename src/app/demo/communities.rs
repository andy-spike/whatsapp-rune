use super::*;

pub fn communities(s: &mut AppUiState) {
    chat_dark(s);
    s.session.own_user_id = Some(UserId::new(ME));
    s.chat_list.nav_section = NavSection::Communities;
    s.communities.load = LoadState::Loaded;
    s.communities.items = vec![CommunitySummary {
        id: ChatId::new(COMMUNITY),
        subject: "Design Community".into(),
        description: Some("Crits, announcements and events for the design team.".into()),
        avatar_path: None,
        announcement_chat_id: Some(ChatId::new(ANNOUNCEMENT)),
        is_admin: true,
        subgroups: vec![
            CommunitySubgroup {
                id: ChatId::new(ANNOUNCEMENT),
                subject: "Announcements".into(),
                description: Some("Community news".into()),
                is_announcement: true,
                is_general: false,
                is_member: true,
                participant_count: Some(128),
                is_hidden: false,
            },
            CommunitySubgroup {
                id: ChatId::new(COMMUNITY_GENERAL),
                subject: "General".into(),
                description: None,
                is_announcement: false,
                is_general: true,
                is_member: true,
                participant_count: Some(96),
                is_hidden: false,
            },
            CommunitySubgroup {
                id: ChatId::new(COMMUNITY_GUILD),
                subject: "Portfolio reviews".into(),
                description: None,
                is_announcement: false,
                is_general: false,
                is_member: true,
                participant_count: Some(42),
                is_hidden: false,
            },
            CommunitySubgroup {
                id: ChatId::new(COMMUNITY_EVENTS),
                subject: "Meetups".into(),
                description: None,
                is_announcement: false,
                is_general: false,
                is_member: false,
                participant_count: Some(64),
                is_hidden: true,
            },
        ],
    }];
    s.communities
        .selected_community
        .select(ChatId::new(COMMUNITY));
    s.communities.community_subgroups.insert(
        ChatId::new(COMMUNITY),
        s.communities.items[0].subgroups.clone(),
    );
    s.groups.group_info.insert(
        ChatId::new(ANNOUNCEMENT),
        GroupInfo {
            id: ChatId::new(ANNOUNCEMENT),
            subject: "Announcements".into(),
            description: Some("Community news".into()),
            owner: Some(UserId::new(ME)),
            created_at: Some(now_ts() - 90 * 86_400),
            participants: vec![participant(ME, "You", true)],
            admins_only: true,
            ephemeral_expiration: 0,
            locked: false,
            membership_approval: false,
            member_add_mode_all: false,
            invite_link: None,
            is_community: false,
            is_announcement_group: true,
            linked_parent_id: Some(ChatId::new(COMMUNITY)),
            member_link_mode_all: false,
            member_share_history_all: false,
            allow_admin_reports: false,
            limit_sharing: false,
            has_group_history: false,
            participant_label_enabled: false,
            join_request_pending: false,
        },
    );
    s.chat_list.chats.push(chat(
        ANNOUNCEMENT,
        ChatKind::Group,
        "Announcements",
        "Welcome to the Design Community",
        15 * 60,
    ));
    s.chat_list.chats.push(chat(
        COMMUNITY_GENERAL,
        ChatKind::Group,
        "General",
        "Morning everyone!",
        3 * 3_600,
    ));
    s.chat_list.chats.push(chat(
        COMMUNITY_GUILD,
        ChatKind::Group,
        "Portfolio reviews",
        "Sharing my case study",
        2 * 86_400,
    ));
    s.sort_chats();
}

pub fn comments(s: &mut AppUiState) {
    communities(s);
    let chat_id = ChatId::new(ANNOUNCEMENT);
    let post = MessageItem {
        id: MessageId::new("post-1"),
        chat_id: chat_id.clone(),
        sender_id: UserId::new(ME),
        sender_name: "You".into(),
        outgoing: true,
        timestamp: now_ts() - 600,
        seq: 0,
        kind: text("Welcome to the community! Share your work in the groups below."),
        reply_to: None,
        reactions: Vec::new(),
        receipt: ReceiptState::Read,
        edited: false,
        deleted: false,
        starred: false,
        forwarded: false,
        mentions: Vec::new(),
        view_once: false,
        view_once_opened: false,
        kept: false,
        ephemeral_expiration: 0,
        ephemeral_start: 0,
        link_preview: None,
        label_ids: Vec::new(),
    };
    s.chat.messages.insert(chat_id.clone(), vec![post]);
    s.chat.has_more.insert(chat_id.clone(), false);
    s.chat_list.nav_section = NavSection::Chats;
    let _ = s
        .chat
        .active_chat
        .step(ActiveChatEvent::Open(chat_id.clone()));
    s.communities
        .comment_counts
        .insert((chat_id.clone(), MessageId::new("post-1")), 2);
    s.open_comments(chat_id.clone(), MessageId::new("post-1"));
    if let Some(dialog) = s.communities.comments_dialog.as_mut() {
        dialog.phase = CommentsPhase::Loaded;
        dialog.comments = vec![
            CommentItem {
                id: MessageId::new("comment-1"),
                chat_id: chat_id.clone(),
                parent_message_id: MessageId::new("post-1"),
                sender_id: UserId::new(ADA),
                sender_name: "Ada".into(),
                outgoing: false,
                timestamp: now_ts() - 500,
                text: "So glad to be here!".into(),
                ephemeral_expiration: 0,
                ephemeral_start: 0,
            },
            CommentItem {
                id: MessageId::new("comment-2"),
                chat_id: chat_id.clone(),
                parent_message_id: MessageId::new("post-1"),
                sender_id: UserId::new(BOB),
                sender_name: "Bob".into(),
                outgoing: false,
                timestamp: now_ts() - 320,
                text: "I'll post my portfolio in the reviews group.".into(),
                ephemeral_expiration: 0,
                ephemeral_start: 0,
            },
        ];
    }
}
