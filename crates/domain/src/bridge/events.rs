use crate::domain::{
    AccountNotices, AccountSwitchPrompt, ActiveCallState, AppSettings, AuthPrompt,
    BusinessProfile, CallCamera, CallLinkPreviewInfo, CallRecord, ChannelAdminInfo,
    ChannelFollower, ChannelInvitePreview, ChannelPost, ChannelSummary, ChatFilter, ChatId,
    ChatLabel, ChatSummary, ChatThemeEntry, CommentItem, CommunitySubgroup, CommunitySummary,
    ConnectionState, ContactInfo, DatabaseHealth, DraftEntry, ExportOutcome, GroupInfo,
    GroupInvitePreview, GroupJoinRequest, GroupParticipant, IncomingCallAlert, MediaMeta,
    MessageCursor, MessageId, MessageItem, MessageReceiptEntry, NotificationPayload, OrderDetails,
    OwnProfile, PresenceState, PrivacySettings, QuickReply, ReceiptState,
    ReportedGroupMessageEntry, ScheduledMessageItem, ScheduledSendOutcome, SearchHit,
    StatusAudienceSync, StatusAuthorGroup, StatusViewerEntry, StickerEntry, UserId,
    UsernameLookupOutcome,
};

#[derive(Clone, Debug, PartialEq)]
#[allow(clippy::large_enum_variant)]
pub enum BackendEvent {
    ConnectionChanged(ConnectionState),
    Auth(AuthPrompt),
    OwnUserLoaded(UserId),
    OwnProfileLoaded(OwnProfile),
    LoggedOut,
    LogoutFailed {
        message: String,
    },

    ChatsLoaded {
        filter: ChatFilter,
        chats: Vec<ChatSummary>,
    },
    ChatUpserted(ChatSummary),
    ChatMerged {
        from: ChatId,
        into: ChatSummary,
    },
    ChatRemoved(ChatId),
    ChatStarted(ChatId),

    MessagesLoaded {
        chat: ChatId,
        before: Option<MessageCursor>,
        messages: Vec<MessageItem>,
        has_more: bool,
    },
    MessagesAroundLoaded {
        chat: ChatId,
        anchor: MessageId,
        messages: Vec<MessageItem>,
    },
    RemoteHistoryFetched {
        chat: ChatId,
        added: usize,
        exhausted: bool,
    },
    MessageInfoLoaded {
        chat: ChatId,
        message_id: MessageId,
        receipts: Vec<MessageReceiptEntry>,
    },
    MessageUpserted(MessageItem),
    MessageRemoved {
        chat: ChatId,
        message_id: MessageId,
    },
    ReceiptChanged {
        chat: ChatId,
        message_ids: Vec<MessageId>,
        receipt: ReceiptState,
    },
    MediaUpdated {
        chat: ChatId,
        message_id: MessageId,
        media: MediaMeta,
    },

