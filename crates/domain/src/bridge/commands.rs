use std::path::PathBuf;

use crate::domain::{
    AppSettings, ChatDraft, ChatFilter, ChatId, EventRsvpStatus, GroupParticipantAction, Mention,
    MessageCursor, MessageId, OutgoingMediaKind, PresenceState, PrivacyScope, PrivacySettingKind,
    SearchMediaFilter, UserId,
};

#[derive(Clone, Debug, PartialEq)]
pub enum UiCommand {
    Connect,
    RequestPairingCode {
        phone: String,
    },
    CancelPairingCode,
    Logout,
    Shutdown,

    LoadChats {
        filter: ChatFilter,
    },
    OpenChat {
        chat: ChatId,
    },
    LoadMessages {
        chat: ChatId,
        before: Option<MessageCursor>,
        limit: usize,
    },
    LoadMessagesAround {
        chat: ChatId,
        message_id: MessageId,
        limit: usize,
    },
    LoadMessageInfo {
        chat: ChatId,
        message_id: MessageId,
    },
    FetchRemoteHistory {
        chat: ChatId,
        oldest_id: MessageId,
        oldest_from_me: bool,
        oldest_timestamp: i64,
        count: u32,
    },
    Search {
        request_id: u64,
        query: String,
        chat: Option<ChatId>,
        filter: Option<SearchMediaFilter>,
        limit: usize,
    },
    JumpToDate {
        chat: ChatId,
        timestamp: i64,
    },
    LoadChatGallery {
        chat: ChatId,
        limit: usize,
    },
    LoadCommonGroups {
        user: UserId,
    },
    LoadBlocklist,
    SetBlocked {
        user: UserId,
        blocked: bool,
    },
    ReportSpam {
        chat: ChatId,
        message_id: Option<MessageId>,
        block_after: bool,
    },
    FetchSecurityCode {
        user: UserId,
    },
    LoadContacts,
    StartChatByPhone {
        phone: String,
    },
    SaveContact {
        user: UserId,
        full_name: String,
        first_name: String,
    },
    RemoveContact {
        user: UserId,
    },
    LoadStarredMessages {
        chat: Option<ChatId>,
        limit: usize,
    },
    LoadLabeledMessages {
        label_id: String,
        limit: usize,
    },
    LoadStickers,
    ImportSticker {
        path: PathBuf,
    },
    SetFavoriteSticker {
        chat: ChatId,
        message_id: MessageId,
        favorite: bool,
    },

    LoadStatuses,
    MarkStatusViewed {
        id: MessageId,
        author: UserId,
    },
    DownloadStatusMedia {
        id: MessageId,
    },
    SetStatusMuted {
        user: UserId,
        muted: bool,
    },
    ReactToStatus {
        id: MessageId,
        author: UserId,
        emoji: String,
    },
    ReplyToStatus {
        id: MessageId,
        author: UserId,
        text: String,
    },
    PostTextStatus {
        text: String,
        background_argb: u32,
        font: i32,
    },
    PostMediaStatus {
        path: PathBuf,
        caption: Option<String>,
    },
    DeleteOwnStatus {
        id: MessageId,
    },

