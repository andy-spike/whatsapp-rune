mod app_lock;
mod audio;
mod call;
mod calls;
mod calls_favorites;
mod channels;
mod chat_list;
mod chat_view;
mod chat_view_requests;
mod communities;
mod composer;
mod composer_actions;
mod composer_phases;
mod contacts;
mod core;
mod dialogs;
mod drafts;
mod events;
mod gallery;
mod groups;
mod helpers;
mod interactive;
mod labels;
mod machine;
mod media;
mod media_ops;
mod messages;
mod notices;
mod pending_actions;
mod privacy_exceptions;
mod profile;
mod quick_replies;
mod runtime;
mod search;
mod selection;
mod session;
mod settings;
mod starred;
mod status;
mod toasts;
mod typing;
mod updates;
mod video;

use std::cell::RefCell;
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, TryRecvError};

use rune::{Image, ImageCache, ImageId, Live, PointerPress, TextEdit, Tx, WakeKey, Waker};

use crate::bridge::{AppBridge, BackendEvent, OutgoingMediaKind, UiCommand};
use crate::domain::{
    AccountNotices, AccountSwitchPrompt, ActiveCallState, AppSettings, ArchivedStatus, AuthPrompt,
    CHANNEL_PAGE_SIZE, CallCamera, CallLinkPreviewInfo, CallOutcome, CallRecord, ChannelAdminInfo,
    ChannelFollower, ChannelInvitePreview,
    ChannelPost, ChannelPostKind, ChannelReactionCount, ChannelSummary, ChatFilter, ChatId,
    ChatDraft, ChatLabel, ChatSummary, ChatTheme, CommentItem, CommunitySubgroup, CommunitySummary,
    ConnectionState, ContactInfo, Coordinates, DatabaseBackupInfo, DatabaseHealth, DraftEntry,
    DraftMention, ExportOutcome, GroupInfo,
    GroupInvitePreview, GroupJoinRequest, GroupParticipant, IncomingCallAlert, LocationParseError,
    MediaMeta, MediaStatus, MediaViewCursor, MediaViewFilter, MediaViewSort, Mention,
    parse_location_input, MessageId, MessageItem, MessageKind,
    MessageReceiptEntry, OwnProfile, PresenceState, PrivacyScope, PrivacySettingKind,
    PrivacySettings, QuotedMessage, ReportedGroupMessageEntry, ScheduledMessageItem,
    ScheduledSendOutcome, SearchHit, SearchMediaFilter, StatusAudience, StatusAudienceChoice,
    StatusAudienceMode, StatusAudienceSync, StatusAuthorGroup, StatusContent, StatusItem,
    StatusViewerEntry, StickerEntry, StorageChatFiles, StorageFileEntry, StorageMediaRef,
    StorageOverview, TextStatusDuration, UserId, UsernameLookupOutcome,
};
use crate::media::{
    DecodedAnimation, DecodedMedia, GIF_MAX_DIM, GIF_MAX_FRAMES, VIDEO_PREVIEW_FPS,
    VIDEO_PREVIEW_MAX_DIM, VIDEO_PREVIEW_MAX_SECS, VideoDecodeJob, VideoDecodeOutcome,
    VideoPlayback,
};