    SearchResults {
        request_id: u64,
        hits: Vec<SearchHit>,
    },
    ChatGalleryLoaded {
        chat: ChatId,
        messages: Vec<MessageItem>,
    },
    GlobalMediaLoaded {
        filter: crate::domain::MediaViewFilter,
        sort: crate::domain::MediaViewSort,
        before: Option<crate::domain::MediaViewCursor>,
        messages: Vec<MessageItem>,
        has_more: bool,
    },
    ExportProgress {
        export_id: u64,
        chat: ChatId,
        done: u64,
        total: u64,
    },
    ExportFinished {
        export_id: u64,
        chat: ChatId,
        outcome: ExportOutcome,
    },
    StorageOverviewLoaded(crate::domain::StorageOverview),
    StorageChatFilesLoaded(crate::domain::StorageChatFiles),
    StorageMediaDeleted {
        chat: Option<ChatId>,
        deleted: u32,
        freed_bytes: u64,
        skipped: u32,
    },
    CommonGroupsLoaded {
        user: UserId,
        groups: Vec<GroupInfo>,
    },
    BlocklistLoaded(Vec<UserId>),
    SecurityCodeLoaded {
        user: UserId,
        digits: String,
        qr_data: Option<String>,
    },
    StarredMessagesLoaded {
        chat: Option<ChatId>,
        messages: Vec<MessageItem>,
    },
    LabeledMessagesLoaded {
        label_id: String,
        messages: Vec<MessageItem>,
    },
    StickersLoaded(Vec<StickerEntry>),
    StatusesLoaded(Vec<StatusAuthorGroup>),
    ArchivedStatusesLoaded(Vec<crate::domain::ArchivedStatus>),
    StatusViewersLoaded {
        status_id: MessageId,
        viewers: Vec<StatusViewerEntry>,
    },
    StatusAudienceLoaded(StatusAudienceSync),
    LabelsLoaded(Vec<ChatLabel>),
    QuickRepliesLoaded(Vec<QuickReply>),
    DraftsLoaded(Vec<DraftEntry>),
    ChatThemesLoaded(Vec<ChatThemeEntry>),
    ChatThemeUpdated {
        chat: ChatId,
        theme: Option<crate::domain::ChatTheme>,
    },
    ScheduledMessagesLoaded(Vec<ScheduledMessageItem>),
    ScheduleSendResult {
        chat: ChatId,
        outcome: ScheduledSendOutcome,
    },
    BusinessProfileLoaded {
        user: UserId,
        profile: Option<BusinessProfile>,
    },
    OrderDetailsLoaded {
        chat: ChatId,
        message_id: MessageId,
        result: Result<OrderDetails, String>,
    },
    ContactsLoaded(Vec<ContactInfo>),
    UsernameLookupFinished {
        username: String,
        outcome: UsernameLookupOutcome,
    },
    PresenceChanged {
        chat: ChatId,
        user: UserId,
        name: Option<String>,
        state: PresenceState,
    },
    ContactInfoLoaded(ContactInfo),
    GroupInfoLoaded(GroupInfo),
    GroupInviteLinkLoaded {
        chat: ChatId,
        link: String,
    },
    GroupJoinRequestsLoaded {
        chat: ChatId,
        requests: Vec<GroupJoinRequest>,
    },
    GroupInvitePreviewLoaded(GroupInvitePreview),
    GroupJoinRequestPending {
        chat: ChatId,
    },
    GroupJoinRequestCancelled {
        chat: ChatId,
    },
    GroupReportedMessagesLoaded {
        chat: ChatId,
        reports: Vec<ReportedGroupMessageEntry>,
    },
    CommunitiesLoaded(Vec<CommunitySummary>),
    CommunitySubgroupsLoaded {
        community: ChatId,
        subgroups: Vec<CommunitySubgroup>,
    },
    CommunityMembersLoaded {
        community: ChatId,
        members: Vec<GroupParticipant>,
    },
    MessageCommentsLoaded {
        chat: ChatId,
        parent_message_id: MessageId,
        comments: Vec<CommentItem>,
    },
    CommentCountsUpdated {
        chat: ChatId,
        counts: Vec<(MessageId, usize)>,
    },
    SettingsLoaded(AppSettings),
    SettingsLoadFailed {
        message: String,
    },
    PrivacySettingsLoaded(PrivacySettings),
    AccountNoticesLoaded(AccountNotices),
    DatabaseHealthLoaded(DatabaseHealth),
    AccountSwitchConfirmRequired(AccountSwitchPrompt),
    ReachoutTimelockUpdated {
        active: bool,
        detail: Option<String>,
    },
    ChannelsLoaded(Vec<ChannelSummary>),
    ChannelPostsLoaded {
        channel: ChatId,
        posts: Vec<ChannelPost>,
        append_older: bool,
    },
    ChannelInvitePreviewLoaded(ChannelInvitePreview),
    ChannelFollowersLoaded {
        channel: ChatId,
        followers: Vec<ChannelFollower>,
    },
    ChannelAdminInfoLoaded {
        channel: ChatId,
        info: ChannelAdminInfo,
    },
    ChannelLiveUpdated {
        channel: ChatId,
        posts: Vec<ChannelPost>,
    },
    CallLogsLoaded(Vec<CallRecord>),
    IncomingCallRinging(IncomingCallAlert),
    IncomingCallEnded {
        call_id: String,
        reason: String,
    },
    ActiveCallUpdated(Option<ActiveCallState>),
    CallReaction {
        call_id: String,
        participant: UserId,
        name: String,
        emoji: Option<String>,
    },
    CallCamerasLoaded(Vec<CallCamera>),
    CallLinkCreated {
        url: String,
        is_video: bool,
    },
    CallLinkPreviewFinished {
        preview: Option<CallLinkPreviewInfo>,
    },
    UpdateAvailable {
        version: String,
    },
    Notify(NotificationPayload),
    Toast {
        message: String,
        is_error: bool,
    },

    Error {
        chat: Option<ChatId>,
        message: String,
    },
}