    SendText {
        chat: ChatId,
        text: String,
        reply_to: Option<MessageId>,
        reply_chat: Option<ChatId>,
        mentions: Vec<Mention>,
    },
    SendMedia {
        chat: ChatId,
        path: PathBuf,
        kind: OutgoingMediaKind,
        caption: Option<String>,
        reply_to: Option<MessageId>,
        reply_chat: Option<ChatId>,
        view_once: bool,
        hd: bool,
        gif_playback: bool,
        video_note: bool,
    },
    ScheduleMessage {
        chat: ChatId,
        text: String,
        send_at: i64,
        reply_to: Option<MessageId>,
        reply_chat: Option<ChatId>,
        mentions: Vec<Mention>,
    },
    CancelScheduledMessage {
        chat: ChatId,
        id: MessageId,
    },
    LoadScheduledMessages,
    SendAlbum {
        chat: ChatId,
        items: Vec<crate::domain::AlbumItem>,
        reply_to: Option<MessageId>,
        reply_chat: Option<ChatId>,
    },
    SendVoiceNote {
        chat: ChatId,
        path: PathBuf,
        duration_secs: u32,
        waveform: Vec<u8>,
        reply_to: Option<MessageId>,
        reply_chat: Option<ChatId>,
    },
    CreatePoll {
        chat: ChatId,
        question: String,
        options: Vec<String>,
        selectable_count: u32,
        correct_option: Option<usize>,
    },
    VotePoll {
        chat: ChatId,
        message_id: MessageId,
        selected_options: Vec<String>,
    },
    CreateEvent {
        chat: ChatId,
        name: String,
        description: Option<String>,
        start_time: i64,
        end_time: Option<i64>,
        location_name: Option<String>,
        join_link: Option<String>,
    },
    RespondEvent {
        chat: ChatId,
        message_id: MessageId,
        status: EventRsvpStatus,
    },
    SendContactCard {
        chat: ChatId,
        display_name: String,
        phone: String,
    },
    SendLocation {
        chat: ChatId,
        latitude: f64,
        longitude: f64,
        name: Option<String>,
        address: Option<String>,
        reply_to: Option<MessageId>,
        reply_chat: Option<ChatId>,
    },
    SaveDraft {
        chat: ChatId,
        draft: Option<ChatDraft>,
    },
    JoinGroupInvite {
        chat: ChatId,
        message_id: MessageId,
        group_jid: String,
        invite_code: String,
        expiration: Option<i64>,
    },
    RetrySend {
        chat: ChatId,
        message_id: MessageId,
    },
    React {
        chat: ChatId,
        message_id: MessageId,
        emoji: String,
    },
    EditMessage {
        chat: ChatId,
        message_id: MessageId,
        text: String,
    },
    DeleteMessage {
        chat: ChatId,
        message_id: MessageId,
        for_everyone: bool,
    },
    ForwardMessages {
        from: ChatId,
        message_ids: Vec<MessageId>,
        to: Vec<ChatId>,
    },
    SetStarred {
        chat: ChatId,
        message_id: MessageId,
        starred: bool,
    },
    PinMessage {
        chat: ChatId,
        message_id: MessageId,
        duration_secs: u32,
    },
    UnpinMessage {
        chat: ChatId,
        message_id: MessageId,
    },
    SetDisappearingTimer {
        chat: ChatId,
        duration_secs: u32,
    },
    KeepMessage {
        chat: ChatId,
        message_id: MessageId,
        keep: bool,
    },
    MarkViewOnceOpened {
        chat: ChatId,
        message_id: MessageId,
    },

    MarkRead {
        chat: ChatId,
    },
    MarkUnread {
        chat: ChatId,
    },
    SetPinned {
        chat: ChatId,
        pinned: bool,
    },
    SetMuted {
        chat: ChatId,
        until: Option<i64>,
    },
    SetArchived {
        chat: ChatId,
        archived: bool,
    },
    SetFavorite {
        chat: ChatId,
        favorite: bool,
    },
    SetChatLocked {
        chat: ChatId,
        locked: bool,
    },
    LoadLabels,
    SaveLabel {
        id: Option<String>,
        name: String,
        color: i32,
    },
    DeleteLabel {
        id: String,
    },
    SetChatLabel {
        chat: ChatId,
        label_id: String,
        labeled: bool,
    },
    SetMessageLabel {
        chat: ChatId,
        message_id: MessageId,
        label_id: String,
        labeled: bool,
    },
    SetChatTheme {
        chat: ChatId,
        theme: Option<crate::domain::ChatTheme>,
    },
    DeleteChat {
        chat: ChatId,
    },
    ClearChat {
        chat: ChatId,
        delete_starred: bool,
    },

    SetTyping {
        chat: ChatId,
        state: PresenceState,
    },
    SetOnline(bool),