pub use app_lock::{
    AppLockCryptoOutcome, AppLockCryptoPurpose, AppLockCryptoRequest, AppLockEvent, AppLockSetupAction,
    AppLockSetupEvent, AppLockSetupPhase, AppLockSetupState, AppLockState, AppLockUi,
    clear_secret_text, secret_text_edit,
};
pub use audio::{
    AudioEvent, AudioState, PendingPlayback, PlaybackState, PlaybackStatus, PreviewPhase,
    RecordingPhase, RecordingState, SeekState, VoiceRecordingAction, next_audio_speed,
};
pub use call::link_dialog::{CallLinkDialogPhase, CallLinkDialogState, CallLinkFlow, CallLinkPreviewView};
pub use call::reactions::{CallReactionFloat, CallReactionPickerPhase};
pub use calls::{
    ActiveCallPhase, CallCamerasPhase, CallEvent, CallFilter, CallSelection, CallVideoTile,
    CallViewMode, CallsState, IncomingCallPhase, MissedCallsBadge,
};
pub use calls_favorites::CallFavoritesDialogState;
pub use channels::{
    ChannelAdminsDialogState, ChannelEditPostDialogState, ChannelEditorDialogState,
    ChannelEditorTarget, ChannelFeedPhase, ChannelFollowersDialogState, ChannelJoinDialogState,
    ChannelJoinPhase, ChannelMediaDialogState, ChannelPollDialogState,
    ChannelTransferDialogState, ChannelsState,
};
pub use chat_list::ChatListState;
pub use chat_view::{
    ActiveChat, ActiveChatEvent, AtBottomPhase, ChatState, FarFromBottomPhase, HighlightEvent,
    HighlightPhase, HighlightResult, HighlightWake, PendingJump, PendingJumpEvent, TimelineEvent,
    TimelineRowsCache, TimelineState,
};
pub use chat_view_requests::{
    InfoDrawerEvent, InfoDrawerPhase, RequestPhase, RevealRequest, ViewRequestEvent, ViewRequests,
};
pub use communities::{
    CommentsDialogState, CommentsPhase, CommunitiesState, CommunityMembersDialogState,
    CreateCommunityDialogState, CreateSubgroupDialogState, LinkSubgroupDialogState,
};
pub use composer::{
    ComposerEvent, ComposerMode, ComposerPickerTab, ComposerState, ContactDialogState,
    EventDialogState, PendingAttachment, PollDialogState,
};
pub use composer_phases::{
    AttachMenuPhase, AttachmentFocus, CooldownPhase, EmojiPickerPhase, MentionDismissal,
    ReactionOverlay,
};
pub use contacts::{
    ContactsState, NewChatEvent, NewChatPhase, SecurityCodePhase, SecurityCodeState,
    UsernameLookupPhase,
};
pub use core::{
    DEFAULT_MESSAGE_PAGE_SIZE, HIGHLIGHT_HOLD_SECS, STATUS_DEFAULT_BACKGROUND,
    STATUS_VIEWER_IMAGE_SECS, STATUS_VIEWER_TEXT_SECS, STATUS_VIEWER_VIDEO_SECS,
    TOAST_LIFETIME_SECS,
};
pub use dialogs::{
    BlockAfterChoice, ContextMenuState, ContextMenuTarget, DialogsState, ForwardDialogState,
    MessageInfoPhase, MessageInfoState, ReportSpamState,
};
pub use gallery::{ChatGalleryState, GalleryEvent, GalleryPhase, GallerySlot, GalleryTab};
pub use groups::{
    AddParticipantsDialogState, CreateGroupDialogState, GroupsState, JoinGroupDialogState,
    JoinGroupPhase, MemberLabelDialogState,
};
pub use interactive::{
    CardAnswerEvent, CardAnswerOutcome, CardAnswerPhase, CardKey, InteractiveEvent,
    InteractiveModal, InteractiveUiState, ListPickerState, OrderDialogPhase, OrderDialogState,
    ProductDialogState,
};
pub use labels::{
    ChatLabelsDialogState, LabelEditorTarget, LabelsState, LockAccessEvent, LockAccessPhase,
    ManageLabelsEvent, ManageLabelsPhase, MessageLabelsDialogState, PasscodeDialogMode,
    PasscodeDialogState,
};
pub use machine::{
    ConfirmEvent, ConfirmPhase, DialogEvent, DialogSlot, DisclosureEvent, DisclosurePhase,
    EditEvent, EditPhase, Effect, LoadEvent, LoadState, SelectedSlot, SideEffect,
};
pub use media::{
    InlineGifCache, LightboxEvent, LightboxMachine, LightboxPhase, LightboxPreview, LightboxState,
    LightboxWait, MediaState, PendingVideoDecode, VideoDecodePurpose, VideoDecodeSlot,
    VideoLightboxEvent, VideoLightboxPhase, VideoLightboxState, ViewOnceRequest,
};
pub use notices::NoticesState;
pub use pending_actions::{DestructiveAction, PendingActionsState};
pub use privacy_exceptions::PrivacyExceptionsDialogState;
pub use profile::{ProfileEvent, ProfilePanelPhase, ProfileState};
pub use quick_replies::{
    QuickRepliesState, QuickReplyEditorPhase, QuickReplyEvent, QuickReplyPickerPhase,
};
pub use runtime::{
    ImagePinCache, RuntimeState, WindowEvent, WindowFocus, WindowState, WindowVisibility,
};
pub use search::{
    ChatSearchPhase, ChatSearchState, DateJumpPhase, GlobalSearchPhase, QuickSwitcherEvent,
    QuickSwitcherPhase, QuickSwitcherState, SearchEvent, SearchFilter, SearchState,
};
pub use selection::{SelectionEvent, SelectionState, message_selectable};
pub use session::{LinkNotice, PairingPhase, SessionEvent, SessionState};
pub use settings::{
    ClearChatMode, DatabaseRecoveryPhase, DatabaseRecoveryUiState, DeleteStarredChoice,
    SettingsDrawerPhase, SettingsEvent, SettingsTab, SettingsUiState,
};
pub use composer_actions::{
    LocationDialogState, LocationLookupPhase, PendingSchedule, ScheduleSendDialogState,
    ScheduledState,
};
pub use starred::{
    LabelMessagesEvent, LabelMessagesPhase, StarredEvent, StarredPhase, StarredState,
};
pub use status::{
    StatusAudienceSyncState, StatusPostDialogState, StatusPostTab, StatusState, StatusViewerEvent,
    StatusViewerPlayback, StatusViewerState, StatusViewersDialogState, ViewerClock,
};
pub use media_ops::{
    CameraDialogPhase, CameraEvent, CameraState, ExportDialogPhase, ExportEvent, ExportState,
    GLOBAL_MEDIA_PAGE_SIZE, GlobalMediaEvent, GlobalMediaPhase, GlobalMediaState, NavSection,
    StorageConfirmPhase, StorageDialogPhase, StorageEvent, StorageState,
};
pub use toasts::{ToastEntry, ToastState};
pub use typing::{TypingEvent, TypingPhase, TypingState, TypingStep};
pub use updates::{UpdateEvent, UpdateState};

pub(crate) use core::{
    CALL_TIMER_WAKE_KEY, HIGHLIGHT_WAKE_KEY, INLINE_GIF_CACHE_BYTES, INLINE_GIF_CACHE_ENTRIES,
    PINNED_IMAGE_CAPACITY, PREFETCH_CHATS, STATUS_VIEWER_WAKE_KEY, TOAST_WAKE_KEY, VIDEO_WAKE_KEY,
};
pub(crate) use helpers::{
    remove_file_async, sort_contacts, upsert_chat_vec, upsert_message_vec,
};
pub(crate) use media::is_gif_file;

#[derive(Default)]
pub struct AppUiState {
    pub session: SessionState,
    pub app_lock: AppLockUi,
    pub chat_list: ChatListState,
    pub profile: ProfileState,
    pub chat: ChatState,
    pub interactive: InteractiveUiState,
    pub search: SearchState,
    pub quick_replies: QuickRepliesState,
    pub composer: ComposerState,
    pub calls: CallsState,
    pub camera: CameraState,
    pub export: ExportState,
    pub storage: StorageState,
    pub status: StatusState,
    pub channels: ChannelsState,
    pub communities: CommunitiesState,
    pub contacts: ContactsState,
    pub groups: GroupsState,
    pub labels: LabelsState,
    pub chat_themes: HashMap<ChatId, ChatTheme>,
    pub scheduled: ScheduledState,
    pub settings: AppSettings,
    pub settings_ui: SettingsUiState,
    pub notices: NoticesState,
    pub pending: PendingActionsState,
    pub dialogs: DialogsState,
    pub starred: StarredState,
    pub label_messages: LabelMessagesPhase,
    pub media: MediaState,
    pub media_view: GlobalMediaState,
    pub audio: AudioState,
    pub typing: TypingState,
    pub toasts: ToastState,
    pub updates: UpdateState,
    pub runtime: RuntimeState,
}