    DownloadMedia {
        chat: ChatId,
        message_id: MessageId,
    },
    MarkAudioPlayed {
        chat: ChatId,
        message_id: MessageId,
    },
    RetryPlaceholder {
        chat: ChatId,
        message_id: MessageId,
    },
    FetchGroupInfo {
        chat: ChatId,
    },
    CreateGroup {
        subject: String,
        participants: Vec<UserId>,
        avatar_path: Option<PathBuf>,
    },
    SetGroupSubject {
        chat: ChatId,
        subject: String,
    },
    SetGroupDescription {
        chat: ChatId,
        description: Option<String>,
    },
    SetGroupAvatar {
        chat: ChatId,
        path: Option<PathBuf>,
    },
    UpdateGroupParticipants {
        chat: ChatId,
        action: GroupParticipantAction,
        users: Vec<UserId>,
    },
    LeaveGroup {
        chat: ChatId,
    },
    FetchGroupInviteLink {
        chat: ChatId,
        reset: bool,
    },
    JoinGroupByLink {
        code_or_url: String,
    },
    SetGroupSettings {
        chat: ChatId,
        announce: Option<bool>,
        locked: Option<bool>,
        approval: Option<bool>,
        member_add_all: Option<bool>,
    },
    FetchGroupJoinRequests {
        chat: ChatId,
    },
    HandleGroupJoinRequest {
        chat: ChatId,
        user: UserId,
        approve: bool,
    },
    LoadCommunities,
    LoadCommunitySubgroups {
        community: ChatId,
    },
    CreateCommunity {
        name: String,
        description: Option<String>,
        create_general_chat: bool,
    },
    DeactivateCommunity {
        community: ChatId,
    },
    CreateCommunitySubgroup {
        community: ChatId,
        name: String,
        participants: Vec<UserId>,
    },
    LinkCommunitySubgroup {
        community: ChatId,
        subgroup: ChatId,
    },
    UnlinkCommunitySubgroup {
        community: ChatId,
        subgroup: ChatId,
    },
    JoinCommunitySubgroup {
        community: ChatId,
        subgroup: ChatId,
    },
    LoadMessageComments {
        chat: ChatId,
        parent_message_id: MessageId,
    },
    SendMessageComment {
        chat: ChatId,
        parent_message_id: MessageId,
        text: String,
    },
    FetchContactInfo {
        user: UserId,
    },
    FetchFullAvatar {
        chat: ChatId,
    },
    LoadOwnProfile,
    SetOwnPushName {
        name: String,
    },
    SetOwnTextStatus {
        text: String,
        emoji: Option<String>,
        duration_secs: Option<u64>,
    },
    ClearOwnTextStatus,
    SetOwnProfilePicture {
        path: PathBuf,
    },
    RemoveOwnProfilePicture,

    LoadSettings,
    UpdateSettings(AppSettings),
    LoadPrivacySettings,
    SetPrivacySetting {
        kind: PrivacySettingKind,
        scope: PrivacyScope,
    },
    SetDefaultDisappearingTimer {
        secs: u32,
    },
    SetKeepChatsArchived(bool),

    LoadChannels,
    LoadChannelPosts {
        channel: ChatId,
        before_server_id: Option<u64>,
    },
    SubscribeChannelLive {
        channel: ChatId,
    },
    JoinChannelByInvite {
        invite: String,
    },
    LeaveChannel {
        channel: ChatId,
    },
    SetChannelMuted {
        channel: ChatId,
        muted: bool,
    },
    ReactToChannelPost {
        channel: ChatId,
        server_id: u64,
        emoji: String,
    },
    VoteChannelPoll {
        channel: ChatId,
        server_id: u64,
        option_names: Vec<String>,
    },
    CreateChannel {
        name: String,
        description: Option<String>,
    },
    UpdateChannel {
        channel: ChatId,
        name: Option<String>,
        description: Option<String>,
    },
    DeleteChannel {
        channel: ChatId,
    },
    SendChannelText {
        channel: ChatId,
        text: String,
    },
    SendChannelPoll {
        channel: ChatId,
        question: String,
        options: Vec<String>,
        max_selections: u32,
    },
    RevokeChannelPost {
        channel: ChatId,
        server_id: u64,
    },

    LoadCallLogs,
    DeclineIncomingCall {
        call_id: String,
    },
    SilenceIncomingCall {
        call_id: String,
    },
    DeleteCallLog {
        call_id: String,
    },
    ClearCallLogs,
    StartVoiceCall {
        chat: ChatId,
    },
    AcceptCall {
        call_id: String,
    },
    HangUpCall,
    SetCallMuted(bool),
    SetCallSpeakerMuted(bool),
    CreateCallLink {
        is_video: bool,
    },
    JoinCallLink {
        url_or_token: String,
    },
}
