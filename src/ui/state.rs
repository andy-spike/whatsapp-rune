use std::cell::RefCell;
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, TryRecvError};

use rune::{Image, ImageCache, ImageId, Live, PointerPress, TextEdit, Tx, WakeKey, Waker};

use crate::bridge::{AppBridge, BackendEvent, OutgoingMediaKind, UiCommand};
use crate::media::{
    DecodedAnimation, DecodedMedia, GIF_MAX_DIM, GIF_MAX_FRAMES, VideoDecodeJob, VideoDecodeOutcome,
    VideoPlayback, VIDEO_PREVIEW_FPS, VIDEO_PREVIEW_MAX_DIM, VIDEO_PREVIEW_MAX_SECS,
};
use crate::domain::{
    ActiveCallState, AppSettings, AuthPrompt, CHANNEL_PAGE_SIZE, CallOutcome, CallRecord,
    ChannelPost, ChannelPostKind, ChannelReactionCount, ChannelSummary, ChatFilter, ChatId,
    ChatLabel, ChatSummary, CommentItem, CommunitySubgroup, CommunitySummary, ConnectionState,
    ContactInfo, GroupInfo, GroupJoinRequest, IncomingCallAlert, MediaMeta, MediaStatus, Mention,
    MessageId, MessageItem, MessageKind, MessageReceiptEntry, OwnProfile, PresenceState,
    PrivacySettings, QuotedMessage, SearchHit, SearchMediaFilter, StatusAuthorGroup, StatusContent,
    StatusItem, StickerEntry, TextStatusDuration, UserId,
};

pub const DEFAULT_MESSAGE_PAGE_SIZE: usize = 50;
const PREFETCH_CHATS: usize = 8;
pub const TOAST_LIFETIME_SECS: f64 = 4.0;
const TOAST_WAKE_KEY: WakeKey = WakeKey::new(0x70A5_7E01);
pub const HIGHLIGHT_HOLD_SECS: f64 = 1.6;
const HIGHLIGHT_WAKE_KEY: WakeKey = WakeKey::new(0x4161_1E01);
const PINNED_IMAGE_CAPACITY: usize = 256;
const STATUS_VIEWER_WAKE_KEY: WakeKey = WakeKey::new(0x57A7_0501);
const CALL_TIMER_WAKE_KEY: WakeKey = WakeKey::new(0xCA11_0001);
const VIDEO_WAKE_KEY: WakeKey = WakeKey::new(0x5744_0E01);
const INLINE_GIF_CACHE_ENTRIES: usize = 8;
const INLINE_GIF_CACHE_BYTES: usize = 24 * 1024 * 1024;
pub const STATUS_DEFAULT_BACKGROUND: u32 = 0xFF1E6E4F;
pub const STATUS_VIEWER_TEXT_SECS: f64 = 5.0;
pub const STATUS_VIEWER_IMAGE_SECS: f64 = 5.0;
pub const STATUS_VIEWER_VIDEO_SECS: f64 = 8.0;

#[derive(Default)]
pub struct ImagePinCache {
    order: VecDeque<(ImageId, Image)>,
    ids: HashSet<ImageId>,
}

impl ImagePinCache {
    pub fn pin(&mut self, image: &Image) {
        let id = image.id();
        if self.ids.contains(&id) {
            return;
        }
        if self.order.len() >= PINNED_IMAGE_CAPACITY
            && let Some((evicted, _)) = self.order.pop_front()
        {
            self.ids.remove(&evicted);
        }
        self.ids.insert(id);
        self.order.push_back((id, image.clone()));
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct ToastEntry {
    pub id: u64,
    pub message: String,
    pub is_error: bool,
    pub created_at: Option<f64>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PendingAttachment {
    pub path: PathBuf,
    pub kind: OutgoingMediaKind,
    pub file_name: String,
    pub temp_file: bool,
    pub view_once: bool,
    pub caption: String,
    pub hd: bool,
    pub send_as_document: bool,
    pub gif_playback: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ComposerPickerTab {
    #[default]
    Emoji,
    Stickers,
    Gifs,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum NavSection {
    #[default]
    Chats,
    Calls,
    Status,
    Channels,
    Communities,
}

impl NavSection {
    pub fn label(self) -> &'static str {
        match self {
            Self::Chats => "Chats",
            Self::Calls => "Calls",
            Self::Status => "Status",
            Self::Channels => "Channels",
            Self::Communities => "Communities",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            Self::Chats => "All of your conversations",
            Self::Calls => "Recent voice and video calls will appear here once calls are available.",
            Self::Status => "Share updates that disappear after 24 hours. Status updates will appear here.",
            Self::Channels => "Follow channels for updates from people and organizations you care about.",
            Self::Communities => "Stay connected with communities and their announcement groups.",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CallFilter {
    #[default]
    All,
    Missed,
}

impl CallFilter {
    pub fn label(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::Missed => "Missed",
        }
    }

    pub fn matches(self, call: &CallRecord) -> bool {
        match self {
            Self::All => true,
            Self::Missed => call.outcome == CallOutcome::Missed,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SettingsTab {
    #[default]
    General,
    Privacy,
    Media,
    Shortcuts,
    Account,
}

impl SettingsTab {
    pub const ALL: [Self; 5] = [
        Self::General,
        Self::Privacy,
        Self::Media,
        Self::Shortcuts,
        Self::Account,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::General => "General",
            Self::Privacy => "Privacy",
            Self::Media => "Media",
            Self::Shortcuts => "Shortcuts",
            Self::Account => "Account",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum StatusPostTab {
    #[default]
    Text,
    Media,
}

pub struct StatusPostDialogState {
    pub tab: StatusPostTab,
    pub text_input: TextEdit,
    pub background_argb: u32,
    pub font: i32,
    pub media_path: Option<PathBuf>,
    pub caption_input: TextEdit,
}

pub struct StatusViewerState {
    pub author: UserId,
    pub item_index: usize,
    pub paused: bool,
    pub reply_input: TextEdit,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ContextMenuTarget {
    Chat(ChatId),
    Message {
        chat_id: ChatId,
        message_id: MessageId,
    },
}

#[derive(Clone, Debug)]
pub struct ContextMenuState {
    pub target: ContextMenuTarget,
    pub at: PointerPress,
}

#[derive(Clone, Debug, PartialEq)]
pub struct LightboxPreview {
    pub path: PathBuf,
    pub size_pt: f32,
    pub scale: f32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct LightboxState {
    pub chat_id: ChatId,
    pub message_id: Option<MessageId>,
    pub path: PathBuf,
    pub fallback: Option<PathBuf>,
    pub title: Option<String>,
    pub subtitle: Option<String>,
    pub caption: Option<String>,
    pub natural: Option<[u32; 2]>,
    pub preview: Option<LightboxPreview>,
}

impl LightboxState {
    pub fn for_message(msg: &MessageItem, path: PathBuf, caption: Option<String>) -> Self {
        let sender = msg.sender_name.trim();
        let title = if msg.outgoing {
            Some("You".to_owned())
        } else {
            (!sender.is_empty()).then(|| sender.to_owned())
        };
        let subtitle = format!(
            "{} at {}",
            crate::ui::format::format_date_divider(msg.timestamp, crate::ui::format::now_ts()),
            crate::ui::format::format_time(msg.timestamp)
        );
        let natural = msg.kind.media().and_then(|m| match (m.width, m.height) {
            (Some(w), Some(h)) if w > 0 && h > 0 => Some([w, h]),
            _ => None,
        });
        Self {
            chat_id: msg.chat_id.clone(),
            message_id: Some(msg.id.clone()),
            path,
            fallback: None,
            title,
            subtitle: Some(subtitle),
            caption,
            natural,
            preview: None,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct VideoLightboxState {
    pub chat_id: ChatId,
    pub message_id: MessageId,
    pub path: PathBuf,
    pub title: Option<String>,
    pub subtitle: Option<String>,
    pub caption: Option<String>,
    pub is_gif: bool,
    pub duration_secs: Option<u32>,
    pub error: Option<String>,
}

impl VideoLightboxState {
    pub fn for_message(msg: &MessageItem, path: PathBuf) -> Self {
        let sender = msg.sender_name.trim();
        let title = if msg.outgoing {
            Some("You".to_owned())
        } else {
            (!sender.is_empty()).then(|| sender.to_owned())
        };
        let subtitle = format!(
            "{} at {}",
            crate::ui::format::format_date_divider(msg.timestamp, crate::ui::format::now_ts()),
            crate::ui::format::format_time(msg.timestamp)
        );
        let caption = match &msg.kind {
            MessageKind::Video { caption, .. } | MessageKind::Image { caption, .. } => {
                caption.clone()
            }
            _ => None,
        };
        let duration_secs = match &msg.kind {
            MessageKind::Video { duration_secs, .. } => *duration_secs,
            _ => None,
        };
        Self {
            chat_id: msg.chat_id.clone(),
            message_id: msg.id.clone(),
            path,
            title,
            subtitle: Some(subtitle),
            caption,
            is_gif: msg.kind.is_gif(),
            duration_secs,
            error: None,
        }
    }
}

#[derive(Clone)]
pub struct InlineGifEntry {
    pub animation: DecodedAnimation,
    pub first_frame: Option<Image>,
}

struct InlineGifCacheInner {
    entries: VecDeque<((ChatId, MessageId), InlineGifEntry)>,
    bytes: usize,
}

pub struct InlineGifCache {
    inner: RefCell<InlineGifCacheInner>,
}

impl Default for InlineGifCache {
    fn default() -> Self {
        Self {
            inner: RefCell::new(InlineGifCacheInner {
                entries: VecDeque::new(),
                bytes: 0,
            }),
        }
    }
}

impl InlineGifCache {
    fn animation_bytes(animation: &DecodedAnimation) -> usize {
        animation
            .frames
            .iter()
            .map(|frame| frame.rgba.len())
            .sum()
    }

    fn touch(entries: &mut VecDeque<((ChatId, MessageId), InlineGifEntry)>, chat: &ChatId, message_id: &MessageId) -> Option<InlineGifEntry> {
        let index = entries
            .iter()
            .position(|((c, m), _)| c == chat && m == message_id)?;
        entries.remove(index).map(|(_, entry)| entry)
    }

    pub fn insert(
        &self,
        chat_id: ChatId,
        message_id: MessageId,
        animation: DecodedAnimation,
        first_frame: Option<Image>,
    ) {
        let mut inner = self.inner.borrow_mut();
        let added = Self::animation_bytes(&animation);
        if let Some(old) = Self::touch(&mut inner.entries, &chat_id, &message_id) {
            inner.bytes = inner.bytes.saturating_sub(Self::animation_bytes(&old.animation));
        }
        while !inner.entries.is_empty()
            && (inner.entries.len() >= INLINE_GIF_CACHE_ENTRIES
                || inner.bytes.saturating_add(added) > INLINE_GIF_CACHE_BYTES)
        {
            if let Some((_, evicted)) = inner.entries.pop_front() {
                inner.bytes = inner
                    .bytes
                    .saturating_sub(Self::animation_bytes(&evicted.animation));
            }
        }
        inner.bytes = inner.bytes.saturating_add(added);
        inner.entries.push_back((
            (chat_id, message_id),
            InlineGifEntry {
                animation,
                first_frame,
            },
        ));
    }

    pub fn contains(&self, chat_id: &ChatId, message_id: &MessageId) -> bool {
        let inner = self.inner.borrow();
        inner
            .entries
            .iter()
            .any(|((c, m), _)| c == chat_id && m == message_id)
    }

    pub fn animation(&self, chat_id: &ChatId, message_id: &MessageId) -> Option<DecodedAnimation> {
        let mut inner = self.inner.borrow_mut();
        let entry = Self::touch(&mut inner.entries, chat_id, message_id)?;
        let animation = entry.animation.clone();
        inner.entries.push_back(((chat_id.clone(), message_id.clone()), entry));
        Some(animation)
    }

    pub fn preview_image(&self, chat_id: &ChatId, message_id: &MessageId) -> Option<Image> {
        let inner = self.inner.borrow();
        inner
            .entries
            .iter()
            .find(|((c, m), _)| c == chat_id && m == message_id)
            .and_then(|(_, entry)| entry.first_frame.clone())
    }

    pub fn len(&self) -> usize {
        self.inner.borrow().entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.inner.borrow().entries.is_empty()
    }

    pub fn remove_message(&self, chat_id: &ChatId, message_id: &MessageId) {
        let mut inner = self.inner.borrow_mut();
        if let Some(entry) = Self::touch(&mut inner.entries, chat_id, message_id) {
            inner.bytes = inner
                .bytes
                .saturating_sub(Self::animation_bytes(&entry.animation));
        }
    }

    pub fn remove_chat(&self, chat_id: &ChatId) {
        let mut inner = self.inner.borrow_mut();
        let mut bytes = 0usize;
        inner.entries.retain(|((c, _), entry)| {
            if c == chat_id {
                bytes = bytes.saturating_add(Self::animation_bytes(&entry.animation));
                false
            } else {
                true
            }
        });
        inner.bytes = inner.bytes.saturating_sub(bytes);
    }

    pub fn rebind_chat(&self, from: &ChatId, into: &ChatId) {
        let mut inner = self.inner.borrow_mut();
        for ((chat, _), _) in inner.entries.iter_mut() {
            if chat == from {
                *chat = into.clone();
            }
        }
    }
}

fn is_gif_file(media: Option<&MediaMeta>, path: &Path) -> bool {
    let mime_gif = media.is_some_and(|media| {
        media
            .mime_type
            .split(';')
            .next()
            .map(str::trim)
            .is_some_and(|mime| mime.eq_ignore_ascii_case("image/gif"))
    });
    let extension_gif = path
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("gif"));
    mime_gif || extension_gif
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VideoDecodePurpose {
    Playback,
    GifPreview,
}

pub struct PendingVideoDecode {
    pub purpose: VideoDecodePurpose,
    pub job: VideoDecodeJob,
    pub rx: Receiver<VideoDecodeOutcome>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum VoiceRecordingAction {
    #[default]
    None,
    Send,
    Cancel,
}

pub struct ForwardDialogState {
    pub from_chat: ChatId,
    pub message_ids: Vec<MessageId>,
    pub query: TextEdit,
    pub selected: HashSet<ChatId>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct MessageInfoState {
    pub chat: ChatId,
    pub message_id: MessageId,
    pub receipts: Vec<MessageReceiptEntry>,
    pub loaded: bool,
}

pub fn message_selectable(msg: &MessageItem) -> bool {
    !msg.deleted && !matches!(msg.kind, MessageKind::System(_))
}

pub struct PollDialogState {
    pub question: TextEdit,
    pub options: Vec<TextEdit>,
    pub multiple: bool,
    pub is_quiz: bool,
    pub correct_option: Option<usize>,
}

pub struct EventDialogState {
    pub name: TextEdit,
    pub description: TextEdit,
    pub start: TextEdit,
    pub end: TextEdit,
    pub location: TextEdit,
    pub join_link: TextEdit,
}

pub struct ContactDialogState {
    pub display_name: TextEdit,
    pub phone: TextEdit,
}

pub struct CreateGroupDialogState {
    pub name: TextEdit,
    pub query: TextEdit,
    pub avatar_path: Option<PathBuf>,
    pub selected: HashSet<UserId>,
}

pub struct JoinGroupDialogState {
    pub input: TextEdit,
}

#[derive(Default)]
pub struct CallLinkDialogState {
    pub input: TextEdit,
    pub created_url: Option<String>,
    pub created_is_video: bool,
}

pub struct AddParticipantsDialogState {
    pub chat: ChatId,
    pub query: TextEdit,
    pub selected: HashSet<UserId>,
}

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
}

pub struct LinkSubgroupDialogState {
    pub community: ChatId,
}

pub struct CommentsDialogState {
    pub chat: ChatId,
    pub parent_message_id: MessageId,
    pub parent_preview: String,
    pub comments: Vec<CommentItem>,
    pub input: TextEdit,
    pub loading: bool,
}

pub struct ChannelJoinDialogState {
    pub input: TextEdit,
}

pub struct ChannelEditorDialogState {
    pub target: Option<ChatId>,
    pub name: TextEdit,
    pub description: TextEdit,
}

pub struct ChannelPollDialogState {
    pub question: TextEdit,
    pub options: Vec<TextEdit>,
    pub multiple: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PasscodeDialogMode {
    Set,
    Change,
    Remove,
}

pub struct PasscodeDialogState {
    pub mode: PasscodeDialogMode,
    pub current: TextEdit,
    pub next: TextEdit,
    pub confirm: TextEdit,
    pub error: Option<String>,
}

pub struct ChatLabelsDialogState {
    pub chat: ChatId,
    pub new_name: TextEdit,
    pub new_color: i32,
}

#[derive(Default)]
pub struct ChatSearchState {
    pub open: bool,
    pub query: TextEdit,
    pub request_id: u64,
    pub searching: bool,
    pub hits: Vec<SearchHit>,
    pub index: usize,
    pub date_popover_open: bool,
    pub date_input: TextEdit,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GalleryTab {
    Media,
    Links,
    Docs,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ChatGalleryState {
    pub chat: ChatId,
    pub tab: GalleryTab,
    pub messages: Vec<MessageItem>,
    pub loading: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SecurityCodeState {
    pub user: UserId,
    pub name: String,
    pub loading: bool,
    pub digits: String,
    pub qr_data: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReportSpamState {
    pub chat: ChatId,
    pub message_id: Option<MessageId>,
    pub block_after: bool,
    pub name: String,
}

pub struct AppUiState {
    pub connection: ConnectionState,
    pub auth: AuthPrompt,
    pub own_user_id: Option<UserId>,
    pub pairing_phone_mode: bool,
    pub phone_input: TextEdit,

    pub chats: Vec<ChatSummary>,
    pub chats_version: u64,
    pub manually_marked_unread: HashSet<ChatId>,
    pub filter: ChatFilter,
    pub nav_section: NavSection,
    pub own_profile: Option<OwnProfile>,
    pub own_profile_open: bool,
    pub own_profile_dirty: bool,
    pub own_profile_name_input: TextEdit,
    pub own_profile_about_input: TextEdit,
    pub own_profile_emoji_input: TextEdit,
    pub own_profile_duration: TextStatusDuration,
    pub active_chat: Option<ChatId>,
    pub search_input: TextEdit,
    pub search_active: bool,
    pub search_filter: Option<SearchMediaFilter>,
    pub search_request_id: u64,
    pub global_search_request_id: u64,
    pub search_hits: Vec<SearchHit>,
    pub search_cursor: usize,
    pub quick_switcher_open: bool,
    pub quick_switcher_input: TextEdit,
    pub quick_switcher_index: usize,
    pub new_chat_open: bool,
    pub new_chat_query: TextEdit,
    pub create_group_dialog: Option<CreateGroupDialogState>,
    pub join_group_dialog: Option<JoinGroupDialogState>,
    pub active_call: Option<ActiveCallState>,
    pub call_elapsed_secs: u64,
    pub call_expanded: bool,
    pub call_link_dialog: Option<CallLinkDialogState>,
    pub communities: Vec<CommunitySummary>,
    pub communities_loaded: bool,
    pub selected_community: Option<ChatId>,
    pub community_subgroups: HashMap<ChatId, Vec<CommunitySubgroup>>,
    pub create_community_dialog: Option<CreateCommunityDialogState>,
    pub confirm_deactivate_community: Option<ChatId>,
    pub create_subgroup_dialog: Option<CreateSubgroupDialogState>,
    pub link_subgroup_dialog: Option<LinkSubgroupDialogState>,
    pub comments_dialog: Option<CommentsDialogState>,
    pub comment_counts: HashMap<(ChatId, MessageId), usize>,
    pub starred_open: bool,
    pub starred_chat: Option<ChatId>,
    pub starred_messages: Vec<MessageItem>,
    pub starred_loading: bool,
    pub statuses: Vec<StatusAuthorGroup>,
    pub statuses_loaded: bool,
    pub status_muted_expanded: bool,
    pub status_viewer: Option<StatusViewerState>,
    pub status_viewer_progress: f32,
    pub status_viewer_elapsed: f64,
    pub status_viewer_last_tick: Option<f64>,
    pub status_post_dialog: Option<StatusPostDialogState>,
    pub channels: Vec<ChannelSummary>,
    pub channels_loaded: bool,
    pub channels_loading: bool,
    pub selected_channel: Option<ChatId>,
    pub channel_posts: HashMap<ChatId, Vec<ChannelPost>>,
    pub channel_posts_loaded: HashSet<ChatId>,
    pub channel_loading_posts: HashSet<ChatId>,
    pub channel_loading_older: HashSet<ChatId>,
    pub channel_has_more: HashMap<ChatId, bool>,
    pub channel_draft: TextEdit,
    pub channel_join_dialog: Option<ChannelJoinDialogState>,
    pub channel_editor_dialog: Option<ChannelEditorDialogState>,
    pub channel_poll_dialog: Option<ChannelPollDialogState>,
    pub confirm_leave_channel: Option<ChatId>,
    pub confirm_delete_channel: Option<ChatId>,
    pub calls: Vec<CallRecord>,
    pub calls_loaded: bool,
    pub selected_call: Option<String>,
    pub call_filter: CallFilter,
    pub incoming_call: Option<IncomingCallAlert>,
    pub missed_calls_unseen: bool,
    pub confirm_clear_calls: bool,

    pub messages: HashMap<ChatId, Vec<MessageItem>>,
    pub messages_version: HashMap<ChatId, u64>,
    pub history_loaded: HashSet<ChatId>,
    pub history_prefetched: HashSet<ChatId>,
    pub viewing_around: HashSet<ChatId>,
    pub pending_around: Option<(ChatId, MessageId)>,
    pub pending_date_jump: Option<ChatId>,
    pub has_more: HashMap<ChatId, bool>,
    pub loading_older: HashSet<ChatId>,
    pub fetching_remote_history: HashSet<ChatId>,
    pub remote_history_exhausted: HashSet<ChatId>,
    pub highlighted_message: Option<MessageId>,
    pub highlight_since: Option<(MessageId, f64)>,
    pub highlight_fading: Option<MessageId>,
    pub pending_reveal: Option<(ChatId, MessageId)>,
    pub pending_scroll_bottom: bool,
    pub pending_focus_composer: bool,
    pub timeline_at_bottom: bool,
    pub timeline_far_from_bottom: bool,
    pub unseen_below: u32,
    pub chat_search: ChatSearchState,
    pub composer_draft: TextEdit,
    pub stashed_draft_for_edit: Option<String>,
    pub stashed_reply_for_edit: Option<QuotedMessage>,
    pub pending_attachments: Vec<PendingAttachment>,
    pub attach_menu_open: bool,
    pub poll_votes_open: HashSet<(ChatId, MessageId)>,
    pub create_poll_dialog: Option<PollDialogState>,
    pub create_event_dialog: Option<EventDialogState>,
    pub create_contact_dialog: Option<ContactDialogState>,
    pub selected_attachment: Option<usize>,
    pub last_send_clock: Option<f64>,
    pub drafts: HashMap<ChatId, String>,
    pub reply_to: Option<QuotedMessage>,
    pub selected_messages: Option<(ChatId, HashSet<MessageId>)>,
    pub editing_message: Option<(ChatId, MessageId)>,
    pub emoji_picker_open: bool,
    pub composer_picker_tab: ComposerPickerTab,
    pub stickers: Vec<StickerEntry>,
    pub stickers_loaded: bool,
    pub labels: Vec<ChatLabel>,
    pub labels_loaded: bool,
    pub manage_labels_open: bool,
    pub label_name_input: TextEdit,
    pub label_editor_id: Option<String>,
    pub label_editor_color: i32,
    pub chat_labels_dialog: Option<ChatLabelsDialogState>,
    pub locked_chats_unlocked: bool,
    pub lock_gate_input: TextEdit,
    pub lock_gate_error: Option<String>,
    pub passcode_dialog: Option<PasscodeDialogState>,
    pub media_cache_dir: Option<PathBuf>,
    pub composer_mentions: Vec<(String, String, Mention)>,
    pub mention_index: usize,
    pub mention_dismissed: Option<usize>,
    pub emoji_closed_clock: Option<f64>,
    pub emoji_search: TextEdit,
    pub emoji_category: usize,
    pub reaction_picker_for: Option<(ChatId, MessageId)>,
    pub reaction_picker_expanded: bool,
    pub reaction_emoji_search: TextEdit,
    pub reaction_emoji_category: usize,
    pub reaction_details_for: Option<(ChatId, MessageId, Option<String>)>,
    pub typing_sent_for: Option<ChatId>,
    pub typing_last_edit: Option<std::time::Instant>,
    pub typing_last_sent: Option<std::time::Instant>,

    pub presences: HashMap<ChatId, PresenceState>,
    pub contacts: HashMap<UserId, ContactInfo>,
    pub contact_directory: Vec<ContactInfo>,
    pub contact_editing: bool,
    pub contact_name_input: TextEdit,
    pub group_info: HashMap<ChatId, GroupInfo>,
    pub group_invite_links: HashMap<ChatId, String>,
    pub group_join_requests: HashMap<ChatId, Vec<GroupJoinRequest>>,
    pub group_join_requests_loaded: HashSet<ChatId>,
    pub group_subject_editing: bool,
    pub group_subject_input: TextEdit,
    pub group_description_editing: bool,
    pub group_description_input: TextEdit,
    pub add_participants_dialog: Option<AddParticipantsDialogState>,
    pub participant_menu: Option<(ChatId, UserId)>,
    pub confirm_leave_group: Option<ChatId>,
    pub info_drawer_open: bool,
    pub gallery: Option<ChatGalleryState>,
    pub gallery_cache: HashMap<ChatId, Vec<MessageItem>>,
    pub common_groups: HashMap<UserId, Vec<GroupInfo>>,
    pub common_groups_loaded: HashSet<UserId>,
    pub blocklist: HashSet<UserId>,
    pub blocklist_loaded: bool,
    pub confirm_block_user: Option<UserId>,
    pub report_dialog: Option<ReportSpamState>,
    pub security_code: Option<SecurityCodeState>,
    pub settings_open: bool,
    pub settings_tab: SettingsTab,
    pub settings_overlay_synced: bool,
    pub privacy: PrivacySettings,
    pub privacy_loading: bool,
    pub confirm_logout: bool,
    pub confirm_delete_chat: Option<ChatId>,
    pub confirm_clear_chat: Option<ChatId>,
    pub clear_chat_delete_starred: bool,
    pub confirm_delete_for_everyone: Option<(ChatId, MessageId)>,
    pub confirm_bulk_delete_for_everyone: Option<(ChatId, Vec<MessageId>)>,
    pub pin_picker_for: Option<(ChatId, MessageId)>,
    pub pending_view_once_open: Option<(ChatId, MessageId)>,
    pub settings: AppSettings,

    pub context_menu: Option<ContextMenuState>,
    pub forward_dialog: Option<ForwardDialogState>,
    pub message_info: Option<MessageInfoState>,
    pub lightbox: Option<LightboxState>,
    pub lightbox_zoom: rune_kit::StageZoom,
    pub lightbox_waiting: std::cell::Cell<bool>,
    pub video_lightbox: Option<VideoLightboxState>,
    pub video_playback: VideoPlayback,
    pub inline_gif_cache: InlineGifCache,
    pub inline_gif_attempted: HashSet<(ChatId, MessageId, PathBuf)>,
    pub pending_video_decode: Option<PendingVideoDecode>,
    pub video_waker: Option<Waker>,
    pub toasts: Vec<ToastEntry>,
    pub next_toast_id: u64,
    pub recording_voice: bool,
    pub recording_paused: bool,
    pub recording_elapsed_secs: f32,
    pub recording_level: Live<f32>,
    pub recording_preview_playing: bool,
    pub recording_preview_position_secs: f32,
    pub recording_preview_progress: f32,
    pub voice_recording_action: VoiceRecordingAction,
    pub playing_audio: Option<(ChatId, MessageId)>,
    pub play_when_ready: Option<(ChatId, MessageId)>,
    pub audio_paused: bool,
    pub audio_speed: f32,
    pub audio_position_secs: f32,
    pub audio_progress: f32,
    pub audio_seek: Option<f32>,
    pub image_cache: Option<ImageCache>,
    pub pinned_images: RefCell<ImagePinCache>,

    pub window_focused: bool,
    pub window_visible: bool,

    pub bridge: Option<AppBridge>,
    pub dispatched_commands: Vec<UiCommand>,
}

impl Default for AppUiState {
    fn default() -> Self {
        Self {
            connection: ConnectionState::Unlinked,
            auth: AuthPrompt::None,
            own_user_id: None,
            pairing_phone_mode: false,
            phone_input: TextEdit::default(),
            chats: Vec::new(),
            chats_version: 0,
            manually_marked_unread: HashSet::new(),
            filter: ChatFilter::All,
            nav_section: NavSection::Chats,
            own_profile: None,
            own_profile_open: false,
            own_profile_dirty: false,
            own_profile_name_input: TextEdit::default(),
            own_profile_about_input: TextEdit::default(),
            own_profile_emoji_input: TextEdit::default(),
            own_profile_duration: TextStatusDuration::Never,
            active_chat: None,
            search_input: TextEdit::default(),
            search_active: false,
            search_filter: None,
            search_request_id: 0,
            global_search_request_id: 0,
            search_hits: Vec::new(),
            search_cursor: 0,
            quick_switcher_open: false,
            quick_switcher_input: TextEdit::default(),
            quick_switcher_index: 0,
            new_chat_open: false,
            new_chat_query: TextEdit::default(),
            create_group_dialog: None,
            join_group_dialog: None,
            active_call: None,
            call_elapsed_secs: 0,
            call_expanded: true,
            call_link_dialog: None,
            communities: Vec::new(),
            communities_loaded: false,
            selected_community: None,
            community_subgroups: HashMap::new(),
            create_community_dialog: None,
            confirm_deactivate_community: None,
            create_subgroup_dialog: None,
            link_subgroup_dialog: None,
            comments_dialog: None,
            comment_counts: HashMap::new(),
            starred_open: false,
            starred_chat: None,
            starred_messages: Vec::new(),
            starred_loading: false,
            statuses: Vec::new(),
            statuses_loaded: false,
            status_muted_expanded: false,
            status_viewer: None,
            status_viewer_progress: 0.0,
            status_viewer_elapsed: 0.0,
            status_viewer_last_tick: None,
            status_post_dialog: None,
            channels: Vec::new(),
            channels_loaded: false,
            channels_loading: false,
            selected_channel: None,
            channel_posts: HashMap::new(),
            channel_posts_loaded: HashSet::new(),
            channel_loading_posts: HashSet::new(),
            channel_loading_older: HashSet::new(),
            channel_has_more: HashMap::new(),
            channel_draft: TextEdit::default(),
            channel_join_dialog: None,
            channel_editor_dialog: None,
            channel_poll_dialog: None,
            confirm_leave_channel: None,
            confirm_delete_channel: None,
            calls: Vec::new(),
            calls_loaded: false,
            selected_call: None,
            call_filter: CallFilter::All,
            incoming_call: None,
            missed_calls_unseen: false,
            confirm_clear_calls: false,
            messages: HashMap::new(),
            messages_version: HashMap::new(),
            history_loaded: HashSet::new(),
            history_prefetched: HashSet::new(),
            viewing_around: HashSet::new(),
            pending_around: None,
            pending_date_jump: None,
            has_more: HashMap::new(),
            loading_older: HashSet::new(),
            fetching_remote_history: HashSet::new(),
            remote_history_exhausted: HashSet::new(),
            highlighted_message: None,
            highlight_since: None,
            highlight_fading: None,
            pending_reveal: None,
            pending_scroll_bottom: false,
            pending_focus_composer: false,
            timeline_at_bottom: true,
            timeline_far_from_bottom: false,
            unseen_below: 0,
            chat_search: ChatSearchState::default(),
            composer_draft: TextEdit::default(),
            stashed_draft_for_edit: None,
            stashed_reply_for_edit: None,
            pending_attachments: Vec::new(),
            attach_menu_open: false,
            poll_votes_open: HashSet::new(),
            create_poll_dialog: None,
            create_event_dialog: None,
            create_contact_dialog: None,
            selected_attachment: None,
            last_send_clock: None,
            drafts: HashMap::new(),
            reply_to: None,
            selected_messages: None,
            editing_message: None,
            emoji_picker_open: false,
            composer_picker_tab: ComposerPickerTab::Emoji,
            stickers: Vec::new(),
            stickers_loaded: false,
            labels: Vec::new(),
            labels_loaded: false,
            manage_labels_open: false,
            label_name_input: TextEdit::default(),
            label_editor_id: None,
            label_editor_color: 0,
            chat_labels_dialog: None,
            locked_chats_unlocked: false,
            lock_gate_input: TextEdit::default(),
            lock_gate_error: None,
            passcode_dialog: None,
            media_cache_dir: None,
            composer_mentions: Vec::new(),
            mention_index: 0,
            mention_dismissed: None,
            emoji_closed_clock: None,
            emoji_search: TextEdit::default(),
            emoji_category: 0,
            reaction_picker_for: None,
            reaction_picker_expanded: false,
            reaction_emoji_search: TextEdit::default(),
            reaction_emoji_category: 0,
            reaction_details_for: None,
            typing_sent_for: None,
            typing_last_edit: None,
            typing_last_sent: None,
            presences: HashMap::new(),
            contacts: HashMap::new(),
            contact_directory: Vec::new(),
            contact_editing: false,
            contact_name_input: TextEdit::default(),
            group_info: HashMap::new(),
            group_invite_links: HashMap::new(),
            group_join_requests: HashMap::new(),
            group_join_requests_loaded: HashSet::new(),
            group_subject_editing: false,
            group_subject_input: TextEdit::default(),
            group_description_editing: false,
            group_description_input: TextEdit::default(),
            add_participants_dialog: None,
            participant_menu: None,
            confirm_leave_group: None,
            info_drawer_open: false,
            gallery: None,
            gallery_cache: HashMap::new(),
            common_groups: HashMap::new(),
            common_groups_loaded: HashSet::new(),
            blocklist: HashSet::new(),
            blocklist_loaded: false,
            confirm_block_user: None,
            report_dialog: None,
            security_code: None,
            settings_open: false,
            settings_tab: SettingsTab::General,
            settings_overlay_synced: false,
            privacy: PrivacySettings::default(),
            privacy_loading: false,
            confirm_logout: false,
            confirm_delete_chat: None,
            confirm_clear_chat: None,
            clear_chat_delete_starred: false,
            confirm_delete_for_everyone: None,
            confirm_bulk_delete_for_everyone: None,
            pin_picker_for: None,
            pending_view_once_open: None,
            settings: AppSettings::default(),
            context_menu: None,
            forward_dialog: None,
            message_info: None,
            lightbox: None,
            lightbox_zoom: rune_kit::StageZoom::default(),
            lightbox_waiting: std::cell::Cell::new(false),
            video_lightbox: None,
            video_playback: VideoPlayback::new(),
            inline_gif_cache: InlineGifCache::default(),
            inline_gif_attempted: HashSet::new(),
            pending_video_decode: None,
            video_waker: None,
            toasts: Vec::new(),
            next_toast_id: 1,
            recording_voice: false,
            recording_paused: false,
            recording_elapsed_secs: 0.0,
            recording_level: Live::new(0.0),
            recording_preview_playing: false,
            recording_preview_position_secs: 0.0,
            recording_preview_progress: 0.0,
            voice_recording_action: VoiceRecordingAction::None,
            playing_audio: None,
            play_when_ready: None,
            audio_paused: false,
            audio_speed: 1.0,
            audio_position_secs: 0.0,
            audio_progress: 0.0,
            audio_seek: None,
            image_cache: None,
            pinned_images: RefCell::new(ImagePinCache::default()),
            window_focused: true,
            window_visible: true,
            bridge: None,
            dispatched_commands: Vec::new(),
        }
    }
}

impl AppUiState {
    pub fn pin_image(&self, image: &Image) {
        self.pinned_images.borrow_mut().pin(image);
    }

    pub fn dispatch(&mut self, command: UiCommand) {
        if let Some(bridge) = &self.bridge {
            let _ = bridge.send(command);
        } else {
            self.dispatched_commands.push(command);
        }
    }

    pub fn open_settings(&mut self) {
        self.settings_open = true;
        self.sync_settings_overlay();
    }

    pub fn close_settings(&mut self) {
        self.confirm_logout = false;
        self.settings_open = false;
        self.settings_overlay_synced = false;
        self.privacy_loading = false;
    }

    pub fn sync_settings_overlay(&mut self) -> bool {
        if self.settings_open {
            if !self.settings_overlay_synced {
                self.settings_overlay_synced = true;
                self.request_privacy_settings();
                return true;
            }
        } else if self.settings_overlay_synced {
            self.settings_overlay_synced = false;
        }
        false
    }

    pub fn request_privacy_settings(&mut self) {
        if self.privacy_loading {
            return;
        }
        self.privacy_loading = true;
        self.blocklist_loaded = false;
        self.dispatch(UiCommand::LoadPrivacySettings);
        self.dispatch(UiCommand::LoadBlocklist);
    }

    pub fn start_playback(&mut self, target: (ChatId, MessageId)) {
        let (chat, id) = (target.0.clone(), target.1.clone());
        if let Some((prev_chat, prev_id)) = self.playing_audio.take()
            && (&prev_chat, &prev_id) != (&chat, &id)
        {
            self.finish_view_once_media(&prev_chat, &prev_id);
        }
        self.playing_audio = Some(target);
        self.audio_paused = false;
        self.audio_position_secs = 0.0;
        self.audio_progress = 0.0;
        self.audio_seek = None;
        let notify_played = self.message(&chat, &id).is_some_and(|msg| {
            !msg.outgoing
                && !msg.deleted
                && matches!(msg.kind, MessageKind::Audio { ptt: true, .. })
        });
        if notify_played {
            self.dispatch(UiCommand::MarkAudioPlayed {
                chat,
                message_id: id,
            });
        }
    }

    pub fn seek_audio(&mut self, fraction: f32) {
        if !fraction.is_finite() || self.playing_audio.is_none() {
            return;
        }
        let fraction = fraction.clamp(0.0, 1.0);
        let duration = self
            .playing_audio
            .as_ref()
            .and_then(|(chat, id)| {
                self.message(chat, id).map(|msg| match &msg.kind {
                    MessageKind::Audio { duration_secs, .. } => duration_secs.map(|s| s as f32),
                    MessageKind::Sticker {
                        sound: Some(sound), ..
                    } => sound.duration_secs.map(|s| s as f32),
                    _ => None,
                })
            })
            .flatten();
        self.audio_progress = fraction;
        self.audio_position_secs = fraction * duration.unwrap_or(0.0);
        self.audio_seek = Some(fraction);
    }

    pub fn cycle_audio_speed(&mut self) {
        self.audio_speed = next_audio_speed(self.audio_speed);
    }

    pub fn autoplay_next_voice(&mut self, chat: &ChatId, current: &MessageId) -> bool {
        if self.active_chat.as_ref() != Some(chat) {
            return false;
        }
        let Some(messages) = self.messages.get(chat) else {
            return false;
        };
        let Some(index) = messages.iter().position(|msg| &msg.id == current) else {
            return false;
        };
        let Some(current_msg) = messages.get(index) else {
            return false;
        };
        if current_msg.deleted
            || !matches!(current_msg.kind, MessageKind::Audio { ptt: true, .. })
        {
            return false;
        }
        let Some(next) = messages.get(index + 1) else {
            return false;
        };
        if next.deleted
            || next.sender_id != current_msg.sender_id
            || next.outgoing != current_msg.outgoing
        {
            return false;
        }
        let MessageKind::Audio {
            media,
            ptt: true,
            ..
        } = &next.kind
        else {
            return false;
        };
        let next_id = next.id.clone();
        let status = media.status.clone();
        let playable = status == MediaStatus::Ready
            && (self.bridge.is_none()
                || media.local_path.as_ref().is_some_and(|path| path.is_file()));
        let auto_download = match status {
            MediaStatus::NotDownloaded => self.settings.should_auto_download(&next.kind),
            MediaStatus::Downloading(_) => true,
            _ => false,
        };
        if !playable && !auto_download {
            return false;
        }
        self.playing_audio = None;
        self.audio_paused = false;
        self.audio_position_secs = 0.0;
        self.audio_progress = 0.0;
        self.audio_seek = None;
        if playable {
            self.start_playback((chat.clone(), next_id));
        } else {
            self.download_and_play(chat.clone(), next_id);
        }
        true
    }

    pub fn download_and_play(&mut self, chat: ChatId, message_id: MessageId) {
        self.play_when_ready = Some((chat.clone(), message_id.clone()));
        self.request_media_download(chat, message_id);
    }

    pub fn download_visible_media(&mut self, chat: &ChatId, rows: std::ops::Range<usize>) -> bool {
        let ids: Vec<MessageId> = self
            .messages
            .get(chat)
            .map(|list| {
                list.get(rows.start.min(list.len())..rows.end.min(list.len()))
                    .unwrap_or_default()
                    .iter()
                    .map(|m| m.id.clone())
                    .collect()
            })
            .unwrap_or_default();
        self.download_visible_message_ids(chat, &ids)
    }

    pub fn download_visible_message_ids(&mut self, chat: &ChatId, ids: &[MessageId]) -> bool {
        if !self.settings.auto_download_images {
            return false;
        }
        let wanted: Vec<MessageId> = ids
            .iter()
            .filter(|id| {
                self.message(chat, id).is_some_and(|m| {
                    !m.deleted
                        && !m.view_once
                        && matches!(
                            m.kind,
                            MessageKind::Image { .. }
                                | MessageKind::Video { .. }
                                | MessageKind::Document { .. }
                                | MessageKind::Sticker { .. }
                                | MessageKind::Audio { ptt: true, .. }
                        )
                        && self.settings.should_auto_download(&m.kind)
                        && m.kind
                            .media()
                            .is_some_and(|media| media.status == MediaStatus::NotDownloaded)
                })
            })
            .cloned()
            .collect();
        let mut started = false;
        for id in wanted {
            started |= self.request_media_download(chat.clone(), id);
        }
        started
    }

    pub fn request_view_once_open(&mut self, chat: ChatId, message_id: MessageId) {
        let Some(msg) = self.message(&chat, &message_id).cloned() else {
            return;
        };
        if !msg.view_once || msg.outgoing || msg.view_once_opened || msg.deleted {
            return;
        }
        let ready = msg.kind.media().is_some_and(|media| {
            media.status == MediaStatus::Ready
                && media
                    .local_path
                    .as_ref()
                    .is_some_and(|path| self.bridge.is_none() || path.is_file())
        });
        if ready {
            self.open_view_once_now(&chat, &message_id);
            return;
        }
        if msg
            .kind
            .media()
            .is_some_and(|media| matches!(media.status, MediaStatus::Downloading(_)))
        {
            self.pending_view_once_open = Some((chat, message_id));
            return;
        }
        self.pending_view_once_open = Some((chat.clone(), message_id.clone()));
        self.request_media_download(chat, message_id);
    }

    pub fn open_view_once_now(&mut self, chat: &ChatId, message_id: &MessageId) {
        let Some(msg) = self.message(chat, message_id).cloned() else {
            return;
        };
        if !msg.view_once || msg.outgoing || msg.deleted || msg.view_once_opened {
            return;
        }
        let Some(media) = msg.kind.media() else {
            return;
        };
        let Some(path) = media
            .local_path
            .clone()
            .filter(|path| self.bridge.is_none() || path.is_file())
        else {
            return;
        };
        if let Some(target) = self.message_mut(chat, message_id) {
            target.view_once_opened = true;
        }
        self.bump_messages_version(chat);
        self.dispatch(UiCommand::MarkViewOnceOpened {
            chat: chat.clone(),
            message_id: message_id.clone(),
        });
        match &msg.kind {
            MessageKind::Image { caption, .. } => {
                let mut state = LightboxState::for_message(&msg, path.clone(), caption.clone());
                if let Some(size) = crate::ui::media::displayed_dimensions(&state.path) {
                    state.natural = Some(size);
                }
                self.open_lightbox(state);
            }
            MessageKind::Video { .. } => {
                crate::ui::widgets::open_external(self, &path);
                self.finish_view_once_media(chat, message_id);
            }
            MessageKind::Audio { .. } => {
                self.start_playback((chat.clone(), message_id.clone()));
            }
            _ => {
                crate::ui::widgets::open_external(self, &path);
                self.finish_view_once_media(chat, message_id);
            }
        }
    }

    pub fn finish_view_once_media(&mut self, chat: &ChatId, message_id: &MessageId) {
        let removed = self.messages.get_mut(chat).and_then(|list| {
            let msg = list.iter_mut().find(|m| &m.id == message_id)?;
            if !msg.view_once || !msg.view_once_opened {
                return None;
            }
            let media = msg.kind.media_mut()?;
            let paths = [media.local_path.take(), media.thumbnail_path.take()];
            media.status = MediaStatus::NotDownloaded;
            Some(paths)
        });
        let Some(paths) = removed else {
            return;
        };
        for path in paths.into_iter().flatten() {
            let _ = std::fs::remove_file(path);
        }
        self.bump_messages_version(chat);
    }

    pub fn request_media_download(&mut self, chat: ChatId, message_id: MessageId) -> bool {
        let allow_missing_file = self.bridge.is_none();
        let Some(msg) = self.message_mut(&chat, &message_id) else {
            return false;
        };
        let complete = msg.kind.files_present();
        let Some(media) = msg.kind.media_mut() else {
            return false;
        };
        if matches!(media.status, MediaStatus::Downloading(_)) {
            return false;
        }
        if media.status == MediaStatus::Ready
            && (complete || allow_missing_file && media.local_path.is_some())
        {
            return false;
        }
        media.status = MediaStatus::Downloading(0.0);
        self.dispatch(UiCommand::DownloadMedia { chat, message_id });
        true
    }

    pub fn open_reaction_picker(&mut self, chat: ChatId, message_id: MessageId) {
        self.reaction_details_for = None;
        self.reaction_picker_expanded = false;
        self.reaction_emoji_search = TextEdit::default();
        self.reaction_emoji_category = 0;
        self.reaction_picker_for = Some((chat, message_id));
    }

    pub fn close_reaction_picker(&mut self) {
        self.reaction_picker_for = None;
        self.reaction_picker_expanded = false;
        self.reaction_emoji_search = TextEdit::default();
        self.reaction_emoji_category = 0;
    }

    pub fn open_reaction_details(
        &mut self,
        chat: ChatId,
        message_id: MessageId,
        emoji: Option<String>,
    ) {
        self.close_reaction_picker();
        self.reaction_details_for = Some((chat, message_id, emoji));
    }

    pub fn close_reaction_details(&mut self) {
        self.reaction_details_for = None;
    }

    pub fn prepare_for_send(&mut self, chat: &ChatId) {
        self.manually_marked_unread.remove(chat);
        if let Some(summary) = self.chats.iter_mut().find(|c| &c.id == chat)
            && summary.unread_count > 0
        {
            summary.unread_count = 0;
            self.dispatch(UiCommand::MarkRead { chat: chat.clone() });
        }
        self.pending_around = None;
        if self.viewing_around.remove(chat) {
            self.dispatch(UiCommand::LoadMessages {
                chat: chat.clone(),
                before: None,
                limit: DEFAULT_MESSAGE_PAGE_SIZE,
            });
        }
        self.pending_scroll_bottom = true;
    }

    fn prefetch_top_chats(&mut self) {
        let wanted: Vec<ChatId> = self
            .chats
            .iter()
            .filter(|c| !c.archived)
            .take(PREFETCH_CHATS)
            .filter(|c| !self.history_loaded.contains(&c.id))
            .filter(|c| !self.history_prefetched.contains(&c.id))
            .map(|c| c.id.clone())
            .collect();
        for chat in wanted {
            self.history_prefetched.insert(chat.clone());
            self.dispatch(UiCommand::LoadMessages {
                chat,
                before: None,
                limit: DEFAULT_MESSAGE_PAGE_SIZE,
            });
        }
    }

    pub fn invalidate_message_targets(&mut self, chat: &ChatId, id: Option<&MessageId>) {
        if let Some(id) = id {
            if self
                .reaction_picker_for
                .as_ref()
                .is_some_and(|(c, m)| c == chat && m == id)
            {
                self.close_reaction_picker();
            }
            if self
                .reaction_details_for
                .as_ref()
                .is_some_and(|(c, m, _)| c == chat && m == id)
            {
                self.close_reaction_details();
            }
        }
        let edit_matches = self
            .editing_message
            .as_ref()
            .is_some_and(|(c, m)| c == chat && id.is_none_or(|target| m == target));
        if edit_matches {
            self.cancel_edit_preserving_draft();
            self.push_toast("Edited message is no longer available", false);
        }
        let reply_matches = self.active_chat.as_ref() == Some(chat)
            && self
                .reply_to
                .as_ref()
                .is_some_and(|q| id.is_none_or(|target| &q.message_id == target));
        if reply_matches {
            self.reply_to = None;
        }
        let stashed_reply_matches = self.active_chat.as_ref() == Some(chat)
            && self
                .stashed_reply_for_edit
                .as_ref()
                .is_some_and(|q| id.is_none_or(|target| &q.message_id == target));
        if stashed_reply_matches {
            self.stashed_reply_for_edit = None;
        }
    }

    fn note_own_from_messages(&mut self, messages: &[MessageItem]) {
        if self.own_user_id.is_none()
            && let Some(id) = messages
                .iter()
                .find(|m| m.outgoing && !m.sender_id.as_str().is_empty())
                .map(|m| m.sender_id.clone())
        {
            self.own_user_id = Some(id);
        }
    }

    pub fn cancel_edit_preserving_draft(&mut self) {
        if self.editing_message.take().is_some() {
            let restored = self.stashed_draft_for_edit.take().unwrap_or_default();
            self.composer_draft = TextEdit::new(restored);
            let stashed_reply = self.stashed_reply_for_edit.take();
            if self.reply_to.is_none() {
                self.reply_to = stashed_reply;
            }
        }
    }

    pub fn selection_active_for(&self, chat: &ChatId) -> bool {
        self.selected_messages
            .as_ref()
            .is_some_and(|(selected_chat, _)| selected_chat == chat)
    }

    pub fn is_message_selected(&self, chat: &ChatId, id: &MessageId) -> bool {
        self.selected_messages
            .as_ref()
            .is_some_and(|(selected_chat, selected)| {
                selected_chat == chat && selected.contains(id)
            })
    }

    pub fn begin_message_selection(&mut self, chat: &ChatId, id: &MessageId) -> bool {
        if !self
            .message(chat, id)
            .is_some_and(message_selectable)
        {
            return false;
        }
        self.selected_messages = Some((chat.clone(), HashSet::from([id.clone()])));
        true
    }

    pub fn toggle_message_selection(&mut self, chat: &ChatId, id: &MessageId) {
        if !self.message(chat, id).is_some_and(message_selectable) {
            return;
        }
        if !self.selection_active_for(chat) {
            self.selected_messages = Some((chat.clone(), HashSet::new()));
        }
        if let Some((_, selected)) = self.selected_messages.as_mut()
            && !selected.remove(id)
        {
            selected.insert(id.clone());
        }
    }

    pub fn cancel_message_selection(&mut self) {
        self.selected_messages = None;
    }

    pub fn selected_message_ids_in_order(&self, chat: &ChatId) -> Vec<MessageId> {
        let Some((selected_chat, selected)) = self.selected_messages.as_ref() else {
            return Vec::new();
        };
        if selected_chat != chat || selected.is_empty() {
            return Vec::new();
        }
        let mut ids: Vec<MessageId> = self
            .messages
            .get(chat)
            .map(|list| {
                list.iter()
                    .filter(|msg| selected.contains(&msg.id) && !msg.deleted)
                    .map(|msg| msg.id.clone())
                    .collect()
            })
            .unwrap_or_default();
        if ids.len() < selected.len() {
            let mut remaining: Vec<MessageId> = selected
                .iter()
                .filter(|id| !ids.contains(id))
                .filter(|id| {
                    self.message(chat, id)
                        .is_some_and(|msg| !msg.deleted)
                })
                .cloned()
                .collect();
            remaining.sort();
            ids.extend(remaining);
        }
        ids
    }

    pub fn selected_should_star(&self, chat: &ChatId) -> bool {
        self.selected_message_ids_in_order(chat)
            .iter()
            .any(|id| self.message(chat, id).is_some_and(|msg| !msg.starred))
    }

    pub fn toggle_selected_stars(&mut self, chat: &ChatId) -> bool {
        let ids = self.selected_message_ids_in_order(chat);
        if ids.is_empty() {
            return false;
        }
        let starred = ids
            .iter()
            .any(|id| self.message(chat, id).is_some_and(|msg| !msg.starred));
        for id in &ids {
            if let Some(msg) = self.message_mut(chat, id) {
                msg.starred = starred;
            }
            self.dispatch(UiCommand::SetStarred {
                chat: chat.clone(),
                message_id: id.clone(),
                starred,
            });
        }
        true
    }

    pub fn selected_can_delete_for_everyone(&self, chat: &ChatId) -> bool {
        let Some((selected_chat, selected)) = self.selected_messages.as_ref() else {
            return false;
        };
        if selected_chat != chat || selected.is_empty() {
            return false;
        }
        let admin = self.is_own_user_group_admin(chat);
        selected.iter().all(|id| {
            self.message(chat, id).is_some_and(|msg| {
                !msg.deleted && (msg.outgoing || admin)
            })
        })
    }

    pub fn request_delete_selected_for_everyone(&mut self, chat: &ChatId) -> bool {
        if !self.selected_can_delete_for_everyone(chat) {
            return false;
        }
        let ids = self.selected_message_ids_in_order(chat);
        if ids.is_empty() {
            return false;
        }
        self.confirm_bulk_delete_for_everyone = Some((chat.clone(), ids));
        true
    }

    pub fn confirm_delete_selected_for_everyone(&mut self) -> bool {
        let Some((chat, ids)) = self.confirm_bulk_delete_for_everyone.take() else {
            return false;
        };
        for message_id in ids {
            self.dispatch(UiCommand::DeleteMessage {
                chat: chat.clone(),
                message_id,
                for_everyone: true,
            });
        }
        if self.selection_active_for(&chat) {
            self.selected_messages = None;
        }
        true
    }

    pub fn delete_selected_for_me(&mut self, chat: &ChatId) -> bool {
        let ids = self.selected_message_ids_in_order(chat);
        if ids.is_empty() {
            return false;
        }
        for message_id in ids {
            self.dispatch(UiCommand::DeleteMessage {
                chat: chat.clone(),
                message_id,
                for_everyone: false,
            });
        }
        self.cancel_message_selection();
        true
    }

    pub fn is_group_chat(&self, chat: &ChatId) -> bool {
        self.chats
            .iter()
            .find(|summary| &summary.id == chat)
            .map_or_else(
                || chat.as_str().ends_with("@g.us"),
                |summary| summary.kind == crate::domain::ChatKind::Group,
            )
    }

    pub fn is_own_user_group_admin(&self, chat: &ChatId) -> bool {
        let Some(own) = self.own_user_id.as_ref() else {
            return false;
        };
        self.group_info.get(chat).is_some_and(|group| {
            group.participants.iter().any(|participant| {
                &participant.id == own
                    && (participant.is_admin || participant.is_super_admin)
            })
        })
    }

    pub fn start_private_reply(&mut self, chat: &ChatId, id: &MessageId) -> bool {
        let Some(msg) = self
            .message(chat, id)
            .filter(|msg| !msg.deleted && !msg.outgoing)
            .cloned()
        else {
            return false;
        };
        let target_chat = ChatId::new(msg.sender_id.0.clone());
        if &target_chat == chat {
            return false;
        }
        let mut quote = QuotedMessage::from_message(&msg, msg.sender_name.clone());
        quote.remote_jid = Some(chat.clone());
        if !self.chats.iter().any(|summary| summary.id == target_chat) {
            let contact = self.contacts.get(&msg.sender_id).cloned();
            let participant_name = self
                .group_info
                .get(chat)
                .and_then(|group| {
                    group
                        .participants
                        .iter()
                        .find(|participant| participant.id == msg.sender_id)
                        .and_then(|participant| participant.name.clone())
                })
                .filter(|name| !name.trim().is_empty());
            let title = contact
                .as_ref()
                .map(ContactInfo::display_name)
                .filter(|name| !name.trim().is_empty())
                .or(participant_name)
                .or_else(|| {
                    (!msg.sender_name.trim().is_empty()).then(|| msg.sender_name.clone())
                })
                .unwrap_or_else(|| {
                    target_chat
                        .as_str()
                        .split('@')
                        .next()
                        .unwrap_or("")
                        .to_owned()
                });
            let initials = crate::ui::widgets::initials_of(&title);
            let avatar_path = contact.and_then(|contact| contact.avatar_path);
            self.chats.push(ChatSummary {
                id: target_chat.clone(),
                kind: crate::domain::ChatKind::Direct,
                title,
                avatar_path,
                initials,
                last_message_preview: String::new(),
                last_sender: None,
                last_media: None,
                last_message_ts: 0,
                last_message_outgoing: false,
                last_receipt: None,
                unread_count: 0,
                pinned: false,
                muted_until: None,
                archived: false,
                typing_users: Vec::new(),
                ephemeral_expiration: 0,
                pinned_message_id: None,
                pinned_until: None,
                favorite: false,
                locked: false,
                label_ids: Vec::new(),
            });
            self.sort_chats();
        }
        self.select_chat(target_chat);
        self.reply_to = Some(quote);
        self.composer_draft.focused = true;
        self.pending_focus_composer = true;
        true
    }

    pub fn open_message_info(&mut self, chat: &ChatId, message_id: &MessageId) {
        self.message_info = Some(MessageInfoState {
            chat: chat.clone(),
            message_id: message_id.clone(),
            receipts: Vec::new(),
            loaded: false,
        });
        self.dispatch(UiCommand::LoadMessageInfo {
            chat: chat.clone(),
            message_id: message_id.clone(),
        });
    }

    pub fn close_message_info(&mut self) {
        self.message_info = None;
    }

    pub fn clear_pending_attachments(&mut self) -> bool {
        if self.pending_attachments.is_empty() {
            return false;
        }
        self.selected_attachment = None;
        for attachment in self.pending_attachments.drain(..) {
            if attachment.temp_file {
                let _ = std::fs::remove_file(&attachment.path);
            }
        }
        true
    }

    pub fn sync_selected_attachment_caption(&mut self) {
        if self.editing_message.is_some() {
            return;
        }
        let Some(index) = self.selected_attachment else {
            return;
        };
        if let Some(attachment) = self.pending_attachments.get_mut(index) {
            attachment.caption = self.composer_draft.text.clone();
        }
    }

    pub fn select_attachment(&mut self, index: usize) -> bool {
        if index >= self.pending_attachments.len() {
            return false;
        }
        if self.selected_attachment == Some(index) {
            return false;
        }
        self.sync_selected_attachment_caption();
        self.selected_attachment = Some(index);
        if self.editing_message.is_none() {
            let caption = self.pending_attachments[index].caption.clone();
            self.composer_draft = TextEdit::new(caption);
            self.pending_focus_composer = true;
        }
        true
    }

    pub fn toggle_attachment_hd(&mut self, index: usize) {
        if let Some(attachment) = self.pending_attachments.get_mut(index) {
            attachment.hd = !attachment.hd;
        }
    }

    pub fn toggle_attachment_document(&mut self, index: usize) {
        if let Some(attachment) = self.pending_attachments.get_mut(index) {
            attachment.send_as_document = !attachment.send_as_document;
        }
    }

    pub fn remove_pending_attachment(&mut self, index: usize) {
        if index >= self.pending_attachments.len() {
            return;
        }
        self.sync_selected_attachment_caption();
        let removed = self.pending_attachments.remove(index);
        if removed.temp_file {
            let _ = std::fs::remove_file(&removed.path);
        }
        match self.selected_attachment {
            Some(selected) if selected == index => {
                if self.pending_attachments.is_empty() {
                    self.selected_attachment = None;
                } else {
                    let next = index.min(self.pending_attachments.len() - 1);
                    self.selected_attachment = Some(next);
                    if self.editing_message.is_none() {
                        self.composer_draft =
                            TextEdit::new(self.pending_attachments[next].caption.clone());
                    }
                }
            }
            Some(selected) if selected > index => {
                self.selected_attachment = Some(selected - 1);
            }
            _ => {}
        }
    }

    pub fn select_composer_picker_tab(&mut self, tab: ComposerPickerTab) {
        self.composer_picker_tab = tab;
        if tab == ComposerPickerTab::Stickers && !self.stickers_loaded {
            self.dispatch(UiCommand::LoadStickers);
        }
    }

    pub fn has_chat_lock_passcode(&self) -> bool {
        self.settings.chat_lock_passcode_hash.is_some()
            && self.settings.chat_lock_passcode_salt.is_some()
    }

    pub fn locked_chats_accessible(&self) -> bool {
        !self.has_chat_lock_passcode() || self.locked_chats_unlocked
    }

    pub fn try_unlock_locked_chats(&mut self, passcode: &str) -> bool {
        let verified = match (
            self.settings.chat_lock_passcode_hash.as_deref(),
            self.settings.chat_lock_passcode_salt.as_deref(),
        ) {
            (Some(hash), Some(salt)) => {
                crate::domain::verify_chat_lock_passcode(passcode, hash, salt)
            }
            _ => true,
        };
        if verified {
            self.locked_chats_unlocked = true;
            self.lock_gate_error = None;
            self.lock_gate_input = TextEdit::default();
        } else {
            self.locked_chats_unlocked = false;
            self.lock_gate_error = Some("Incorrect passcode".into());
            self.lock_gate_input = TextEdit::default();
        }
        verified
    }

    pub fn has_blocking_modal(&self) -> bool {
        self.manage_labels_open
            || self.chat_labels_dialog.is_some()
            || self.passcode_dialog.is_some()
            || self.settings_open
            || self.own_profile_open
            || self.new_chat_open
            || self.starred_open
            || self.gallery.is_some()
            || self.security_code.is_some()
            || self.confirm_block_user.is_some()
            || self.report_dialog.is_some()
            || self.confirm_delete_chat.is_some()
            || self.confirm_clear_chat.is_some()
            || self.confirm_delete_for_everyone.is_some()
            || self.confirm_bulk_delete_for_everyone.is_some()
            || self.message_info.is_some()
            || self.pin_picker_for.is_some()
            || self.forward_dialog.is_some()
            || self.lightbox.is_some()
            || self.video_lightbox.is_some()
            || self.create_poll_dialog.is_some()
            || self.create_event_dialog.is_some()
            || self.create_contact_dialog.is_some()
            || self.create_group_dialog.is_some()
            || self.join_group_dialog.is_some()
            || self.create_community_dialog.is_some()
            || self.confirm_deactivate_community.is_some()
            || self.create_subgroup_dialog.is_some()
            || self.link_subgroup_dialog.is_some()
            || self.comments_dialog.is_some()
            || self.add_participants_dialog.is_some()
            || self.confirm_leave_group.is_some()
            || self.participant_menu.is_some()
            || self.status_viewer.is_some()
            || self.status_post_dialog.is_some()
            || self.channel_join_dialog.is_some()
            || self.channel_editor_dialog.is_some()
            || self.channel_poll_dialog.is_some()
            || self.confirm_leave_channel.is_some()
            || self.confirm_delete_channel.is_some()
            || self.confirm_clear_calls
            || self.call_link_dialog.is_some()
    }

    pub fn open_gallery(&mut self, chat: ChatId) {
        let cached = self.gallery_cache.get(&chat).cloned();
        let loading = cached.is_none();
        self.gallery = Some(ChatGalleryState {
            chat: chat.clone(),
            tab: GalleryTab::Media,
            messages: cached.unwrap_or_default(),
            loading,
        });
        self.dispatch(UiCommand::LoadChatGallery {
            chat,
            limit: crate::ui::gallery::GALLERY_LIMIT,
        });
    }

    pub fn close_gallery(&mut self) {
        self.gallery = None;
    }

    pub fn select_gallery_tab(&mut self, tab: GalleryTab) {
        if let Some(gallery) = &mut self.gallery {
            gallery.tab = tab;
        }
    }

    pub fn request_gallery_download(&mut self, chat: &ChatId, message_id: &MessageId) -> bool {
        let Some(message) = self
            .gallery
            .as_mut()
            .and_then(|gallery| {
                (gallery.chat == *chat)
                    .then(|| gallery.messages.iter_mut().find(|m| &m.id == message_id))
                    .flatten()
            })
        else {
            return false;
        };
        let Some(media) = message.kind.media_mut() else {
            return false;
        };
        if matches!(media.status, MediaStatus::Downloading(_)) {
            return false;
        }
        media.status = MediaStatus::Downloading(0.0);
        self.dispatch(UiCommand::DownloadMedia {
            chat: chat.clone(),
            message_id: message_id.clone(),
        });
        true
    }

    pub fn open_security_code(&mut self, user: UserId, name: String) {
        self.security_code = Some(SecurityCodeState {
            user: user.clone(),
            name,
            loading: true,
            digits: String::new(),
            qr_data: None,
        });
        self.dispatch(UiCommand::FetchSecurityCode { user });
    }

    pub fn close_security_code(&mut self) {
        self.security_code = None;
    }

    pub fn request_block_contact(&mut self, user: UserId) {
        self.confirm_block_user = Some(user);
    }

    pub fn cancel_block_contact(&mut self) {
        self.confirm_block_user = None;
    }

    pub fn confirm_block_contact(&mut self) {
        if let Some(user) = self.confirm_block_user.take() {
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

    pub fn open_report_dialog(
        &mut self,
        chat: ChatId,
        message_id: Option<MessageId>,
        name: String,
    ) {
        self.report_dialog = Some(ReportSpamState {
            chat,
            message_id,
            block_after: false,
            name,
        });
    }

    pub fn close_report_dialog(&mut self) {
        self.report_dialog = None;
    }

    pub fn toggle_report_block(&mut self) {
        if let Some(dialog) = &mut self.report_dialog {
            dialog.block_after = !dialog.block_after;
        }
    }

    pub fn submit_report_dialog(&mut self) {
        let Some(dialog) = self.report_dialog.take() else {
            return;
        };
        self.dispatch(UiCommand::ReportSpam {
            chat: dialog.chat,
            message_id: dialog.message_id,
            block_after: dialog.block_after,
        });
    }

    pub fn request_jump_to_date(&mut self, chat: ChatId, timestamp: i64) {
        self.pending_around = None;
        self.pending_date_jump = Some(chat.clone());
        self.pending_scroll_bottom = false;
        self.chat_search.date_popover_open = false;
        self.chat_search.date_input = TextEdit::default();
        self.dispatch(UiCommand::JumpToDate { chat, timestamp });
    }

    pub fn toggle_poll_votes(&mut self, chat: &ChatId, message_id: &MessageId) {
        let key = (chat.clone(), message_id.clone());
        if !self.poll_votes_open.remove(&key) {
            self.poll_votes_open.insert(key);
        }
    }

    pub fn open_new_chat(&mut self) {
        self.new_chat_open = true;
        self.new_chat_query = TextEdit::default();
        self.new_chat_query.focused = true;
        self.dispatch(UiCommand::LoadContacts);
    }

    pub fn close_new_chat(&mut self) {
        self.new_chat_open = false;
        self.new_chat_query = TextEdit::default();
    }

    pub fn open_starred(&mut self, chat: Option<ChatId>) {
        self.starred_open = true;
        self.starred_chat = chat.clone();
        self.starred_messages.clear();
        self.starred_loading = true;
        self.dispatch(UiCommand::LoadStarredMessages {
            chat,
            limit: crate::ui::starred::STARRED_LIMIT,
        });
    }

    pub fn close_starred(&mut self) {
        self.starred_open = false;
        self.starred_chat = None;
        self.starred_messages.clear();
        self.starred_loading = false;
    }

    pub fn nav_to(&mut self, section: NavSection) {
        self.nav_section = section;
        if section == NavSection::Calls {
            self.missed_calls_unseen = false;
            self.dispatch(UiCommand::LoadCallLogs);
        } else if section == NavSection::Communities {
            self.dispatch(UiCommand::LoadCommunities);
        } else if section == NavSection::Status {
            self.dispatch(UiCommand::LoadStatuses);
        } else if section == NavSection::Channels
            && !self.channels_loaded
            && !self.channels_loading
        {
            self.request_channels();
        }
    }

    pub fn select_call(&mut self, call_id: String) {
        self.selected_call = Some(call_id);
    }

    pub fn selected_call_record(&self) -> Option<&CallRecord> {
        let selected = self.selected_call.as_deref()?;
        self.calls
            .iter()
            .find(|call| call.call_id == selected)
    }

    pub fn filtered_calls(&self) -> Vec<&CallRecord> {
        let mut calls: Vec<&CallRecord> = self
            .calls
            .iter()
            .filter(|call| self.call_filter.matches(call))
            .collect();
        calls.sort_by(|a, b| {
            b.started_at
                .cmp(&a.started_at)
                .then_with(|| a.call_id.cmp(&b.call_id))
        });
        calls
    }

    pub fn message_call_peer(&mut self, chat_id: ChatId) {
        self.nav_section = NavSection::Chats;
        if matches!(self.filter, ChatFilter::Archived | ChatFilter::Locked) {
            self.locked_chats_unlocked = false;
            self.filter = ChatFilter::All;
            self.dispatch(UiCommand::LoadChats {
                filter: ChatFilter::All,
            });
        }
        self.select_chat(chat_id);
    }

    pub fn request_clear_call_logs(&mut self) {
        self.confirm_clear_calls = true;
    }

    pub fn cancel_clear_call_logs(&mut self) {
        self.confirm_clear_calls = false;
    }

    pub fn silence_incoming_call(&mut self) {
        let Some(alert) = self.incoming_call.take() else {
            return;
        };
        self.dispatch(UiCommand::SilenceIncomingCall {
            call_id: alert.call_id,
        });
    }

    pub fn decline_incoming_call(&mut self) {
        let Some(alert) = self.incoming_call.take() else {
            return;
        };
        self.dispatch(UiCommand::DeclineIncomingCall {
            call_id: alert.call_id,
        });
    }

    pub fn remove_call_log(&mut self, call_id: String) {
        if self.selected_call.as_deref() == Some(call_id.as_str()) {
            self.selected_call = None;
        }
        self.dispatch(UiCommand::DeleteCallLog { call_id });
    }

    pub fn status_unviewed_count(&self) -> usize {
        self.statuses
            .iter()
            .filter(|group| !group.is_own && !group.muted)
            .map(|group| group.unviewed_count)
            .sum()
    }

    pub fn current_status(&self) -> Option<(&StatusAuthorGroup, &StatusItem)> {
        let viewer = self.status_viewer.as_ref()?;
        let group = self.statuses.iter().find(|group| group.author == viewer.author)?;
        let item = group.items.get(viewer.item_index)?;
        Some((group, item))
    }

    pub fn status_viewer_duration(&self) -> f64 {
        match self.current_status().map(|(_, item)| &item.content) {
            Some(StatusContent::Text { .. }) => STATUS_VIEWER_TEXT_SECS,
            Some(StatusContent::Image { .. }) => STATUS_VIEWER_IMAGE_SECS,
            Some(StatusContent::Video { duration_secs, .. }) => duration_secs
                .map(|secs| f64::from(secs).clamp(5.0, 30.0))
                .unwrap_or(STATUS_VIEWER_VIDEO_SECS),
            None => STATUS_VIEWER_TEXT_SECS,
        }
    }

    pub fn reset_status_viewer_timing(&mut self) {
        self.status_viewer_progress = 0.0;
        self.status_viewer_elapsed = 0.0;
        self.status_viewer_last_tick = None;
    }

    pub fn ensure_status_media_download(&mut self) -> bool {
        let Some((author, index)) = self
            .status_viewer
            .as_ref()
            .map(|viewer| (viewer.author.clone(), viewer.item_index))
        else {
            return false;
        };
        let id = {
            let Some(item) = self
                .statuses
                .iter_mut()
                .find(|group| group.author == author)
                .and_then(|group| group.items.get_mut(index))
            else {
                return false;
            };
            let Some(media) = item.content.media_mut() else {
                return false;
            };
            if matches!(media.status, MediaStatus::NotDownloaded) {
                media.status = MediaStatus::Downloading(0.0);
                Some(item.id.clone())
            } else {
                None
            }
        };
        if let Some(id) = id {
            self.dispatch(UiCommand::DownloadStatusMedia { id });
            true
        } else {
            false
        }
    }

    pub fn poll_status_viewer(&mut self, now: f64, tx: &mut Tx) -> bool {
        if self.status_viewer.is_none() {
            let had_timing = self.status_viewer_progress != 0.0
                || self.status_viewer_elapsed != 0.0
                || self.status_viewer_last_tick.is_some();
            self.reset_status_viewer_timing();
            tx.cancel_wake(STATUS_VIEWER_WAKE_KEY);
            return had_timing;
        }
        if self
            .status_viewer
            .as_ref()
            .is_some_and(|viewer| viewer.paused)
        {
            self.status_viewer_last_tick = None;
            tx.cancel_wake(STATUS_VIEWER_WAKE_KEY);
            return false;
        }
        let duration = self.status_viewer_duration().max(0.1);
        if let Some(last) = self.status_viewer_last_tick {
            self.status_viewer_elapsed += (now - last).max(0.0);
        }
        self.status_viewer_last_tick = Some(now);
        let progress = (self.status_viewer_elapsed / duration).clamp(0.0, 1.0) as f32;
        let mut changed = false;
        if (progress - self.status_viewer_progress).abs() > 0.001 {
            self.status_viewer_progress = progress;
            changed = true;
        }
        if self.status_viewer_elapsed >= duration {
            crate::ui::status::viewer_next(self);
            self.reset_status_viewer_timing();
            return true;
        }
        let remaining = (duration - self.status_viewer_elapsed).max(0.05);
        tx.wake_at_key(STATUS_VIEWER_WAKE_KEY, now + remaining);
        changed
    }

    pub fn request_channels(&mut self) {
        self.channels_loading = true;
        self.dispatch(UiCommand::LoadChannels);
    }

    pub fn select_channel(&mut self, channel: ChatId) {
        self.selected_channel = Some(channel.clone());
        self.channel_draft = TextEdit::default();
        self.channel_loading_older.remove(&channel);
        self.channel_loading_posts.insert(channel.clone());
        self.dispatch(UiCommand::LoadChannelPosts {
            channel: channel.clone(),
            before_server_id: None,
        });
        self.dispatch(UiCommand::SubscribeChannelLive { channel });
    }

    pub fn channel_oldest_server_id(&self, channel: &ChatId) -> Option<u64> {
        self.channel_posts
            .get(channel)
            .and_then(|posts| posts.iter().map(|post| post.server_id).min())
    }

    pub fn selected_channel_summary(&self) -> Option<&ChannelSummary> {
        let id = self.selected_channel.as_ref()?;
        self.channels.iter().find(|channel| &channel.id == id)
    }

    pub fn set_channel_muted_local(&mut self, channel: &ChatId, muted: bool) {
        if let Some(summary) = self.channels.iter_mut().find(|summary| &summary.id == channel) {
            summary.muted = muted;
        }
    }

    pub fn toggle_channel_reaction(&mut self, channel: ChatId, server_id: u64, emoji: &str) {
        let mut outgoing = emoji.to_owned();
        if let Some(post) = self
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

    pub fn go_to_chats(&mut self) {
        self.nav_section = NavSection::Chats;
        if matches!(self.filter, ChatFilter::Archived | ChatFilter::Locked) {
            self.locked_chats_unlocked = false;
            self.filter = ChatFilter::All;
            self.dispatch(UiCommand::LoadChats {
                filter: ChatFilter::All,
            });
        }
    }

    pub fn toggle_archived_chats(&mut self) {
        self.nav_section = NavSection::Chats;
        self.locked_chats_unlocked = false;
        let filter = if self.filter == ChatFilter::Archived {
            ChatFilter::All
        } else {
            ChatFilter::Archived
        };
        self.filter = filter.clone();
        self.dispatch(UiCommand::LoadChats { filter });
    }

    pub fn select_community(&mut self, community: ChatId) {
        self.selected_community = Some(community.clone());
        self.dispatch(UiCommand::LoadCommunitySubgroups { community });
    }

    pub fn open_community_chat(&mut self, chat: ChatId) {
        self.nav_section = NavSection::Chats;
        self.select_chat(chat);
    }

    pub fn open_create_community(&mut self) {
        let mut name = TextEdit::default();
        name.focused = true;
        self.create_community_dialog = Some(CreateCommunityDialogState {
            name,
            description: TextEdit::default(),
            create_general_chat: true,
        });
    }

    pub fn close_create_community(&mut self) {
        self.create_community_dialog = None;
    }

    pub fn submit_create_community(&mut self) {
        let Some(dialog) = self.create_community_dialog.as_ref() else {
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
        self.create_community_dialog = None;
        self.dispatch(UiCommand::CreateCommunity {
            name,
            description,
            create_general_chat,
        });
    }

    pub fn request_deactivate_community(&mut self, community: ChatId) {
        self.confirm_deactivate_community = Some(community);
    }

    pub fn cancel_deactivate_community(&mut self) {
        self.confirm_deactivate_community = None;
    }

    pub fn confirm_deactivate_community(&mut self) {
        let Some(community) = self.confirm_deactivate_community.take() else {
            return;
        };
        if self.selected_community.as_ref() == Some(&community) {
            self.selected_community = None;
        }
        self.community_subgroups.remove(&community);
        self.dispatch(UiCommand::DeactivateCommunity { community });
    }

    pub fn open_create_subgroup(&mut self, community: ChatId) {
        let mut name = TextEdit::default();
        name.focused = true;
        self.create_subgroup_dialog = Some(CreateSubgroupDialogState {
            community,
            name,
            query: TextEdit::default(),
            selected: HashSet::new(),
        });
        self.dispatch(UiCommand::LoadContacts);
    }

    pub fn close_create_subgroup(&mut self) {
        self.create_subgroup_dialog = None;
    }

    pub fn submit_create_subgroup(&mut self) {
        let Some(dialog) = self.create_subgroup_dialog.as_ref() else {
            return;
        };
        let name = dialog.name.text.trim().to_owned();
        if name.is_empty() {
            self.push_toast("Enter a group name", true);
            return;
        }
        let community = dialog.community.clone();
        let mut participants: Vec<UserId> = self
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
        self.create_subgroup_dialog = None;
        self.dispatch(UiCommand::CreateCommunitySubgroup {
            community,
            name,
            participants,
        });
    }

    pub fn open_link_subgroup(&mut self, community: ChatId) {
        self.link_subgroup_dialog = Some(LinkSubgroupDialogState { community });
    }

    pub fn close_link_subgroup(&mut self) {
        self.link_subgroup_dialog = None;
    }

    pub fn link_subgroup(&mut self, community: ChatId, subgroup: ChatId) {
        self.link_subgroup_dialog = None;
        self.dispatch(UiCommand::LinkCommunitySubgroup { community, subgroup });
    }

    pub fn unlink_subgroup(&mut self, community: ChatId, subgroup: ChatId) {
        self.dispatch(UiCommand::UnlinkCommunitySubgroup { community, subgroup });
    }

    pub fn join_subgroup(&mut self, community: ChatId, subgroup: ChatId) {
        self.dispatch(UiCommand::JoinCommunitySubgroup { community, subgroup });
    }

    pub fn open_comments(&mut self, chat: ChatId, parent_message_id: MessageId) {
        let parent_preview = self
            .message(&chat, &parent_message_id)
            .map(|message| message.kind.preview())
            .unwrap_or_default();
        let mut input = TextEdit::default();
        input.focused = true;
        self.comments_dialog = Some(CommentsDialogState {
            chat: chat.clone(),
            parent_message_id: parent_message_id.clone(),
            parent_preview,
            comments: Vec::new(),
            input,
            loading: true,
        });
        self.dispatch(UiCommand::LoadMessageComments {
            chat,
            parent_message_id,
        });
    }

    pub fn close_comments_dialog(&mut self) {
        self.comments_dialog = None;
    }

    pub fn submit_comment_dialog(&mut self) {
        let Some(dialog) = self.comments_dialog.as_mut() else {
            return;
        };
        let text = dialog.input.text.trim().to_owned();
        if text.is_empty() {
            return;
        }
        let chat = dialog.chat.clone();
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
        self.comment_counts
            .get(&(chat.clone(), message_id.clone()))
            .copied()
            .unwrap_or(0)
    }

    pub fn is_announcement_chat(&self, chat: &ChatId) -> bool {
        self.group_info
            .get(chat)
            .is_some_and(|group| group.is_announcement_group)
            || self
                .communities
                .iter()
                .any(|community| community.announcement_chat_id.as_ref() == Some(chat))
    }

    fn sync_own_profile_inputs(&mut self) {
        let (name, about, emoji) = match &self.own_profile {
            Some(profile) => (
                profile.push_name.clone(),
                profile.about.clone().unwrap_or_default(),
                profile.about_emoji.clone().unwrap_or_default(),
            ),
            None => (String::new(), String::new(), String::new()),
        };
        self.own_profile_name_input = TextEdit::new(name);
        self.own_profile_about_input = TextEdit::new(about);
        self.own_profile_emoji_input = TextEdit::new(emoji);
    }

    pub fn open_own_profile(&mut self) {
        self.own_profile_open = true;
        self.own_profile_dirty = false;
        if self
            .own_profile
            .as_ref()
            .is_none_or(|profile| profile.about_expires_at.is_none())
        {
            self.own_profile_duration = TextStatusDuration::Never;
        }
        self.sync_own_profile_inputs();
        self.dispatch(UiCommand::LoadOwnProfile);
    }

    pub fn close_own_profile(&mut self) {
        self.own_profile_open = false;
        self.own_profile_dirty = false;
    }

    pub fn apply_own_profile(&mut self, profile: OwnProfile) -> bool {
        if self.own_profile.as_ref() == Some(&profile) {
            return false;
        }
        if self.own_user_id.is_none() && profile.user_id.is_some() {
            self.own_user_id = profile.user_id.clone();
        }
        self.own_profile = Some(profile);
        if self.own_profile_open && !self.own_profile_dirty {
            self.sync_own_profile_inputs();
        }
        true
    }

    pub fn mark_own_profile_dirty(&mut self) {
        self.own_profile_dirty = true;
    }

    pub fn submit_own_profile_name(&mut self) {
        let name = self.own_profile_name_input.text.trim().to_owned();
        if name.is_empty() {
            self.push_toast("Enter a display name", true);
            return;
        }
        self.own_profile_dirty = false;
        self.dispatch(UiCommand::SetOwnPushName { name });
    }

    pub fn submit_own_text_status(&mut self) {
        let text = self.own_profile_about_input.text.trim().to_owned();
        let emoji = self.own_profile_emoji_input.text.trim().to_owned();
        let emoji = (!emoji.is_empty()).then_some(emoji);
        if text.is_empty() && emoji.is_none() {
            self.push_toast("Add some text or an emoji for your status", true);
            return;
        }
        let duration_secs = self.own_profile_duration.duration_secs();
        self.own_profile_dirty = false;
        self.dispatch(UiCommand::SetOwnTextStatus {
            text,
            emoji,
            duration_secs,
        });
    }

    pub fn clear_own_text_status(&mut self) {
        self.own_profile_dirty = false;
        self.own_profile_about_input = TextEdit::default();
        self.own_profile_emoji_input = TextEdit::default();
        self.dispatch(UiCommand::ClearOwnTextStatus);
    }

    pub fn submit_own_profile_picture(&mut self, path: PathBuf) {
        self.dispatch(UiCommand::SetOwnProfilePicture { path });
    }

    pub fn remove_own_profile_picture(&mut self) {
        self.dispatch(UiCommand::RemoveOwnProfilePicture);
    }

    pub fn request_clear_chat(&mut self, chat: ChatId) {
        self.confirm_clear_chat = Some(chat);
        self.clear_chat_delete_starred = false;
    }

    pub fn cancel_clear_chat(&mut self) {
        self.confirm_clear_chat = None;
        self.clear_chat_delete_starred = false;
    }

    pub fn request_messages_around(&mut self, chat: ChatId, message_id: MessageId, limit: usize) {
        self.pending_around = Some((chat.clone(), message_id.clone()));
        self.pending_date_jump = None;
        self.pending_scroll_bottom = false;
        self.dispatch(UiCommand::LoadMessagesAround {
            chat,
            message_id,
            limit,
        });
    }

    pub fn stop_audio_playback(&mut self) {
        let previous = self.playing_audio.take();
        self.audio_paused = false;
        self.audio_position_secs = 0.0;
        self.audio_progress = 0.0;
        self.audio_seek = None;
        if let Some((chat, id)) = previous {
            self.finish_view_once_media(&chat, &id);
        }
    }

    pub fn reset_recording_state(&mut self) {
        self.recording_paused = false;
        self.recording_preview_playing = false;
        self.recording_preview_position_secs = 0.0;
        self.recording_preview_progress = 0.0;
    }

    pub fn cancel_voice_recording(&mut self, notify: bool) -> bool {
        if !self.recording_voice {
            return false;
        }
        self.recording_voice = false;
        self.voice_recording_action = VoiceRecordingAction::Cancel;
        self.reset_recording_state();
        if notify {
            self.push_toast("Voice recording cancelled", false);
        }
        true
    }

    fn reset_active_chat_ephemeral(&mut self) {
        self.stashed_draft_for_edit = None;
        self.stashed_reply_for_edit = None;
        self.clear_pending_attachments();
        self.reply_to = None;
        self.selected_messages = None;
        self.confirm_bulk_delete_for_everyone = None;
        self.message_info = None;
        self.editing_message = None;
        self.emoji_picker_open = false;
        self.attach_menu_open = false;
        self.poll_votes_open.clear();
        self.create_poll_dialog = None;
        self.create_event_dialog = None;
        self.create_contact_dialog = None;
        self.composer_picker_tab = ComposerPickerTab::Emoji;
        self.composer_mentions.clear();
        self.mention_index = 0;
        self.mention_dismissed = None;
        self.close_reaction_picker();
        self.close_reaction_details();
        self.context_menu = None;
        self.pin_picker_for = None;
        self.pending_view_once_open = None;
        self.highlighted_message = None;
        self.pending_reveal = None;
        self.pending_around = None;
        self.pending_date_jump = None;
        self.chat_search = ChatSearchState::default();
        self.contact_editing = false;
        self.contact_name_input = TextEdit::default();
        self.group_subject_editing = false;
        self.group_subject_input = TextEdit::default();
        self.group_description_editing = false;
        self.group_description_input = TextEdit::default();
        self.add_participants_dialog = None;
        self.participant_menu = None;
        self.confirm_leave_group = None;
        self.comments_dialog = None;
        self.timeline_at_bottom = true;
        self.timeline_far_from_bottom = false;
        self.unseen_below = 0;
    }

    pub fn mark_active_chat_read(&mut self) -> bool {
        let Some(chat_id) = self.active_chat.clone() else {
            return false;
        };
        if !self.timeline_at_bottom
            || self.viewing_around.contains(&chat_id)
            || self.manually_marked_unread.contains(&chat_id)
        {
            return false;
        }
        let had_unread = self
            .chats
            .iter_mut()
            .find(|c| c.id == chat_id)
            .is_some_and(|c| {
                if c.unread_count > 0 {
                    c.unread_count = 0;
                    true
                } else {
                    false
                }
            });
        if had_unread {
            self.dispatch(UiCommand::MarkRead { chat: chat_id });
        }
        had_unread
    }

    pub fn select_chat(&mut self, chat_id: ChatId) {
        self.manually_marked_unread.remove(&chat_id);
        if self.active_chat.as_ref() == Some(&chat_id) {
            self.mark_active_chat_read();
            self.pending_focus_composer = true;
            return;
        }
        self.cancel_voice_recording(true);
        if let Some(prev) = self.active_chat.take() {
            if self.editing_message.is_some() {
                if let Some(stashed) = self.stashed_draft_for_edit.take() {
                    if stashed.is_empty() {
                        self.drafts.remove(&prev);
                    } else {
                        self.drafts.insert(prev.clone(), stashed);
                    }
                }
            } else if self.composer_draft.text.is_empty() {
                self.drafts.remove(&prev);
            } else {
                self.drafts
                    .insert(prev.clone(), self.composer_draft.text.clone());
            }
            if self.typing_sent_for.as_ref() == Some(&prev) {
                self.typing_sent_for = None;
                self.typing_last_edit = None;
                self.typing_last_sent = None;
                self.dispatch(UiCommand::SetTyping {
                    chat: prev,
                    state: PresenceState::Available,
                });
            }
        }

        let restored = self.drafts.get(&chat_id).cloned().unwrap_or_default();
        self.composer_draft = TextEdit::new(restored);
        self.reset_active_chat_ephemeral();
        self.pending_scroll_bottom = true;
        self.pending_focus_composer = true;
        self.stop_audio_playback();
        self.close_video_lightbox();
        self.active_chat = Some(chat_id.clone());

        let mut dispatched_read = false;
        if let Some(chat) = self.chats.iter_mut().find(|c| c.id == chat_id) {
            if chat.unread_count > 0 {
                chat.unread_count = 0;
                dispatched_read = true;
                self.dispatch(UiCommand::MarkRead {
                    chat: chat_id.clone(),
                });
            }
        } else {
            dispatched_read = true;
            self.dispatch(UiCommand::MarkRead {
                chat: chat_id.clone(),
            });
        }
        let _ = dispatched_read;

        self.dispatch(UiCommand::OpenChat {
            chat: chat_id.clone(),
        });

        if self.info_drawer_open {
            if self.is_active_chat_group() {
                self.dispatch(UiCommand::FetchGroupInfo {
                    chat: chat_id.clone(),
                });
            } else {
                self.dispatch(UiCommand::FetchContactInfo {
                    user: UserId::new(chat_id.as_str()),
                });
            }
            self.request_gallery_preview(&chat_id);
        }

        if !self.history_loaded.contains(&chat_id) || self.viewing_around.contains(&chat_id) {
            self.viewing_around.remove(&chat_id);
            self.dispatch(UiCommand::LoadMessages {
                chat: chat_id,
                before: None,
                limit: DEFAULT_MESSAGE_PAGE_SIZE,
            });
        }
        let _ = self.schedule_gif_prefetch();
    }

    pub fn active_chat_summary(&self) -> Option<&ChatSummary> {
        let id = self.active_chat.as_ref()?;
        self.chats.iter().find(|c| &c.id == id)
    }

    pub fn is_active_chat_group(&self) -> bool {
        let Some(chat_id) = self.active_chat.as_ref() else {
            return false;
        };
        self.active_chat_summary()
            .map_or(chat_id.as_str().ends_with("@g.us"), |c| {
                c.kind == crate::domain::ChatKind::Group
            })
    }

    pub fn chat_mut(&mut self, chat_id: &ChatId) -> Option<&mut ChatSummary> {
        let index = self.chats.iter().position(|c| &c.id == chat_id)?;
        self.bump_chats_version();
        self.chats.get_mut(index)
    }

    pub fn sort_chats(&mut self) {
        if !self.chats.is_sorted_by(|a, b| a.sort_key() <= b.sort_key()) {
            self.chats.sort_by(|a, b| a.sort_key().cmp(&b.sort_key()));
            self.bump_chats_version();
        }
    }

    pub(crate) fn bump_chats_version(&mut self) {
        self.chats_version = self.chats_version.wrapping_add(1);
    }

    fn bump_messages_version(&mut self, chat: &ChatId) {
        let version = self.messages_version.entry(chat.clone()).or_insert(0);
        *version = version.wrapping_add(1);
    }

    pub fn message(&self, chat_id: &ChatId, id: &MessageId) -> Option<&MessageItem> {
        self.messages.get(chat_id)?.iter().find(|m| &m.id == id)
    }

    pub fn message_mut(&mut self, chat_id: &ChatId, id: &MessageId) -> Option<&mut MessageItem> {
        self.messages
            .get_mut(chat_id)?
            .iter_mut()
            .find(|m| &m.id == id)
    }

    pub fn open_lightbox(&mut self, state: LightboxState) {
        if let Some(previous) = self.lightbox.take()
            && let Some(id) = previous.message_id.as_ref()
        {
            self.finish_view_once_media(&previous.chat_id, id);
        }
        self.lightbox = Some(state);
        self.lightbox_zoom = rune_kit::StageZoom::default();
    }

    pub fn close_lightbox(&mut self) {
        if let Some(previous) = self.lightbox.take()
            && let Some(id) = previous.message_id.as_ref()
        {
            self.finish_view_once_media(&previous.chat_id, id);
        }
        self.lightbox_zoom = rune_kit::StageZoom::default();
    }

    pub fn stop_video_playback(&mut self) {
        self.video_playback.stop();
        if self
            .pending_video_decode
            .as_ref()
            .is_some_and(|pending| pending.purpose == VideoDecodePurpose::Playback)
        {
            self.pending_video_decode = None;
        }
    }

    pub fn close_video_lightbox(&mut self) {
        self.video_lightbox = None;
        self.stop_video_playback();
    }

    fn clear_video_error_for(&mut self, chat_id: &ChatId, message_id: &MessageId) {
        if let Some(lightbox) = self.video_lightbox.as_mut()
            && &lightbox.chat_id == chat_id
            && &lightbox.message_id == message_id
        {
            lightbox.error = None;
        }
    }

    fn set_video_error_for(&mut self, chat_id: &ChatId, message_id: &MessageId, error: String) {
        if let Some(lightbox) = self.video_lightbox.as_mut()
            && &lightbox.chat_id == chat_id
            && &lightbox.message_id == message_id
        {
            lightbox.error = Some(error);
        }
    }

    pub fn open_video_lightbox(&mut self, state: VideoLightboxState) {
        let chat_id = state.chat_id.clone();
        let message_id = state.message_id.clone();
        let path = state.path.clone();
        let is_gif = state.is_gif;
        let active = self.video_playback.is_active_for(&chat_id, &message_id);
        self.video_lightbox = Some(state);
        if active {
            self.clear_video_error_for(&chat_id, &message_id);
            if !self.video_playback.is_playing() {
                self.video_playback.play();
            }
            return;
        }
        self.start_video_playback(chat_id, message_id, path, is_gif);
    }

    pub fn start_video_playback(
        &mut self,
        chat_id: ChatId,
        message_id: MessageId,
        path: PathBuf,
        is_gif: bool,
    ) {
        if self.video_playback.is_active_for(&chat_id, &message_id) {
            self.video_playback.play();
            self.clear_video_error_for(&chat_id, &message_id);
            return;
        }
        if self.pending_video_decode.as_ref().is_some_and(|pending| {
            pending.purpose == VideoDecodePurpose::Playback
                && pending.job.chat_id == chat_id
                && pending.job.message_id == message_id
        }) {
            return;
        }
        self.stop_audio_playback();
        self.video_playback.stop();
        if self
            .pending_video_decode
            .as_ref()
            .is_some_and(|pending| pending.purpose == VideoDecodePurpose::Playback)
        {
            self.pending_video_decode = None;
        }
        if is_gif
            && let Some(animation) = self.inline_gif_cache.animation(&chat_id, &message_id)
        {
            match self.video_playback.load_decoded(
                chat_id.clone(),
                message_id.clone(),
                path,
                true,
                animation.frames,
                None,
            ) {
                Ok(()) => {
                    self.video_playback.set_muted(true);
                    self.video_playback.play();
                    self.clear_video_error_for(&chat_id, &message_id);
                }
                Err(error) => {
                    let message = format!("Couldn't play GIF: {error}");
                    self.push_toast(message.clone(), true);
                    self.set_video_error_for(&chat_id, &message_id, message);
                }
            }
            return;
        }
        let cache_dir = self
            .media_cache_dir
            .clone()
            .unwrap_or_else(std::env::temp_dir);
        let gif_file = is_gif_file(
            self.message(&chat_id, &message_id).and_then(|msg| msg.kind.media()),
            &path,
        );
        let job = VideoDecodeJob {
            chat_id: chat_id.clone(),
            message_id: message_id.clone(),
            path,
            is_gif,
            gif_file,
            cache_dir,
            max_dim: if is_gif || gif_file {
                GIF_MAX_DIM
            } else {
                VIDEO_PREVIEW_MAX_DIM
            },
            max_frames: GIF_MAX_FRAMES,
            fps: VIDEO_PREVIEW_FPS,
            max_secs: VIDEO_PREVIEW_MAX_SECS,
            extract_audio: !is_gif,
        };
        let (tx, rx) = std::sync::mpsc::channel();
        let waker = self
            .video_waker
            .clone()
            .unwrap_or_else(|| std::sync::Arc::new(|| {}));
        match crate::media::spawn_video_decode(waker, job.clone(), tx) {
            Ok(()) => {
                self.pending_video_decode = Some(PendingVideoDecode {
                    purpose: VideoDecodePurpose::Playback,
                    job,
                    rx,
                });
                self.clear_video_error_for(&chat_id, &message_id);
            }
            Err(error) => {
                let message = format!("Couldn't play video: {error}");
                self.push_toast(message.clone(), true);
                self.set_video_error_for(&chat_id, &message_id, message);
            }
        }
    }

    pub fn toggle_inline_video(
        &mut self,
        chat_id: ChatId,
        message_id: MessageId,
        path: PathBuf,
        is_gif: bool,
    ) {
        if self.video_playback.is_active_for(&chat_id, &message_id) {
            self.video_playback.toggle_play();
            return;
        }
        self.start_video_playback(chat_id, message_id, path, is_gif);
    }

    pub fn toggle_video_lightbox_playback(&mut self) {
        let Some(lightbox) = self.video_lightbox.clone() else {
            return;
        };
        if self
            .video_playback
            .is_active_for(&lightbox.chat_id, &lightbox.message_id)
        {
            self.video_playback.toggle_play();
            return;
        }
        let loading_same = self.pending_video_decode.as_ref().is_some_and(|pending| {
            pending.purpose == VideoDecodePurpose::Playback
                && pending.job.chat_id == lightbox.chat_id
                && pending.job.message_id == lightbox.message_id
        });
        if loading_same && lightbox.error.is_none() {
            return;
        }
        self.start_video_playback(
            lightbox.chat_id,
            lightbox.message_id,
            lightbox.path,
            lightbox.is_gif,
        );
    }

    pub fn toggle_video_mute(&mut self) {
        if self.video_playback.status().is_some() {
            self.video_playback.toggle_mute();
        }
    }

    pub fn seek_video(&mut self, fraction: f32) {
        self.video_playback.seek(fraction);
    }

    pub fn video_is_loading(&self, chat_id: &ChatId, message_id: &MessageId) -> bool {
        self.pending_video_decode.as_ref().is_some_and(|pending| {
            pending.purpose == VideoDecodePurpose::Playback
                && &pending.job.chat_id == chat_id
                && &pending.job.message_id == message_id
        })
    }

    pub fn video_lightbox_error(&self) -> Option<&str> {
        self.video_lightbox
            .as_ref()
            .and_then(|lightbox| lightbox.error.as_deref())
    }

    fn apply_video_decode(
        &mut self,
        purpose: VideoDecodePurpose,
        outcome: VideoDecodeOutcome,
    ) -> bool {
        let chat_id = outcome.job.chat_id.clone();
        let message_id = outcome.job.message_id.clone();
        let path = outcome.job.path.clone();
        let job_is_gif = outcome.job.is_gif;
        match outcome.result {
            Ok(DecodedMedia::Animation(animation)) => {
                let first_frame = animation
                    .frames
                    .first()
                    .and_then(|frame| self.video_playback.image_for_frame(frame));
                let frames = animation.frames.clone();
                self.inline_gif_cache.insert(
                    chat_id.clone(),
                    message_id.clone(),
                    animation,
                    first_frame,
                );
                if purpose == VideoDecodePurpose::Playback {
                    match self.video_playback.load_decoded(
                        chat_id.clone(),
                        message_id.clone(),
                        path,
                        job_is_gif,
                        frames,
                        None,
                    ) {
                        Ok(()) => {
                            self.video_playback.set_muted(job_is_gif);
                            self.video_playback.play();
                            self.clear_video_error_for(&chat_id, &message_id);
                        }
                        Err(error) => {
                            let message = format!("Couldn't play GIF: {error}");
                            self.push_toast(message.clone(), true);
                            self.set_video_error_for(&chat_id, &message_id, message);
                        }
                    }
                }
                true
            }
            Ok(DecodedMedia::Video(video)) if job_is_gif => {
                let width = video.width;
                let height = video.height;
                let total_duration_secs = video.duration_secs;
                let (frames, audio) = video.into_parts();
                if let Some(audio) = audio {
                    let _ = std::fs::remove_file(audio);
                }
                let animation = DecodedAnimation {
                    width,
                    height,
                    frames,
                    total_duration_secs,
                };
                let first_frame = animation
                    .frames
                    .first()
                    .and_then(|frame| self.video_playback.image_for_frame(frame));
                let playback_frames = if purpose == VideoDecodePurpose::Playback {
                    animation.frames.clone()
                } else {
                    Vec::new()
                };
                self.inline_gif_cache.insert(
                    chat_id.clone(),
                    message_id.clone(),
                    animation,
                    first_frame,
                );
                if purpose == VideoDecodePurpose::Playback {
                    match self.video_playback.load_decoded(
                        chat_id.clone(),
                        message_id.clone(),
                        path,
                        true,
                        playback_frames,
                        None,
                    ) {
                        Ok(()) => {
                            self.video_playback.set_muted(true);
                            self.video_playback.play();
                            self.clear_video_error_for(&chat_id, &message_id);
                        }
                        Err(error) => {
                            let message = format!("Couldn't play GIF: {error}");
                            self.push_toast(message.clone(), true);
                            self.set_video_error_for(&chat_id, &message_id, message);
                        }
                    }
                }
                true
            }
            Ok(DecodedMedia::Video(video)) => {
                if purpose != VideoDecodePurpose::Playback {
                    return false;
                }
                let has_audio = video.audio_path.is_some();
                let (frames, audio) = video.into_parts();
                match self.video_playback.load_decoded(
                    chat_id.clone(),
                    message_id.clone(),
                    path,
                    false,
                    frames,
                    audio,
                ) {
                    Ok(()) => {
                        self.video_playback.set_muted(!has_audio);
                        self.video_playback.play();
                        self.clear_video_error_for(&chat_id, &message_id);
                        true
                    }
                    Err(error) => {
                        let message = format!("Couldn't play video: {error}");
                        self.push_toast(message.clone(), true);
                        self.set_video_error_for(&chat_id, &message_id, message);
                        true
                    }
                }
            }
            Err(error) => {
                if purpose == VideoDecodePurpose::Playback {
                    let message = format!("Couldn't play video: {error}");
                    self.push_toast(message.clone(), true);
                    self.set_video_error_for(&chat_id, &message_id, message);
                    true
                } else {
                    tracing::debug!(%error, "could not decode media preview");
                    false
                }
            }
        }
    }

    fn poll_video_decode(&mut self) -> bool {
        let state = match self.pending_video_decode.as_ref() {
            None => return false,
            Some(pending) => pending.rx.try_recv(),
        };
        match state {
            Ok(outcome) => {
                let Some(pending) = self.pending_video_decode.take() else {
                    return false;
                };
                self.apply_video_decode(pending.purpose, outcome)
            }
            Err(TryRecvError::Empty) => false,
            Err(TryRecvError::Disconnected) => {
                let Some(pending) = self.pending_video_decode.take() else {
                    return false;
                };
                if pending.purpose == VideoDecodePurpose::Playback {
                    let message = "Couldn't play video: decoding stopped".to_owned();
                    self.push_toast(message.clone(), true);
                    self.set_video_error_for(&pending.job.chat_id, &pending.job.message_id, message);
                    true
                } else {
                    false
                }
            }
        }
    }

    fn schedule_gif_prefetch(&mut self) -> bool {
        if self.pending_video_decode.is_some() {
            return false;
        }
        let Some(chat_id) = self.active_chat.clone() else {
            return false;
        };
        let candidate = {
            let Some(messages) = self.messages.get(&chat_id) else {
                return false;
            };
            messages.iter().find_map(|msg| {
                if msg.deleted || msg.view_once || !msg.kind.is_gif() {
                    return None;
                }
                let media = msg.kind.media()?;
                if media.status != MediaStatus::Ready {
                    return None;
                }
                let path = media.local_path.as_ref()?.clone();
                if !path.is_file() {
                    return None;
                }
                if self.inline_gif_cache.contains(&chat_id, &msg.id)
                    || self
                        .inline_gif_attempted
                        .contains(&(chat_id.clone(), msg.id.clone(), path.clone()))
                    || self.video_playback.is_active_for(&chat_id, &msg.id)
                {
                    return None;
                }
                let gif_file = is_gif_file(Some(media), &path);
                Some((msg.id.clone(), path, gif_file))
            })
        };
        let Some((message_id, path, gif_file)) = candidate else {
            return false;
        };
        self.inline_gif_attempted
            .insert((chat_id.clone(), message_id.clone(), path.clone()));
        let cache_dir = self
            .media_cache_dir
            .clone()
            .unwrap_or_else(std::env::temp_dir);
        let job = VideoDecodeJob {
            chat_id: chat_id.clone(),
            message_id: message_id.clone(),
            path,
            is_gif: true,
            gif_file,
            cache_dir,
            max_dim: GIF_MAX_DIM,
            max_frames: GIF_MAX_FRAMES,
            fps: VIDEO_PREVIEW_FPS,
            max_secs: VIDEO_PREVIEW_MAX_SECS,
            extract_audio: false,
        };
        let (tx, rx) = std::sync::mpsc::channel();
        let waker = self
            .video_waker
            .clone()
            .unwrap_or_else(|| std::sync::Arc::new(|| {}));
        match crate::media::spawn_video_decode(waker, job.clone(), tx) {
            Ok(()) => {
                self.pending_video_decode = Some(PendingVideoDecode {
                    purpose: VideoDecodePurpose::GifPreview,
                    job,
                    rx,
                });
                true
            }
            Err(error) => {
                tracing::debug!(%error, "could not start GIF preview decode");
                false
            }
        }
    }

    pub fn poll_video_playback(&mut self, now: f64, tx: &mut Tx) -> bool {
        let mut changed = self.poll_video_decode();
        changed |= self.schedule_gif_prefetch();
        if self.video_playback.is_playing() {
            let advance = self.video_playback.advance(now);
            changed |= advance.frame_changed || advance.finished;
            if let Some(delay) = advance.next_wake_delay {
                tx.wake_at_key(VIDEO_WAKE_KEY, now + delay);
            } else {
                tx.cancel_wake(VIDEO_WAKE_KEY);
            }
        } else {
            tx.cancel_wake(VIDEO_WAKE_KEY);
        }
        changed
    }

    pub fn active_messages(&self) -> &[MessageItem] {
        self.active_chat
            .as_ref()
            .and_then(|id| self.messages.get(id))
            .map(Vec::as_slice)
            .unwrap_or(&[])
    }

    pub fn filtered_chats(&self) -> Vec<&ChatSummary> {
        let mut list: Vec<&ChatSummary> = self
            .chats
            .iter()
            .filter(|c| self.filter.matches(c))
            .collect();
        list.sort_by(|a, b| a.sort_key().cmp(&b.sort_key()));
        list
    }

    pub fn total_unread(&self) -> u32 {
        let now = crate::ui::format::now_ts();
        self.chats
            .iter()
            .filter(|c| !c.archived && !c.locked && !c.is_muted(now))
            .map(|c| c.unread_count)
            .sum()
    }

    pub fn push_toast(&mut self, message: impl Into<String>, is_error: bool) {
        let id = self.next_toast_id;
        self.next_toast_id = self.next_toast_id.wrapping_add(1);
        let raw = message.into();
        let clamped = if raw.chars().count() > 120 {
            let mut s: String = raw.chars().take(119).collect();
            s.push('…');
            s
        } else {
            raw
        };
        let wrapped = insert_soft_breaks(&clamped, 28);
        self.toasts.push(ToastEntry {
            id,
            message: wrapped,
            is_error,
            created_at: None,
        });
        if self.toasts.len() > 3 {
            self.toasts.remove(0);
        }
    }

    pub fn expire_toasts(&mut self, now: f64, tx: &mut Tx) -> bool {
        if self.toasts.is_empty() {
            tx.cancel_wake(TOAST_WAKE_KEY);
            return false;
        }
        for toast in &mut self.toasts {
            if toast.created_at.is_none() {
                toast.created_at = Some(now);
            }
        }
        let before = self.toasts.len();
        self.toasts
            .retain(|t| now - t.created_at.unwrap_or(now) < TOAST_LIFETIME_SECS);
        let removed = self.toasts.len() != before;
        if let Some(earliest) = self
            .toasts
            .iter()
            .filter_map(|t| t.created_at.map(|at| at + TOAST_LIFETIME_SECS))
            .reduce(f64::min)
        {
            tx.wake_at_key(TOAST_WAKE_KEY, earliest);
        } else {
            tx.cancel_wake(TOAST_WAKE_KEY);
        }
        removed
    }

    pub fn poll_active_call(&mut self, now: f64, tx: &mut Tx) -> bool {
        if let Some(connected_at) = self
            .active_call
            .as_ref()
            .and_then(|call| call.connected_at)
        {
            let elapsed = crate::ui::format::now_ts()
                .saturating_sub(connected_at)
                .max(0) as u64;
            let changed = self.call_elapsed_secs != elapsed;
            self.call_elapsed_secs = elapsed;
            tx.wake_at_key(CALL_TIMER_WAKE_KEY, now + 0.5);
            changed
        } else {
            let had_elapsed = self.call_elapsed_secs != 0;
            self.call_elapsed_secs = 0;
            tx.cancel_wake(CALL_TIMER_WAKE_KEY);
            had_elapsed
        }
    }

    pub fn expire_highlight(&mut self, now: f64, tx: &mut Tx) -> bool {
        let Some(id) = self
            .highlighted_message
            .clone()
            .filter(|_| !self.chat_search.open)
        else {
            self.highlight_since = None;
            tx.cancel_wake(HIGHLIGHT_WAKE_KEY);
            return false;
        };
        let started = match &self.highlight_since {
            Some((held, at)) if *held == id => *at,
            _ => {
                self.highlight_since = Some((id.clone(), now));
                now
            }
        };
        let until = started + HIGHLIGHT_HOLD_SECS;
        if now < until {
            tx.wake_at_key(HIGHLIGHT_WAKE_KEY, until);
            return false;
        }
        self.highlighted_message = None;
        self.highlight_since = None;
        self.highlight_fading = Some(id);
        tx.cancel_wake(HIGHLIGHT_WAKE_KEY);
        true
    }

    pub fn dismiss_toast(&mut self, id: u64) {
        self.toasts.retain(|t| t.id != id);
    }

    pub fn trigger_search(&mut self, query: String, chat: Option<ChatId>) {
        self.search_request_id = self.search_request_id.wrapping_add(1);
        self.global_search_request_id = self.search_request_id;
        self.search_hits.clear();
        let trimmed = query.trim();
        let filter = if chat.is_none() {
            self.search_filter
        } else {
            None
        };
        if trimmed.is_empty() && filter.is_none() {
            self.search_active = false;
            return;
        }
        self.search_active = true;
        self.dispatch(UiCommand::Search {
            request_id: self.global_search_request_id,
            query: trimmed.to_owned(),
            chat,
            filter,
            limit: 40,
        });
    }

    pub fn toggle_search_filter(&mut self, filter: SearchMediaFilter) {
        self.search_filter = if self.search_filter == Some(filter) {
            None
        } else {
            Some(filter)
        };
        self.search_cursor = 0;
        let query = self.search_input.text.clone();
        self.trigger_search(query, None);
    }

    pub fn trigger_chat_search(&mut self) {
        let Some(chat) = self.active_chat.clone() else {
            return;
        };
        self.search_request_id = self.search_request_id.wrapping_add(1);
        self.chat_search.request_id = self.search_request_id;
        self.chat_search.hits.clear();
        self.chat_search.index = 0;
        self.highlighted_message = None;
        self.pending_around = None;
        let trimmed = self.chat_search.query.text.trim().to_owned();
        if trimmed.is_empty() {
            self.chat_search.searching = false;
            return;
        }
        self.chat_search.searching = true;
        self.dispatch(UiCommand::Search {
            request_id: self.chat_search.request_id,
            query: trimmed,
            chat: Some(chat),
            filter: None,
            limit: 60,
        });
    }

    pub fn request_older_messages(&mut self, chat_id: &ChatId) {
        if self.loading_older.contains(chat_id) {
            return;
        }
        if self.has_more.get(chat_id).copied() == Some(false) {
            return;
        }
        let before = self
            .messages
            .get(chat_id)
            .and_then(|list| list.first())
            .map(MessageItem::cursor);
        self.loading_older.insert(chat_id.clone());
        self.dispatch(UiCommand::LoadMessages {
            chat: chat_id.clone(),
            before,
            limit: DEFAULT_MESSAGE_PAGE_SIZE,
        });
    }

    pub fn request_remote_history(&mut self, chat_id: &ChatId) {
        if self.connection != ConnectionState::Connected
            || self.fetching_remote_history.contains(chat_id)
            || self.remote_history_exhausted.contains(chat_id)
        {
            return;
        }
        let Some(oldest) = self
            .messages
            .get(chat_id)
            .and_then(|list| list.first())
            .map(|m| (m.id.clone(), m.outgoing, m.timestamp))
        else {
            return;
        };
        self.fetching_remote_history.insert(chat_id.clone());
        self.dispatch(UiCommand::FetchRemoteHistory {
            chat: chat_id.clone(),
            oldest_id: oldest.0,
            oldest_from_me: oldest.1,
            oldest_timestamp: oldest.2,
            count: DEFAULT_MESSAGE_PAGE_SIZE as u32,
        });
    }

    fn reset_account(&mut self) {
        let old = std::mem::take(self);
        *self = Self {
            settings: old.settings,
            toasts: old.toasts,
            next_toast_id: old.next_toast_id,
            search_request_id: old.search_request_id,
            image_cache: old.image_cache,
            media_cache_dir: old.media_cache_dir,
            window_focused: old.window_focused,
            window_visible: old.window_visible,
            bridge: old.bridge,
            dispatched_commands: old.dispatched_commands,
            ..Self::default()
        };
    }

    pub fn apply_event(&mut self, event: BackendEvent) -> bool {
        match event {
            BackendEvent::ConnectionChanged(state) => {
                let cleared_remote = matches!(
                    state,
                    ConnectionState::Disconnected { .. } | ConnectionState::Unlinked
                ) && !self.fetching_remote_history.is_empty();
                if matches!(
                    state,
                    ConnectionState::Disconnected { .. } | ConnectionState::Unlinked
                ) {
                    self.fetching_remote_history.clear();
                }
                let auth_cleared = matches!(state, ConnectionState::Connected)
                    && !matches!(self.auth, AuthPrompt::None);
                if auth_cleared {
                    self.auth = AuthPrompt::None;
                }
                if self.connection == state && !auth_cleared && !cleared_remote {
                    return false;
                }
                self.connection = state;
                true
            }
            BackendEvent::Auth(prompt) => {
                self.auth = prompt;
                true
            }
            BackendEvent::OwnUserLoaded(user) => {
                let changed = self.own_user_id.as_ref() != Some(&user);
                self.own_user_id = Some(user);
                changed
            }
            BackendEvent::OwnProfileLoaded(profile) => self.apply_own_profile(profile),
            BackendEvent::LoggedOut => {
                self.reset_account();
                true
            }
            BackendEvent::ChatsLoaded { filter, chats } => {
                if filter == ChatFilter::All || self.chats.is_empty() {
                    let archived_keep: Vec<ChatSummary> = self
                        .chats
                        .iter()
                        .filter(|c| {
                            (c.archived || c.locked) && !chats.iter().any(|n| n.id == c.id)
                        })
                        .cloned()
                        .collect();
                    self.chats = chats;
                    self.chats.extend(archived_keep);
                } else {
                    for chat in chats {
                        upsert_chat_vec(&mut self.chats, chat);
                    }
                }
                self.sort_chats();
                self.bump_chats_version();
                self.prefetch_top_chats();
                true
            }
            BackendEvent::ChatMerged { from, into } => {
                self.on_chat_merged(from, into);
                true
            }
            BackendEvent::ChatUpserted(chat) => self.on_chat_upserted(chat),
            BackendEvent::ChatRemoved(chat_id) => self.on_chat_removed(chat_id),
            BackendEvent::ChatStarted(chat_id) => {
                self.nav_section = NavSection::Chats;
                self.close_new_chat();
                self.create_group_dialog = None;
                self.join_group_dialog = None;
                self.add_participants_dialog = None;
                self.participant_menu = None;
                self.confirm_leave_group = None;
                self.create_community_dialog = None;
                self.create_subgroup_dialog = None;
                self.link_subgroup_dialog = None;
                self.confirm_deactivate_community = None;
                self.select_chat(chat_id);
                true
            }
            BackendEvent::MessagesLoaded {
                chat,
                before,
                messages,
                has_more,
            } => self.on_messages_loaded(chat, before.is_some(), messages, has_more),
            BackendEvent::MessagesAroundLoaded {
                chat,
                anchor,
                messages,
            } => self.on_messages_around_loaded(chat, anchor, messages),
            BackendEvent::RemoteHistoryFetched { chat, added } => {
                self.fetching_remote_history.remove(&chat);
                if added == 0 {
                    self.remote_history_exhausted.insert(chat.clone());
                }
                self.active_chat.as_ref() == Some(&chat)
            }
            BackendEvent::MessageInfoLoaded {
                chat,
                message_id,
                receipts,
            } => {
                let Some(info) = self
                    .message_info
                    .as_mut()
                    .filter(|info| info.chat == chat && info.message_id == message_id)
                else {
                    return false;
                };
                let changed = !info.loaded || info.receipts != receipts;
                info.receipts = receipts;
                info.loaded = true;
                changed
            }
            BackendEvent::MessageUpserted(msg) => self.on_message_upserted(msg),
            BackendEvent::MessageRemoved { chat, message_id } => {
                let visible = self.active_chat.as_ref() == Some(&chat);
                if self
                    .playing_audio
                    .as_ref()
                    .is_some_and(|(c, m)| c == &chat && m == &message_id)
                {
                    self.stop_audio_playback();
                }
                if self.video_playback.is_active_for(&chat, &message_id)
                    || self.video_lightbox.as_ref().is_some_and(|lightbox| {
                        lightbox.chat_id == chat && lightbox.message_id == message_id
                    })
                {
                    self.close_video_lightbox();
                }
                self.inline_gif_cache.remove_message(&chat, &message_id);
                self.inline_gif_attempted
                    .retain(|(c, m, _)| !(c == &chat && m == &message_id));
                self.invalidate_message_targets(&chat, Some(&message_id));
                if let Some((selected_chat, selected)) = self.selected_messages.as_mut()
                    && selected_chat == &chat
                {
                    selected.remove(&message_id);
                }
                if self.message_info.as_ref().is_some_and(|info| {
                    info.chat == chat && info.message_id == message_id
                }) {
                    self.message_info = None;
                }
                let mut removed = false;
                if let Some(list) = self.messages.get_mut(&chat) {
                    let before = list.len();
                    list.retain(|m| m.id != message_id);
                    removed = list.len() != before;
                }
                if removed {
                    self.bump_messages_version(&chat);
                }
                let starred_before = self.starred_messages.len();
                self.starred_messages
                    .retain(|m| !(m.chat_id == chat && m.id == message_id));
                let starred_changed = self.starred_messages.len() != starred_before;
                let mut gallery_changed = self
                    .gallery_cache
                    .get_mut(&chat)
                    .is_some_and(|list| {
                        let before = list.len();
                        list.retain(|m| m.id != message_id);
                        list.len() != before
                    });
                if let Some(gallery) = self.gallery.as_mut()
                    && gallery.chat == chat
                {
                    let before = gallery.messages.len();
                    gallery
                        .messages
                        .retain(|m| !(m.chat_id == chat && m.id == message_id));
                    gallery_changed |= gallery.messages.len() != before;
                }
                (visible && removed) || starred_changed || gallery_changed
            }
            BackendEvent::ReceiptChanged {
                chat,
                message_ids,
                receipt,
            } => {
                let mut any_changed = false;
                if let Some(list) = self.messages.get_mut(&chat) {
                    for msg in list.iter_mut() {
                        if message_ids.contains(&msg.id) {
                            let next = msg.receipt.advance(receipt);
                            if next != msg.receipt {
                                msg.receipt = next;
                                any_changed = true;
                            }
                        }
                    }
                }
                any_changed && self.active_chat.as_ref() == Some(&chat)
            }
            BackendEvent::MediaUpdated {
                chat,
                message_id,
                media,
            } => {
                let status = media.status.clone();
                let mut updated = false;
                if let Some(msg) = self.message_mut(&chat, &message_id)
                    && let Some(slot) = msg.kind.media_mut()
                    && *slot != media
                {
                    *slot = media.clone();
                    updated = true;
                }
                if updated {
                    self.inline_gif_cache.remove_message(&chat, &message_id);
                    self.inline_gif_attempted
                        .retain(|(c, m, _)| !(c == &chat && m == &message_id));
                }
                if status == MediaStatus::Ready && self.active_chat.as_ref() == Some(&chat) {
                    let _ = self.schedule_gif_prefetch();
                }
                let target = (chat.clone(), message_id.clone());
                if status == MediaStatus::Ready
                    && self.pending_view_once_open.as_ref() == Some(&target)
                {
                    self.pending_view_once_open = None;
                    self.open_view_once_now(&chat, &message_id);
                    updated = true;
                }
                if self.play_when_ready.as_ref() == Some(&target) {
                    match status {
                        MediaStatus::Ready => {
                            self.play_when_ready = None;
                            self.start_playback(target);
                            updated = true;
                        }
                        MediaStatus::Failed(_) => self.play_when_ready = None,
                        _ => {}
                    }
                }
                let mut gallery_changed = false;
                let cache_matches = self
                    .gallery_cache
                    .get_mut(&chat)
                    .is_some_and(|list| {
                        if let Some(message) = list.iter_mut().find(|m| m.id == message_id)
                            && let Some(slot) = message.kind.media_mut()
                            && *slot != media
                        {
                            *slot = media.clone();
                            true
                        } else {
                            false
                        }
                    });
                gallery_changed |= cache_matches;
                if let Some(gallery) = self.gallery.as_mut()
                    && gallery.chat == chat
                    && let Some(message) = gallery.messages.iter_mut().find(|m| m.id == message_id)
                    && let Some(slot) = message.kind.media_mut()
                    && *slot != media
                {
                    *slot = media.clone();
                    gallery_changed = true;
                }
                (updated && self.active_chat.as_ref() == Some(&chat)) || gallery_changed
            }
            BackendEvent::SearchResults { request_id, hits } => {
                self.on_search_results(request_id, hits)
            }
            BackendEvent::ChatGalleryLoaded { chat, messages } => {
                let mut changed = self.gallery_cache.insert(chat.clone(), messages.clone()).as_ref()
                    != Some(&messages);
                if let Some(gallery) = self.gallery.as_mut()
                    && gallery.chat == chat
                {
                    gallery.messages = messages;
                    gallery.loading = false;
                    changed = true;
                }
                changed
            }
            BackendEvent::CommonGroupsLoaded { user, groups } => {
                let changed = self.common_groups.get(&user) != Some(&groups);
                self.common_groups.insert(user, groups);
                changed
            }
            BackendEvent::BlocklistLoaded(users) => {
                let next: HashSet<UserId> = users.into_iter().collect();
                let changed = self.blocklist != next;
                self.blocklist = next;
                self.blocklist_loaded = true;
                changed
            }
            BackendEvent::SecurityCodeLoaded {
                user,
                digits,
                qr_data,
            } => {
                let Some(state) = self.security_code.as_mut() else {
                    return false;
                };
                if state.user != user {
                    return false;
                }
                state.digits = digits;
                state.qr_data = qr_data;
                state.loading = false;
                true
            }
            BackendEvent::StarredMessagesLoaded { chat, messages } => {
                if self.starred_open && self.starred_chat == chat {
                    self.starred_messages = messages;
                    self.starred_loading = false;
                    true
                } else {
                    false
                }
            }
            BackendEvent::StickersLoaded(stickers) => {
                self.stickers_loaded = true;
                let changed = self.stickers != stickers;
                self.stickers = stickers;
                changed
            }
            BackendEvent::StatusesLoaded(groups) => {
                let changed = self.statuses != groups;
                self.statuses = groups;
                self.statuses_loaded = true;
                let mut viewer_changed = false;
                if let Some(author) = self.status_viewer.as_ref().map(|viewer| viewer.author.clone()) {
                    let items = self
                        .statuses
                        .iter()
                        .find(|group| group.author == author)
                        .map(|group| group.items.len());
                    match items {
                        Some(len) if len > 0 => {
                            let clamped = self
                                .status_viewer
                                .as_mut()
                                .is_some_and(|viewer| {
                                    if viewer.item_index >= len {
                                        viewer.item_index = len - 1;
                                        true
                                    } else {
                                        false
                                    }
                                });
                            if clamped {
                                self.reset_status_viewer_timing();
                                viewer_changed = true;
                            }
                        }
                        _ => {
                            self.status_viewer = None;
                            self.reset_status_viewer_timing();
                            viewer_changed = true;
                        }
                    }
                }
                if self.status_viewer.is_some() {
                    viewer_changed |= self.ensure_status_media_download();
                }
                changed || viewer_changed
            }
            BackendEvent::LabelsLoaded(labels) => {
                let changed = self.labels != labels;
                self.labels = labels;
                self.labels_loaded = true;
                let mut filter_reset = false;
                if let ChatFilter::Label(id) = &self.filter
                    && !self.labels.iter().any(|label| &label.id == id)
                {
                    self.filter = ChatFilter::All;
                    filter_reset = true;
                }
                changed || filter_reset
            }
            BackendEvent::ContactsLoaded(contacts) => {
                for contact in &contacts {
                    self.contacts.insert(contact.id.clone(), contact.clone());
                }
                let mut sorted = contacts;
                sort_contacts(&mut sorted);
                self.contact_directory = sorted;
                true
            }
            BackendEvent::PresenceChanged {
                chat,
                user: _,
                name,
                state,
            } => self.on_presence_changed(chat, name, state),
            BackendEvent::ContactInfoLoaded(info) => {
                let active_contact = self.info_drawer_open
                    && self
                        .active_chat
                        .as_ref()
                        .is_some_and(|c| c.as_str() == info.id.as_str());
                let visible = self.info_drawer_open
                    || self.new_chat_open
                    || self
                        .active_chat
                        .as_ref()
                        .is_some_and(|c| c.as_str() == info.id.as_str());
                let changed = self.contacts.get(&info.id) != Some(&info);
                let contact_id = info.id.clone();
                self.contacts.insert(contact_id.clone(), info.clone());
                let mut directory_changed = false;
                if let Some(existing) = self
                    .contact_directory
                    .iter_mut()
                    .find(|contact| contact.id == contact_id)
                {
                    if existing != &info {
                        *existing = info;
                        sort_contacts(&mut self.contact_directory);
                        directory_changed = true;
                    }
                } else {
                    self.contact_directory.push(info);
                    sort_contacts(&mut self.contact_directory);
                    directory_changed = true;
                }
                if active_contact {
                    self.request_contact_side_data(&contact_id);
                }
                (changed || directory_changed) && visible
            }
            BackendEvent::GroupInfoLoaded(info) => {
                let visible = self.active_chat.as_ref() == Some(&info.id);
                if let Some(link) = info.invite_link.clone() {
                    self.group_invite_links.insert(info.id.clone(), link);
                }
                let changed = self.group_info.get(&info.id) != Some(&info);
                let group_id = info.id.clone();
                self.group_info.insert(group_id.clone(), info);
                if self.info_drawer_open && self.active_chat.as_ref() == Some(&group_id) {
                    self.request_gallery_preview(&group_id);
                }
                changed && visible
            }
            BackendEvent::GroupInviteLinkLoaded { chat, link } => {
                let changed = self.group_invite_links.get(&chat) != Some(&link)
                    || self
                        .group_info
                        .get(&chat)
                        .is_some_and(|group| group.invite_link.as_deref() != Some(link.as_str()));
                self.group_invite_links.insert(chat.clone(), link.clone());
                if let Some(group) = self.group_info.get_mut(&chat) {
                    group.invite_link = Some(link);
                }
                changed && self.active_chat.as_ref() == Some(&chat)
            }
            BackendEvent::GroupJoinRequestsLoaded { chat, requests } => {
                let changed = self.group_join_requests.get(&chat) != Some(&requests);
                self.group_join_requests_loaded.insert(chat.clone());
                self.group_join_requests.insert(chat.clone(), requests);
                changed && self.active_chat.as_ref() == Some(&chat)
            }
            BackendEvent::CommunitiesLoaded(communities) => {
                let changed = self.communities != communities;
                self.communities = communities;
                self.communities_loaded = true;
                if let Some(selected) = self.selected_community.clone()
                    && !self
                        .communities
                        .iter()
                        .any(|community| community.id == selected)
                {
                    self.selected_community = None;
                    self.community_subgroups.remove(&selected);
                }
                changed
            }
            BackendEvent::CommunitySubgroupsLoaded {
                community,
                subgroups,
            } => {
                let changed = self.community_subgroups.get(&community) != Some(&subgroups);
                self.community_subgroups
                    .insert(community.clone(), subgroups.clone());
                let mut summary_changed = false;
                if let Some(community_summary) = self
                    .communities
                    .iter_mut()
                    .find(|summary| summary.id == community)
                    && community_summary.subgroups != subgroups
                {
                    community_summary.subgroups = subgroups;
                    summary_changed = true;
                }
                changed || summary_changed
            }
            BackendEvent::MessageCommentsLoaded {
                chat,
                parent_message_id,
                comments,
            } => {
                let count = comments.len();
                let key = (chat.clone(), parent_message_id.clone());
                let previous_count = self.comment_counts.get(&key).copied().unwrap_or(0);
                if count == 0 {
                    self.comment_counts.remove(&key);
                } else {
                    self.comment_counts.insert(key, count);
                }
                let mut changed = previous_count != count;
                if let Some(dialog) = self.comments_dialog.as_mut()
                    && dialog.chat == chat
                    && dialog.parent_message_id == parent_message_id
                {
                    changed |= dialog.comments != comments || dialog.loading;
                    dialog.comments = comments;
                    dialog.loading = false;
                }
                if changed && self.active_chat.as_ref() == Some(&chat) {
                    self.bump_messages_version(&chat);
                }
                changed
            }
            BackendEvent::CommentCountsUpdated { chat, counts } => {
                let next: HashMap<(ChatId, MessageId), usize> = counts
                    .into_iter()
                    .filter(|(_, count)| *count > 0)
                    .map(|(id, count)| ((chat.clone(), id), count))
                    .collect();
                let before: HashMap<(ChatId, MessageId), usize> = self
                    .comment_counts
                    .iter()
                    .filter(|((c, _), _)| c == &chat)
                    .map(|(key, count)| (key.clone(), *count))
                    .collect();
                self.comment_counts.retain(|(c, _), _| c != &chat);
                self.comment_counts.extend(next.clone());
                let changed = before != next;
                if changed && self.active_chat.as_ref() == Some(&chat) {
                    self.bump_messages_version(&chat);
                }
                changed
            }
            BackendEvent::SettingsLoaded(settings) => {
                if self.settings == settings {
                    return false;
                }
                self.settings = settings;
                true
            }
            BackendEvent::PrivacySettingsLoaded(settings) => {
                let changed = self.privacy != settings || self.privacy_loading;
                self.privacy = settings;
                self.privacy_loading = false;
                changed
            }
            BackendEvent::ChannelsLoaded(channels) => {
                let was_loaded = self.channels_loaded;
                let was_loading = self.channels_loading;
                let changed = self.channels != channels || !was_loaded || was_loading;
                self.channels = channels;
                self.channels_loaded = true;
                self.channels_loading = false;
                let allowed: HashSet<ChatId> =
                    self.channels.iter().map(|channel| channel.id.clone()).collect();
                let removed_selected = self
                    .selected_channel
                    .as_ref()
                    .is_some_and(|id| !allowed.contains(id));
                if removed_selected {
                    self.selected_channel = None;
                    self.channel_draft = TextEdit::default();
                }
                self.channel_posts.retain(|id, _| allowed.contains(id));
                self.channel_posts_loaded.retain(|id| allowed.contains(id));
                self.channel_loading_posts.retain(|id| allowed.contains(id));
                self.channel_loading_older.retain(|id| allowed.contains(id));
                self.channel_has_more.retain(|id, _| allowed.contains(id));
                changed || removed_selected
            }
            BackendEvent::ChannelPostsLoaded {
                channel,
                posts,
                append_older,
            } => {
                let batch_len = posts.len();
                let was_loading = self.channel_loading_posts.remove(&channel)
                    | self.channel_loading_older.remove(&channel);
                let mut next = if append_older {
                    self.channel_posts
                        .get(&channel)
                        .cloned()
                        .unwrap_or_default()
                } else {
                    Vec::new()
                };
                for post in posts {
                    if let Some(existing) = next
                        .iter_mut()
                        .find(|existing| existing.server_id == post.server_id)
                    {
                        *existing = post;
                    } else {
                        next.push(post);
                    }
                }
                next.sort_by_key(|post| (post.timestamp, post.server_id));
                let changed = self.channel_posts.get(&channel) != Some(&next);
                self.channel_posts.insert(channel.clone(), next);
                self.channel_posts_loaded.insert(channel.clone());
                self.channel_has_more
                    .insert(channel, batch_len >= CHANNEL_PAGE_SIZE);
                changed || was_loading
            }
            BackendEvent::ChannelLiveUpdated { channel, posts } => {
                let mut changed = false;
                {
                    let entry = self.channel_posts.entry(channel).or_default();
                    for post in posts {
                        if let Some(existing) = entry
                            .iter_mut()
                            .find(|existing| existing.server_id == post.server_id)
                        {
                            if post.message_id.is_empty() && post.timestamp == 0 {
                                if existing.reactions != post.reactions {
                                    existing.reactions = post.reactions.clone();
                                    changed = true;
                                }
                            } else if existing != &post {
                                *existing = post;
                                changed = true;
                            }
                        } else if !(post.message_id.is_empty() && post.timestamp == 0) {
                            entry.push(post);
                            changed = true;
                        }
                    }
                    if changed {
                        entry.sort_by_key(|post| (post.timestamp, post.server_id));
                    }
                }
                changed
            }
            BackendEvent::CallLogsLoaded(calls) => {
                let selected_removed = self.selected_call.as_deref().is_some_and(|selected| {
                    !calls.iter().any(|call| call.call_id == selected)
                });
                let new_missed = self.calls_loaded
                    && calls.iter().any(|call| {
                        call.outcome == CallOutcome::Missed
                            && !self.calls.iter().any(|old| {
                                old.call_id == call.call_id && old.outcome == CallOutcome::Missed
                            })
                    });
                let mark_unseen = new_missed
                    && self.nav_section != NavSection::Calls
                    && !self.missed_calls_unseen;
                let changed =
                    self.calls != calls || !self.calls_loaded || selected_removed || mark_unseen;
                self.calls = calls;
                self.calls_loaded = true;
                if selected_removed {
                    self.selected_call = None;
                }
                if mark_unseen {
                    self.missed_calls_unseen = true;
                }
                changed
            }
            BackendEvent::IncomingCallRinging(alert) => {
                self.incoming_call = Some(alert);
                true
            }
            BackendEvent::IncomingCallEnded { call_id, reason } => {
                let mut changed = false;
                if self
                    .incoming_call
                    .as_ref()
                    .is_some_and(|alert| alert.call_id == call_id)
                {
                    self.incoming_call = None;
                    changed = true;
                }
                if reason == "missed"
                    && self.nav_section != NavSection::Calls
                    && !self.missed_calls_unseen
                {
                    self.missed_calls_unseen = true;
                    changed = true;
                }
                changed
            }
            BackendEvent::ActiveCallUpdated(call) => {
                let changed = self.active_call != call;
                if let Some(active) = &call {
                    if self.active_call.is_none() {
                        self.call_expanded = true;
                        self.call_elapsed_secs = 0;
                    }
                    if active.connected_at.is_none() {
                        self.call_elapsed_secs = 0;
                    }
                    if self
                        .incoming_call
                        .as_ref()
                        .is_some_and(|alert| alert.call_id == active.call_id)
                    {
                        self.incoming_call = None;
                    }
                } else {
                    self.call_elapsed_secs = 0;
                    self.call_expanded = true;
                }
                self.active_call = call;
                changed
            }
            BackendEvent::CallLinkCreated { url, is_video } => {
                if let Some(dialog) = self.call_link_dialog.as_mut() {
                    let changed = dialog.created_url.as_deref() != Some(url.as_str())
                        || dialog.created_is_video != is_video;
                    dialog.created_url = Some(url);
                    dialog.created_is_video = is_video;
                    changed
                } else {
                    false
                }
            }
            BackendEvent::Notify(_) => false,
            BackendEvent::Toast { message, is_error } => {
                if message == "No messages on or after that date" {
                    self.pending_date_jump = None;
                }
                self.push_toast(message, is_error);
                true
            }
            BackendEvent::Error { chat: _, message } => {
                self.push_toast(message, true);
                true
            }
        }
    }

    fn request_contact_side_data(&mut self, user: &UserId) {
        if self.common_groups_loaded.insert(user.clone()) {
            self.dispatch(UiCommand::LoadCommonGroups { user: user.clone() });
        }
        if !self.blocklist_loaded {
            self.blocklist_loaded = true;
            self.dispatch(UiCommand::LoadBlocklist);
        }
        self.request_gallery_preview(&ChatId::new(user.0.clone()));
    }

    fn request_gallery_preview(&mut self, chat: &ChatId) {
        if self.gallery_cache.contains_key(chat) {
            return;
        }
        if self
            .gallery
            .as_ref()
            .is_some_and(|gallery| &gallery.chat == chat)
        {
            return;
        }
        self.dispatch(UiCommand::LoadChatGallery {
            chat: chat.clone(),
            limit: crate::ui::gallery::GALLERY_LIMIT,
        });
    }

    fn append_to_active_draft(&mut self, extra: String) {
        if extra.is_empty() {
            return;
        }
        if self.editing_message.is_some() {
            let cur = self.stashed_draft_for_edit.take().unwrap_or_default();
            self.stashed_draft_for_edit = Some(merge_draft_strings(cur, extra));
        } else {
            let combined =
                merge_draft_strings(std::mem::take(&mut self.composer_draft.text), extra);
            self.composer_draft = TextEdit::new(combined);
        }
    }

    fn on_chat_merged(&mut self, from: ChatId, into: ChatSummary) {
        self.chats.retain(|c| c.id != from);
        let into_id = into.id.clone();
        upsert_chat_vec(&mut self.chats, into);
        self.sort_chats();
        self.bump_chats_version();

        if let Some(old_msgs) = self.messages.remove(&from) {
            let entry = self.messages.entry(into_id.clone()).or_default();
            for mut msg in old_msgs {
                msg.chat_id = into_id.clone();
                upsert_message_vec(entry, msg);
            }
            entry.sort_by_key(MessageItem::cursor);
        }
        let from_messages_version = self.messages_version.remove(&from).unwrap_or(0);
        let into_messages_version = self.messages_version.entry(into_id.clone()).or_insert(0);
        *into_messages_version = into_messages_version
            .wrapping_add(1)
            .wrapping_add(from_messages_version);

        for set in [
            &mut self.history_loaded,
            &mut self.viewing_around,
            &mut self.manually_marked_unread,
            &mut self.fetching_remote_history,
            &mut self.remote_history_exhausted,
        ] {
            if set.remove(&from) {
                set.insert(into_id.clone());
            }
        }
        if let Some(hm) = self.has_more.remove(&from) {
            self.has_more.entry(into_id.clone()).or_insert(hm);
        }
        self.loading_older.remove(&from);

        self.video_playback.rebind_chat(&from, &into_id);
        self.inline_gif_cache.rebind_chat(&from, &into_id);
        if self.inline_gif_attempted.iter().any(|(c, _, _)| c == &from) {
            let moved: Vec<(MessageId, PathBuf)> = self
                .inline_gif_attempted
                .iter()
                .filter(|(c, _, _)| c == &from)
                .map(|(_, message_id, path)| (message_id.clone(), path.clone()))
                .collect();
            for (message_id, path) in moved {
                self.inline_gif_attempted
                    .insert((into_id.clone(), message_id, path));
            }
            self.inline_gif_attempted.retain(|(c, _, _)| c != &from);
        }
        if let Some(lightbox) = self.video_lightbox.as_mut()
            && lightbox.chat_id == from
        {
            lightbox.chat_id = into_id.clone();
        }
        if let Some(pending) = self.pending_video_decode.as_mut()
            && pending.job.chat_id == from
        {
            pending.job.chat_id = into_id.clone();
        }
        if self.active_chat.as_ref() == Some(&from) {
            self.active_chat = Some(into_id.clone());
            let extra = [self.drafts.remove(&from), self.drafts.remove(&into_id)]
                .into_iter()
                .flatten()
                .fold(String::new(), merge_draft_strings);
            self.append_to_active_draft(extra);
        } else if self.active_chat.as_ref() == Some(&into_id) {
            if let Some(from_draft) = self.drafts.remove(&from) {
                self.append_to_active_draft(from_draft);
            }
        } else if let Some(from_draft) = self.drafts.remove(&from)
            && !from_draft.is_empty()
        {
            let existing = self.drafts.remove(&into_id).unwrap_or_default();
            let combined = merge_draft_strings(existing, from_draft);
            if !combined.is_empty() {
                self.drafts.insert(into_id.clone(), combined);
            }
        }

        if let Some(presence) = self.presences.remove(&from) {
            self.presences.entry(into_id.clone()).or_insert(presence);
        }
        for pair in [
            &mut self.editing_message,
            &mut self.playing_audio,
            &mut self.play_when_ready,
            &mut self.pending_around,
            &mut self.pending_reveal,
            &mut self.reaction_picker_for,
            &mut self.confirm_delete_for_everyone,
            &mut self.pin_picker_for,
            &mut self.pending_view_once_open,
        ] {
            if let Some((c, _)) = pair.as_mut()
                && c == &from
            {
                *c = into_id.clone();
            }
        }
        if self.poll_votes_open.iter().any(|(chat, _)| chat == &from) {
            let moved: Vec<MessageId> = self
                .poll_votes_open
                .iter()
                .filter(|(chat, _)| chat == &from)
                .map(|(_, id)| id.clone())
                .collect();
            for id in moved {
                self.poll_votes_open.remove(&(from.clone(), id.clone()));
                self.poll_votes_open.insert((into_id.clone(), id));
            }
        }
        if let Some(menu) = self.context_menu.as_mut() {
            match &mut menu.target {
                ContextMenuTarget::Chat(c) | ContextMenuTarget::Message { chat_id: c, .. }
                    if c == &from =>
                {
                    *c = into_id.clone();
                }
                _ => {}
            }
        }
        if let Some(fwd) = self.forward_dialog.as_mut() {
            if fwd.from_chat == from {
                fwd.from_chat = into_id.clone();
            }
            if fwd.selected.remove(&from) {
                fwd.selected.insert(into_id.clone());
            }
        }
        if let Some((selected_chat, _)) = self.selected_messages.as_mut()
            && selected_chat == &from
        {
            *selected_chat = into_id.clone();
        }
        if let Some((confirm_chat, _)) = self.confirm_bulk_delete_for_everyone.as_mut()
            && confirm_chat == &from
        {
            *confirm_chat = into_id.clone();
        }
        if let Some(info) = self.message_info.as_mut()
            && info.chat == from
        {
            info.chat = into_id.clone();
        }
        if let Some((c, _, _)) = self.reaction_details_for.as_mut()
            && c == &from
        {
            *c = into_id.clone();
        }
        if let Some(lb) = self.lightbox.as_mut()
            && lb.chat_id == from
        {
            lb.chat_id = into_id.clone();
        }
        for slot in [&mut self.typing_sent_for, &mut self.confirm_delete_chat] {
            if slot.as_ref() == Some(&from) {
                *slot = Some(into_id.clone());
            }
        }
        if self.confirm_clear_chat.as_ref() == Some(&from) {
            self.confirm_clear_chat = Some(into_id.clone());
        }
        if self.starred_chat.as_ref() == Some(&from) {
            self.starred_chat = Some(into_id);
        }
    }

    fn on_chat_upserted(&mut self, mut chat: ChatSummary) -> bool {
        let is_active = self.active_chat.as_ref() == Some(&chat.id);
        if chat.unread_count == 0 {
            self.manually_marked_unread.remove(&chat.id);
        }
        if is_active
            && self.window_focused
            && self.window_visible
            && self.timeline_at_bottom
            && chat.unread_count > 0
            && !self.manually_marked_unread.contains(&chat.id)
            && !self.viewing_around.contains(&chat.id)
        {
            chat.unread_count = 0;
            self.dispatch(UiCommand::MarkRead {
                chat: chat.id.clone(),
            });
        }
        let new_matches = self.filter.matches(&chat);
        let new_unread = !chat.archived && chat.unread_count > 0;
        if let Some(existing) = self.chats.iter().find(|c| c.id == chat.id) {
            let prev_matches = self.filter.matches(existing);
            let prev_unread = !existing.archived && existing.unread_count > 0;
            let mut compared = chat.clone();
            if compared.typing_users.is_empty() {
                compared.typing_users = existing.typing_users.clone();
            }
            if existing == &compared {
                return false;
            }
            upsert_chat_vec(&mut self.chats, chat);
            self.sort_chats();
            self.bump_chats_version();
            return is_active || prev_matches || new_matches || prev_unread != new_unread;
        }
        self.chats.push(chat);
        self.sort_chats();
        self.bump_chats_version();
        is_active || new_matches || new_unread
    }

    fn on_chat_removed(&mut self, chat_id: ChatId) -> bool {
        let before = self.chats.len();
        self.chats.retain(|c| c.id != chat_id);
        let removed = self.chats.len() != before;
        if removed {
            self.bump_chats_version();
        }
        self.messages.remove(&chat_id);
        self.messages_version.remove(&chat_id);
        self.history_loaded.remove(&chat_id);
        self.history_prefetched.remove(&chat_id);
        self.viewing_around.remove(&chat_id);
        self.has_more.remove(&chat_id);
        self.loading_older.remove(&chat_id);
        self.fetching_remote_history.remove(&chat_id);
        self.remote_history_exhausted.remove(&chat_id);
        self.drafts.remove(&chat_id);
        self.group_info.remove(&chat_id);
        self.group_invite_links.remove(&chat_id);
        self.group_join_requests.remove(&chat_id);
        self.group_join_requests_loaded.remove(&chat_id);
        self.comment_counts.retain(|(c, _), _| c != &chat_id);
        if self
            .comments_dialog
            .as_ref()
            .is_some_and(|dialog| dialog.chat == chat_id)
        {
            self.comments_dialog = None;
        }
        if self.confirm_leave_group.as_ref() == Some(&chat_id) {
            self.confirm_leave_group = None;
        }
        if self
            .participant_menu
            .as_ref()
            .is_some_and(|(chat, _)| chat == &chat_id)
        {
            self.participant_menu = None;
        }
        if self
            .add_participants_dialog
            .as_ref()
            .is_some_and(|dialog| dialog.chat == chat_id)
        {
            self.add_participants_dialog = None;
        }
        self.poll_votes_open.retain(|(chat, _)| chat != &chat_id);
        if self
            .reaction_picker_for
            .as_ref()
            .is_some_and(|(c, _)| c == &chat_id)
        {
            self.close_reaction_picker();
        }
        if self
            .reaction_details_for
            .as_ref()
            .is_some_and(|(c, _, _)| c == &chat_id)
        {
            self.close_reaction_details();
        }
        if self
            .playing_audio
            .as_ref()
            .is_some_and(|(c, _)| c == &chat_id)
        {
            self.stop_audio_playback();
        }
        if self
            .video_playback
            .status()
            .is_some_and(|status| status.chat_id == chat_id)
            || self
                .video_lightbox
                .as_ref()
                .is_some_and(|lightbox| lightbox.chat_id == chat_id)
        {
            self.close_video_lightbox();
        }
        if self
            .pending_video_decode
            .as_ref()
            .is_some_and(|pending| pending.job.chat_id == chat_id)
        {
            self.pending_video_decode = None;
        }
        self.inline_gif_cache.remove_chat(&chat_id);
        self.inline_gif_attempted.retain(|(c, _, _)| c != &chat_id);
        if self
            .pending_around
            .as_ref()
            .is_some_and(|(c, _)| c == &chat_id)
        {
            self.pending_around = None;
        }
        if self.confirm_clear_chat.as_ref() == Some(&chat_id) {
            self.cancel_clear_chat();
        }
        if self.selection_active_for(&chat_id) {
            self.selected_messages = None;
        }
        if self
            .confirm_bulk_delete_for_everyone
            .as_ref()
            .is_some_and(|(chat, _)| chat == &chat_id)
        {
            self.confirm_bulk_delete_for_everyone = None;
        }
        if self
            .message_info
            .as_ref()
            .is_some_and(|info| info.chat == chat_id)
        {
            self.close_message_info();
        }
        if self.starred_open && self.starred_chat.as_ref() == Some(&chat_id) {
            self.close_starred();
        }
        self.gallery_cache.remove(&chat_id);
        if self
            .gallery
            .as_ref()
            .is_some_and(|gallery| gallery.chat == chat_id)
        {
            self.close_gallery();
        }
        if self.active_chat.as_ref() == Some(&chat_id) {
            self.cancel_voice_recording(false);
            self.active_chat = None;
            self.info_drawer_open = false;
            self.reset_active_chat_ephemeral();
            self.composer_draft = TextEdit::default();
        }
        removed
    }

    fn on_messages_loaded(
        &mut self,
        chat: ChatId,
        is_older_page: bool,
        messages: Vec<MessageItem>,
        has_more: bool,
    ) -> bool {
        let visible = self.active_chat.as_ref() == Some(&chat);
        self.note_own_from_messages(&messages);
        self.loading_older.remove(&chat);
        self.has_more.insert(chat.clone(), has_more);
        if !is_older_page {
            self.history_loaded.insert(chat.clone());
            let was_around = self.viewing_around.remove(&chat);
            if messages.is_empty() {
                self.invalidate_message_targets(&chat, None);
            } else if !has_more || !was_around {
                let targets = [
                    self.editing_message
                        .as_ref()
                        .filter(|(c, _)| c == &chat)
                        .map(|(_, id)| id.clone()),
                    visible
                        .then(|| self.reply_to.as_ref().map(|q| q.message_id.clone()))
                        .flatten(),
                ];
                for id in targets.into_iter().flatten() {
                    if !messages.iter().any(|m| m.id == id) {
                        self.invalidate_message_targets(&chat, Some(&id));
                    }
                }
            }
        }
        let entry = self.messages.entry(chat.clone()).or_default();
        if is_older_page {
            for msg in messages {
                upsert_message_vec(entry, msg);
            }
        } else {
            *entry = messages;
        }
        entry.sort_by_key(MessageItem::cursor);
        self.bump_messages_version(&chat);
        if visible {
            let _ = self.schedule_gif_prefetch();
        }
        if visible
            && !is_older_page
            && self.window_focused
            && self.window_visible
            && (self.timeline_at_bottom || self.pending_scroll_bottom)
        {
            self.timeline_at_bottom = true;
            self.mark_active_chat_read();
        }
        visible
    }

    fn on_messages_around_loaded(
        &mut self,
        chat: ChatId,
        anchor: MessageId,
        messages: Vec<MessageItem>,
    ) -> bool {
        self.loading_older.remove(&chat);
        let expected = self
            .pending_around
            .as_ref()
            .is_some_and(|(c, m)| c == &chat && m == &anchor);
        let date_jump = self.pending_date_jump.as_ref() == Some(&chat);
        if !expected && !date_jump {
            return false;
        }
        self.pending_around = None;
        self.pending_date_jump = None;
        if self.active_chat.as_ref() != Some(&chat) {
            return false;
        }
        self.note_own_from_messages(&messages);
        let chat_last_ts = self
            .chats
            .iter()
            .find(|c| c.id == chat)
            .map_or(0, |c| c.last_message_ts);
        let prev_tail_ts = self
            .messages
            .get(&chat)
            .and_then(|l| l.last())
            .map_or(0, |m| m.timestamp);
        let mut overlapped = false;
        let merged = if let Some(existing) = self.messages.get(&chat)
            && !existing.is_empty()
            && !messages.is_empty()
            && existing.first().map(MessageItem::cursor) <= messages.last().map(MessageItem::cursor)
            && messages.first().map(MessageItem::cursor) <= existing.last().map(MessageItem::cursor)
        {
            overlapped = true;
            let mut union = existing.clone();
            for msg in messages {
                upsert_message_vec(&mut union, msg);
            }
            union.sort_by_key(MessageItem::cursor);
            union
        } else {
            if !messages.is_empty() {
                self.has_more.insert(chat.clone(), true);
            }
            messages
        };
        let tail_ts = merged.last().map_or(0, |m| m.timestamp);
        if (chat_last_ts > 0 && tail_ts < chat_last_ts)
            || (!overlapped && prev_tail_ts > 0 && tail_ts < prev_tail_ts)
        {
            self.viewing_around.insert(chat.clone());
            self.history_loaded.remove(&chat);
        } else {
            self.viewing_around.remove(&chat);
        }
        self.messages.insert(chat.clone(), merged);
        self.bump_messages_version(&chat);
        self.highlighted_message = Some(anchor.clone());
        self.pending_scroll_bottom = false;
        self.pending_reveal = Some((chat, anchor));
        true
    }

    fn on_message_upserted(&mut self, msg: MessageItem) -> bool {
        let visible = self.active_chat.as_ref() == Some(&msg.chat_id);
        let incoming = !msg.outgoing;
        let chat_id = msg.chat_id.clone();
        if msg.outgoing && self.own_user_id.is_none() && !msg.sender_id.as_str().is_empty() {
            self.own_user_id = Some(msg.sender_id.clone());
        }
        if msg.deleted {
            if self
                .playing_audio
                .as_ref()
                .is_some_and(|(c, m)| c == &chat_id && m == &msg.id)
            {
                self.stop_audio_playback();
            }
            if self.video_playback.is_active_for(&chat_id, &msg.id)
                || self.video_lightbox.as_ref().is_some_and(|lightbox| {
                    lightbox.chat_id == chat_id && lightbox.message_id == msg.id
                })
            {
                self.close_video_lightbox();
            }
            self.inline_gif_cache.remove_message(&chat_id, &msg.id);
            self.inline_gif_attempted
                .retain(|(c, m, _)| !(c == &chat_id && m == &msg.id));
            if let Some((selected_chat, selected)) = self.selected_messages.as_mut()
                && selected_chat == &chat_id
            {
                selected.remove(&msg.id);
            }
            self.invalidate_message_targets(&chat_id, Some(&msg.id));
        }
        let mut starred_changed = false;
        if self.starred_open {
            let in_scope = self
                .starred_chat
                .as_ref()
                .is_none_or(|c| c == &msg.chat_id);
            if !msg.starred || msg.deleted {
                let before = self.starred_messages.len();
                self.starred_messages
                    .retain(|m| !(m.chat_id == msg.chat_id && m.id == msg.id));
                starred_changed = self.starred_messages.len() != before;
            } else if in_scope {
                let existing = self
                    .starred_messages
                    .iter()
                    .position(|m| m.chat_id == msg.chat_id && m.id == msg.id);
                let changed = existing
                    .map(|index| self.starred_messages[index] != msg)
                    .unwrap_or(true);
                if changed {
                    match existing {
                        Some(index) => self.starred_messages[index] = msg.clone(),
                        None => self.starred_messages.push(msg.clone()),
                    }
                    self.starred_messages.sort_by(|a, b| {
                        b.timestamp
                            .cmp(&a.timestamp)
                            .then_with(|| b.id.cmp(&a.id))
                    });
                    starred_changed = true;
                }
            }
        }
        let in_around = self.viewing_around.contains(&chat_id);
        let history_loaded = self.history_loaded.contains(&chat_id);
        let entry = self.messages.entry(chat_id.clone()).or_default();
        let was_new = !entry.iter().any(|m| m.id == msg.id);
        if in_around && was_new {
            if visible && incoming {
                self.unseen_below = self.unseen_below.saturating_add(1);
            }
            return visible || starred_changed;
        }
        if was_new
            && history_loaded
            && entry
                .first()
                .is_some_and(|oldest| msg.cursor() < oldest.cursor())
        {
            return starred_changed;
        }
        upsert_message_vec(entry, msg);
        entry.sort_by_key(MessageItem::cursor);
        self.bump_messages_version(&chat_id);
        if visible {
            let _ = self.schedule_gif_prefetch();
        }
        if visible && incoming && was_new {
            self.manually_marked_unread.remove(&chat_id);
            if self.window_focused && self.window_visible && self.timeline_at_bottom && !in_around {
                self.mark_active_chat_read();
            }
            if !self.timeline_at_bottom {
                self.unseen_below = self.unseen_below.saturating_add(1);
            }
        }
        visible || starred_changed
    }

    fn on_search_results(&mut self, request_id: u64, hits: Vec<SearchHit>) -> bool {
        if self.chat_search.open && request_id == self.chat_search.request_id {
            self.chat_search.searching = false;
            self.chat_search.hits = hits;
            self.chat_search.index = 0;
            if let Some(first) = self.chat_search.hits.first().cloned() {
                self.highlighted_message = Some(first.message_id.clone());
                let loaded = self
                    .messages
                    .get(&first.chat_id)
                    .is_some_and(|l| l.iter().any(|m| m.id == first.message_id));
                if loaded {
                    self.pending_reveal = Some((first.chat_id, first.message_id));
                } else {
                    self.request_messages_around(
                        first.chat_id,
                        first.message_id,
                        DEFAULT_MESSAGE_PAGE_SIZE,
                    );
                }
            } else {
                self.highlighted_message = None;
            }
            true
        } else if self.search_active && request_id == self.global_search_request_id {
            self.search_hits = hits;
            true
        } else {
            false
        }
    }

    fn on_presence_changed(
        &mut self,
        chat: ChatId,
        name: Option<String>,
        state: PresenceState,
    ) -> bool {
        let prev = self.presences.insert(chat.clone(), state);
        let mut typing_changed = false;
        if let Some(summary) = self.chats.iter_mut().find(|c| c.id == chat) {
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
        typing_changed || (self.active_chat.as_ref() == Some(&chat) && prev != Some(state))
    }
}

pub const AUDIO_SPEEDS: [f32; 3] = [1.0, 1.5, 2.0];

pub fn next_audio_speed(current: f32) -> f32 {
    let index = AUDIO_SPEEDS
        .iter()
        .position(|speed| (speed - current).abs() < 0.01)
        .unwrap_or(0);
    AUDIO_SPEEDS[(index + 1) % AUDIO_SPEEDS.len()]
}

fn merge_draft_strings(a: String, b: String) -> String {
    match (a.is_empty(), b.is_empty()) {
        (true, _) => b,
        (_, true) => a,
        (false, false) => format!("{a}\n{b}"),
    }
}

fn insert_soft_breaks(input: &str, max_run: usize) -> String {
    let mut out = String::with_capacity(input.len());
    let mut run = 0usize;
    for ch in input.chars() {
        if ch.is_whitespace() {
            run = 0;
            out.push(ch);
        } else {
            if run >= max_run {
                out.push('\u{200B}');
                run = 0;
            }
            out.push(ch);
            run += 1;
        }
    }
    out
}

fn upsert_chat_vec(chats: &mut Vec<ChatSummary>, chat: ChatSummary) {
    if let Some(existing) = chats.iter_mut().find(|c| c.id == chat.id) {
        let typing = std::mem::take(&mut existing.typing_users);
        *existing = chat;
        if existing.typing_users.is_empty() {
            existing.typing_users = typing;
        }
    } else {
        chats.push(chat);
    }
}

fn upsert_message_vec(messages: &mut Vec<MessageItem>, msg: MessageItem) {
    if let Some(existing) = messages.iter_mut().find(|m| m.id == msg.id) {
        *existing = msg;
    } else {
        messages.push(msg);
    }
}

fn sort_contacts(contacts: &mut [ContactInfo]) {
    contacts.sort_by(|a, b| {
        let (a_name, b_name) = (a.display_name(), b.display_name());
        a_name
            .starts_with('+')
            .cmp(&b_name.starts_with('+'))
            .then_with(|| a_name.to_lowercase().cmp(&b_name.to_lowercase()))
            .then_with(|| a.id.cmp(&b.id))
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::{ChatKind, MUTED_FOREVER, MessageKind, ReceiptState};

    fn chat(id: &str, unread: u32, muted: bool) -> ChatSummary {
        ChatSummary {
            id: ChatId::new(id),
            kind: ChatKind::Direct,
            title: id.into(),
            avatar_path: None,
            initials: "A".into(),
            last_message_preview: String::new(),
            last_sender: None,
            last_media: None,
            last_message_ts: 1_000,
            last_message_outgoing: false,
            last_receipt: None,
            unread_count: unread,
            pinned: false,
            muted_until: muted.then_some(MUTED_FOREVER),
            archived: false,
            typing_users: Vec::new(),
            ephemeral_expiration: 0,
            pinned_message_id: None,
            pinned_until: None,
            favorite: false,
            locked: false,
            label_ids: Vec::new(),
        }
    }

    fn incoming_msg(chat: &str, id: &str, ts: i64) -> MessageItem {
        MessageItem {
            id: MessageId::new(id),
            chat_id: ChatId::new(chat),
            sender_id: UserId::new(chat),
            sender_name: "Ana".into(),
            outgoing: false,
            timestamp: ts,
            kind: MessageKind::Text("ping".into()),
            reply_to: None,
            reactions: Vec::new(),
            receipt: ReceiptState::Delivered,
            edited: false,
            deleted: false,
            starred: false,
            forwarded: false,
            mentions: Vec::new(),
            view_once: false,
            view_once_opened: false,
            kept: false,
            ephemeral_expiration: 0,
            link_preview: None,
        }
    }

    #[test]
    fn audio_pressed_before_download_plays_once_it_arrives() {
        let chat_id = ChatId::new("ana@s.whatsapp.net");
        let audio = |id: &str| {
            let mut m = incoming_msg("ana@s.whatsapp.net", id, 1_000);
            m.kind = MessageKind::Audio {
                media: crate::domain::MediaMeta::default(),
                duration_secs: Some(3),
                ptt: false,
                waveform: Vec::new(),
            };
            m
        };
        let mut s = AppUiState::default();
        s.messages
            .insert(chat_id.clone(), vec![audio("song"), audio("broken")]);
        let ready = |status: MediaStatus| crate::domain::MediaMeta {
            status,
            local_path: Some("/tmp/song.ogg".into()),
            ..crate::domain::MediaMeta::default()
        };

        s.download_and_play(chat_id.clone(), MessageId::new("song"));
        assert!(s.playing_audio.is_none());
        s.apply_event(BackendEvent::MediaUpdated {
            chat: chat_id.clone(),
            message_id: MessageId::new("song"),
            media: ready(MediaStatus::Ready),
        });
        assert_eq!(
            s.playing_audio,
            Some((chat_id.clone(), MessageId::new("song")))
        );
        assert!(s.play_when_ready.is_none());

        s.playing_audio = None;
        s.download_and_play(chat_id.clone(), MessageId::new("broken"));
        s.apply_event(BackendEvent::MediaUpdated {
            chat: chat_id.clone(),
            message_id: MessageId::new("broken"),
            media: ready(MediaStatus::Failed("gone".into())),
        });
        assert!(s.playing_audio.is_none());
        assert!(s.play_when_ready.is_none());
    }

    fn voice_msg(chat: &str, id: &str, ptt: bool, status: MediaStatus) -> MessageItem {
        let mut msg = incoming_msg(chat, id, 1_000);
        msg.kind = MessageKind::Audio {
            media: crate::domain::MediaMeta {
                status,
                local_path: Some(format!("/tmp/{id}.ogg").into()),
                ..crate::domain::MediaMeta::default()
            },
            duration_secs: Some(10),
            ptt,
            waveform: Vec::new(),
        };
        msg
    }

    #[test]
    fn autoplay_advances_only_to_next_same_sender_voice_note() {
        let chat_id = ChatId::new("ana@s.whatsapp.net");
        let ready = || MediaStatus::Ready;
        let mut current = voice_msg("ana@s.whatsapp.net", "v1", true, ready());
        let mut next = voice_msg("ana@s.whatsapp.net", "v2", true, ready());
        next.timestamp = 2_000;
        let mut third = voice_msg("ana@s.whatsapp.net", "v3", true, ready());
        third.timestamp = 3_000;

        let mut s = AppUiState {
            active_chat: Some(chat_id.clone()),
            ..Default::default()
        };
        s.messages
            .insert(chat_id.clone(), vec![current.clone(), next.clone(), third.clone()]);
        assert!(s.autoplay_next_voice(&chat_id, &MessageId::new("v1")));
        assert_eq!(
            s.playing_audio,
            Some((chat_id.clone(), MessageId::new("v2")))
        );
        assert!(s.dispatched_commands.contains(&UiCommand::MarkAudioPlayed {
            chat: chat_id.clone(),
            message_id: MessageId::new("v2"),
        }));

        current.kind = MessageKind::Audio {
            media: crate::domain::MediaMeta::default(),
            duration_secs: Some(1),
            ptt: false,
            waveform: Vec::new(),
        };
        s.playing_audio = None;
        s.messages
            .insert(chat_id.clone(), vec![current.clone(), next.clone()]);
        assert!(!s.autoplay_next_voice(&chat_id, &MessageId::new("v1")));

        let mut deleted = next.clone();
        deleted.deleted = true;
        current = voice_msg("ana@s.whatsapp.net", "v1", true, ready());
        s.messages
            .insert(chat_id.clone(), vec![current.clone(), deleted]);
        assert!(!s.autoplay_next_voice(&chat_id, &MessageId::new("v1")));

        let mut other_sender = next.clone();
        other_sender.sender_id = UserId::new("bob@s.whatsapp.net");
        s.messages
            .insert(chat_id.clone(), vec![current.clone(), other_sender]);
        assert!(!s.autoplay_next_voice(&chat_id, &MessageId::new("v1")));

        let text_next = incoming_msg("ana@s.whatsapp.net", "t2", 2_000);
        s.messages
            .insert(chat_id.clone(), vec![current.clone(), text_next]);
        assert!(!s.autoplay_next_voice(&chat_id, &MessageId::new("v1")));

        let pending = voice_msg(
            "ana@s.whatsapp.net",
            "v2",
            true,
            MediaStatus::NotDownloaded,
        );
        s.messages
            .insert(chat_id.clone(), vec![current.clone(), pending]);
        s.settings.auto_download_images = false;
        assert!(!s.autoplay_next_voice(&chat_id, &MessageId::new("v1")));
        s.settings.auto_download_images = true;
        s.dispatched_commands.clear();
        assert!(s.autoplay_next_voice(&chat_id, &MessageId::new("v1")));
        assert_eq!(
            s.play_when_ready,
            Some((chat_id.clone(), MessageId::new("v2")))
        );
        assert!(s.dispatched_commands.contains(&UiCommand::DownloadMedia {
            chat: chat_id.clone(),
            message_id: MessageId::new("v2"),
        }));

        s.active_chat = None;
        s.messages.insert(chat_id.clone(), vec![current, next]);
        assert!(!s.autoplay_next_voice(&chat_id, &MessageId::new("v1")));
    }

    #[test]
    fn audio_speed_seek_and_played_receipt_rules() {
        assert_eq!(next_audio_speed(1.0), 1.5);
        assert_eq!(next_audio_speed(1.5), 2.0);
        assert_eq!(next_audio_speed(2.0), 1.0);
        let chat_id = ChatId::new("ana@s.whatsapp.net");
        let mut s = AppUiState::default();
        let mut voice = voice_msg("ana@s.whatsapp.net", "v1", true, MediaStatus::Ready);
        s.messages.insert(chat_id.clone(), vec![voice.clone()]);
        s.start_playback((chat_id.clone(), MessageId::new("v1")));
        assert!(s.dispatched_commands.contains(&UiCommand::MarkAudioPlayed {
            chat: chat_id.clone(),
            message_id: MessageId::new("v1"),
        }));
        s.seek_audio(0.25);
        assert_eq!(s.audio_seek, Some(0.25));
        assert_eq!(s.audio_progress, 0.25);
        assert_eq!(s.audio_position_secs, 2.5);
        s.seek_audio(f32::NAN);
        assert_eq!(s.audio_seek, Some(0.25));
        s.cycle_audio_speed();
        assert_eq!(s.audio_speed, 1.5);

        s.dispatched_commands.clear();
        voice.outgoing = true;
        s.messages.insert(chat_id.clone(), vec![voice.clone()]);
        s.start_playback((chat_id.clone(), MessageId::new("v1")));
        assert!(
            !s.dispatched_commands
                .iter()
                .any(|c| matches!(c, UiCommand::MarkAudioPlayed { .. }))
        );

        voice.outgoing = false;
        voice.kind = MessageKind::Audio {
            media: crate::domain::MediaMeta::default(),
            duration_secs: Some(10),
            ptt: false,
            waveform: Vec::new(),
        };
        s.messages.insert(chat_id.clone(), vec![voice.clone()]);
        s.start_playback((chat_id.clone(), MessageId::new("v1")));
        assert!(
            !s.dispatched_commands
                .iter()
                .any(|c| matches!(c, UiCommand::MarkAudioPlayed { .. }))
        );

        voice.kind = MessageKind::Audio {
            media: crate::domain::MediaMeta::default(),
            duration_secs: Some(10),
            ptt: true,
            waveform: Vec::new(),
        };
        voice.deleted = true;
        s.messages.insert(chat_id, vec![voice]);
        s.start_playback((
            ChatId::new("ana@s.whatsapp.net"),
            MessageId::new("v1"),
        ));
        assert!(
            !s.dispatched_commands
                .iter()
                .any(|c| matches!(c, UiCommand::MarkAudioPlayed { .. }))
        );
    }

    #[test]
    fn visible_photos_and_voice_notes_download_once_and_respect_the_setting() {
        let chat_id = ChatId::new("ana@s.whatsapp.net");
        let photo = |id: &str, status: MediaStatus| {
            let mut m = incoming_msg("ana@s.whatsapp.net", id, 1_000);
            m.kind = MessageKind::Image {
                media: crate::domain::MediaMeta {
                    status,
                    ..crate::domain::MediaMeta::default()
                },
                caption: None,
            };
            m
        };
        let audio = |id: &str, ptt: bool| {
            let mut m = incoming_msg("ana@s.whatsapp.net", id, 1_000);
            m.kind = MessageKind::Audio {
                media: crate::domain::MediaMeta::default(),
                duration_secs: Some(3),
                ptt,
                waveform: Vec::new(),
            };
            m
        };
        let voice = |id: &str| audio(id, true);
        let song = |id: &str| audio(id, false);
        let mut s = AppUiState::default();
        s.messages.insert(
            chat_id.clone(),
            vec![
                photo("off-screen", MediaStatus::NotDownloaded),
                photo("visible", MediaStatus::NotDownloaded),
                photo("failed", MediaStatus::Failed("gone".into())),
                incoming_msg("ana@s.whatsapp.net", "text", 1_000),
                voice("voice"),
                song("song"),
            ],
        );
        let downloads = |s: &AppUiState| {
            s.dispatched_commands
                .iter()
                .filter(|c| matches!(c, UiCommand::DownloadMedia { .. }))
                .count()
        };

        s.settings.auto_download_images = false;
        assert!(!s.download_visible_media(&chat_id, 1..4));
        assert_eq!(downloads(&s), 0);

        s.settings.auto_download_images = true;
        assert!(s.download_visible_media(&chat_id, 1..6));
        assert!(!s.download_visible_media(&chat_id, 1..6));
        assert!(!s.download_visible_media(&chat_id, 2..40));
        assert_eq!(
            s.dispatched_commands,
            vec![
                UiCommand::DownloadMedia {
                    chat: chat_id.clone(),
                    message_id: MessageId::new("visible"),
                },
                UiCommand::DownloadMedia {
                    chat: chat_id.clone(),
                    message_id: MessageId::new("voice"),
                },
            ]
        );
    }

    #[test]
    fn select_chat_loads_history_even_after_live_message_arrived_while_closed() {
        let mut s = AppUiState::default();
        let c = ChatId::new("ana@s.whatsapp.net");
        s.chats.push(chat("ana@s.whatsapp.net", 0, false));
        s.apply_event(BackendEvent::MessageUpserted(incoming_msg(
            "ana@s.whatsapp.net",
            "live-1",
            2_000,
        )));
        assert_eq!(s.messages.get(&c).map(Vec::len), Some(1));
        assert!(!s.history_loaded.contains(&c));

        s.select_chat(c.clone());
        assert!(s.dispatched_commands.contains(&UiCommand::LoadMessages {
            chat: c,
            before: None,
            limit: DEFAULT_MESSAGE_PAGE_SIZE,
        }));
    }

    #[test]
    fn active_focused_chat_auto_marks_read_and_muted_excluded_from_badge() {
        let mut s = AppUiState::default();
        s.chats.push(chat("a@s.whatsapp.net", 2, false));
        s.chats.push(chat("b@s.whatsapp.net", 5, true));
        assert_eq!(s.total_unread(), 2);

        s.active_chat = Some(ChatId::new("a@s.whatsapp.net"));
        s.window_focused = true;
        s.window_visible = true;
        let mut updated = chat("a@s.whatsapp.net", 3, false);
        updated.last_message_ts = 2_000;
        s.apply_event(BackendEvent::ChatUpserted(updated));
        assert_eq!(s.chats[0].unread_count, 0);
        assert!(s.dispatched_commands.contains(&UiCommand::MarkRead {
            chat: ChatId::new("a@s.whatsapp.net"),
        }));
    }

    #[test]
    fn switching_chat_cancels_recording_and_preserves_stashed_edit_draft() {
        let mut s = AppUiState::default();
        let a = ChatId::new("a@s.whatsapp.net");
        let b = ChatId::new("b@s.whatsapp.net");
        s.chats.push(chat("a@s.whatsapp.net", 0, false));
        s.chats.push(chat("b@s.whatsapp.net", 0, false));
        s.active_chat = Some(a.clone());
        s.recording_voice = true;
        s.editing_message = Some((a.clone(), MessageId::new("m1")));
        s.stashed_draft_for_edit = Some("unsent draft".into());
        s.composer_draft = TextEdit::new("editing text");

        s.select_chat(b);
        assert!(!s.recording_voice);
        assert_eq!(s.voice_recording_action, VoiceRecordingAction::Cancel);
        assert_eq!(s.drafts.get(&a).map(String::as_str), Some("unsent draft"));
    }

    #[test]
    fn chat_removed_cancels_recording_and_stops_audio_playback() {
        let mut s = AppUiState::default();
        let a = ChatId::new("a@s.whatsapp.net");
        s.chats.push(chat("a@s.whatsapp.net", 0, false));
        s.active_chat = Some(a.clone());
        s.recording_voice = true;
        s.playing_audio = Some((a.clone(), MessageId::new("v1")));
        s.info_drawer_open = true;

        s.apply_event(BackendEvent::ChatRemoved(a));
        assert!(s.active_chat.is_none());
        assert!(!s.recording_voice);
        assert_eq!(s.voice_recording_action, VoiceRecordingAction::Cancel);
        assert!(s.playing_audio.is_none());
        assert!(!s.info_drawer_open);
    }

    #[test]
    fn chat_and_global_search_ids_isolated_and_around_load_cancels() {
        let mut s = AppUiState::default();
        let a = ChatId::new("a@s.whatsapp.net");
        let mut summary = chat("a@s.whatsapp.net", 0, false);
        summary.last_message_ts = 5_000;
        s.chats.push(summary);
        s.active_chat = Some(a.clone());
        s.history_loaded.insert(a.clone());

        s.trigger_search("global".into(), None);
        let global_id = s.global_search_request_id;
        s.chat_search.open = true;
        s.chat_search.query = TextEdit::new("local");
        s.trigger_chat_search();
        let chat_id_req = s.chat_search.request_id;
        assert_ne!(global_id, chat_id_req);

        s.chat_search.open = false;
        let hit = SearchHit {
            chat_id: a.clone(),
            chat_title: "A".into(),
            message_id: MessageId::new("old-1"),
            sender_name: "Ana".into(),
            timestamp: 1_000,
            snippet: "local".into(),
            highlights: vec![],
        };
        assert!(!s.apply_event(BackendEvent::SearchResults {
            request_id: chat_id_req,
            hits: vec![hit],
        }));
        assert!(s.search_hits.is_empty());

        s.request_messages_around(a.clone(), MessageId::new("old-1"), 50);
        s.pending_around = None;
        assert!(!s.apply_event(BackendEvent::MessagesAroundLoaded {
            chat: a.clone(),
            anchor: MessageId::new("old-1"),
            messages: vec![incoming_msg("a@s.whatsapp.net", "old-1", 1_000)],
        }));

        s.request_messages_around(a.clone(), MessageId::new("old-1"), 50);
        assert!(s.apply_event(BackendEvent::MessagesAroundLoaded {
            chat: a.clone(),
            anchor: MessageId::new("old-1"),
            messages: vec![incoming_msg("a@s.whatsapp.net", "old-1", 1_000)],
        }));
        assert!(s.viewing_around.contains(&a));
        assert!(!s.history_loaded.contains(&a));
    }

    #[test]
    fn filtered_chats_loaded_preserves_full_chat_universe() {
        let mut s = AppUiState {
            chats: vec![
                chat("a@s.whatsapp.net", 2, false),
                chat("b@s.whatsapp.net", 0, false),
            ],
            filter: ChatFilter::Unread,
            ..Default::default()
        };
        s.apply_event(BackendEvent::ChatsLoaded {
            filter: ChatFilter::Unread,
            chats: vec![chat("a@s.whatsapp.net", 2, false)],
        });
        assert_eq!(s.chats.len(), 2);
    }

    #[test]
    fn jump_highlight_holds_then_fades_but_stays_during_chat_search() {
        let view = |_: &AppUiState, _: &mut rune::Cx<AppUiState>| rune::el();
        let mut rt = rune::Runtime::new(
            AppUiState::default(),
            view,
            (100.0, 100.0),
            rune::Env::new(true, 1.0),
        );
        let id = MessageId::new("m1");
        rt.update(|s, tx| {
            s.highlighted_message = Some(id.clone());
            assert!(!s.expire_highlight(10.0, tx));
            assert!(!s.expire_highlight(10.0 + HIGHLIGHT_HOLD_SECS - 0.1, tx));
            assert!(s.expire_highlight(10.0 + HIGHLIGHT_HOLD_SECS, tx));
            assert!(s.highlighted_message.is_none());
            assert_eq!(s.highlight_fading, Some(id.clone()));

            s.highlighted_message = Some(id.clone());
            s.chat_search.open = true;
            assert!(!s.expire_highlight(100.0, tx));
            assert!(!s.expire_highlight(200.0, tx));
            assert_eq!(s.highlighted_message, Some(id.clone()));
        });
    }

    #[test]
    fn chats_loaded_prefetches_top_chats_once() {
        let mut s = AppUiState::default();
        let chats: Vec<ChatSummary> = (0..12)
            .map(|i| chat(&format!("c{i}@s.whatsapp.net"), 0, false))
            .collect();
        s.history_loaded.insert(chats[0].id.clone());
        s.apply_event(BackendEvent::ChatsLoaded {
            filter: ChatFilter::All,
            chats: chats.clone(),
        });
        let loads = |s: &AppUiState| {
            s.dispatched_commands
                .iter()
                .filter(|c| matches!(c, UiCommand::LoadMessages { before: None, .. }))
                .count()
        };
        assert_eq!(loads(&s), PREFETCH_CHATS - 1);
        s.apply_event(BackendEvent::ChatsLoaded {
            filter: ChatFilter::All,
            chats,
        });
        assert_eq!(loads(&s), PREFETCH_CHATS - 1);
    }

    #[test]
    fn cancel_edit_preserving_draft_restores_text_and_toast_soft_breaks() {
        let mut s = AppUiState {
            editing_message: Some((ChatId::new("a@s.whatsapp.net"), MessageId::new("m1"))),
            stashed_draft_for_edit: Some("keep me".into()),
            composer_draft: TextEdit::new("edited body"),
            ..Default::default()
        };
        s.cancel_edit_preserving_draft();
        assert!(s.editing_message.is_none());
        assert_eq!(s.composer_draft.text, "keep me");

        s.push_toast("x".repeat(200), true);
        let msg = &s.toasts[0].message;
        assert!(msg.contains('\u{200B}'));
        assert!(msg.chars().filter(|&c| c != '\u{200B}').count() <= 120);
    }

    #[test]
    fn chat_merged_migrates_active_chat_and_draft_without_closing() {
        let lid = ChatId::new("123@lid");
        let pn = ChatId::new("555@s.whatsapp.net");
        let mut s = AppUiState {
            chats: vec![chat("123@lid", 0, false)],
            active_chat: Some(lid.clone()),
            composer_draft: TextEdit::new("unsent draft"),
            ..Default::default()
        };
        s.apply_event(BackendEvent::ChatMerged {
            from: lid,
            into: chat("555@s.whatsapp.net", 0, false),
        });
        assert_eq!(s.active_chat, Some(pn));
        assert_eq!(s.composer_draft.text, "unsent draft");
        assert_eq!(s.chats.len(), 1);
    }

    #[test]
    fn mark_unread_on_active_chat_stays_unread_and_archived_preserved() {
        let a = ChatId::new("a@s.whatsapp.net");
        let mut arch = chat("arch@s.whatsapp.net", 2, false);
        arch.archived = true;
        let mut s = AppUiState {
            chats: vec![chat("a@s.whatsapp.net", 0, false), arch],
            active_chat: Some(a.clone()),
            window_focused: true,
            window_visible: true,
            ..Default::default()
        };
        s.manually_marked_unread.insert(a.clone());
        s.apply_event(BackendEvent::ChatUpserted(chat(
            "a@s.whatsapp.net",
            1,
            false,
        )));
        assert_eq!(s.chats[0].unread_count, 1);
        assert!(s.dispatched_commands.is_empty());

        s.apply_event(BackendEvent::ChatsLoaded {
            filter: ChatFilter::All,
            chats: vec![chat("a@s.whatsapp.net", 1, false)],
        });
        assert!(
            s.chats
                .iter()
                .any(|c| c.id.as_str() == "arch@s.whatsapp.net")
        );
    }

    #[test]
    fn out_of_window_upsert_ignored_and_deleted_target_invalidates_edit_and_reply() {
        let a = ChatId::new("a@s.whatsapp.net");
        let mut s = AppUiState {
            active_chat: Some(a.clone()),
            editing_message: Some((a.clone(), MessageId::new("m2"))),
            stashed_draft_for_edit: Some("my draft".into()),
            composer_draft: TextEdit::new("editing"),
            reply_to: Some(QuotedMessage {
                message_id: MessageId::new("m2"),
                sender_name: "Ana".into(),
                preview: "hi".into(),
                thumbnail_path: None,
                remote_jid: None,
            }),
            ..Default::default()
        };
        s.history_loaded.insert(a.clone());
        s.messages.insert(
            a.clone(),
            vec![
                incoming_msg("a@s.whatsapp.net", "m1", 2_000),
                incoming_msg("a@s.whatsapp.net", "m2", 3_000),
            ],
        );

        assert!(!s.apply_event(BackendEvent::MessageUpserted(incoming_msg(
            "a@s.whatsapp.net",
            "old",
            100,
        ))));
        assert_eq!(s.messages.get(&a).unwrap().len(), 2);

        let mut deleted = incoming_msg("a@s.whatsapp.net", "m2", 3_000);
        deleted.deleted = true;
        s.apply_event(BackendEvent::MessageUpserted(deleted));
        assert!(s.editing_message.is_none());
        assert_eq!(s.composer_draft.text, "my draft");
        assert!(s.reply_to.is_none());
    }

    #[test]
    fn auto_read_waits_for_bottom_and_partial_clear_invalidates_targets_and_chat_merged_merges_drafts()
     {
        let a = ChatId::new("a@s.whatsapp.net");
        let mut s = AppUiState {
            chats: vec![chat("a@s.whatsapp.net", 1, false)],
            active_chat: Some(a.clone()),
            window_focused: true,
            window_visible: true,
            timeline_at_bottom: false,
            ..Default::default()
        };
        s.apply_event(BackendEvent::ChatUpserted(chat(
            "a@s.whatsapp.net",
            2,
            false,
        )));
        assert_eq!(s.chats[0].unread_count, 2);
        assert!(s.dispatched_commands.is_empty());

        s.timeline_at_bottom = true;
        assert!(s.mark_active_chat_read());
        assert_eq!(s.chats[0].unread_count, 0);
        assert!(
            s.dispatched_commands
                .contains(&UiCommand::MarkRead { chat: a.clone() })
        );

        s.editing_message = Some((a.clone(), MessageId::new("cleared-id")));
        s.stashed_draft_for_edit = Some("stashed".into());
        s.reply_to = Some(QuotedMessage {
            message_id: MessageId::new("cleared-id"),
            sender_name: "Ana".into(),
            preview: "old".into(),
            thumbnail_path: None,
            remote_jid: None,
        });
        s.apply_event(BackendEvent::MessagesLoaded {
            chat: a.clone(),
            before: None,
            messages: vec![incoming_msg("a@s.whatsapp.net", "starred-survivor", 5_000)],
            has_more: false,
        });
        assert!(s.editing_message.is_none());
        assert_eq!(s.composer_draft.text, "stashed");
        assert!(s.reply_to.is_none());

        let lid = ChatId::new("lid-merge@lid");
        let pn = ChatId::new("pn-merge@s.whatsapp.net");
        s.drafts.insert(lid.clone(), "lid draft".into());
        s.drafts.insert(pn.clone(), "pn draft".into());
        s.forward_dialog = Some(ForwardDialogState {
            from_chat: lid.clone(),
            message_ids: vec![MessageId::new("m1")],
            query: TextEdit::default(),
            selected: HashSet::from([lid.clone()]),
        });
        s.apply_event(BackendEvent::ChatMerged {
            from: lid,
            into: chat("pn-merge@s.whatsapp.net", 0, false),
        });
        assert_eq!(
            s.drafts.get(&pn).map(String::as_str),
            Some("pn draft\nlid draft")
        );
        let fwd = s.forward_dialog.as_ref().unwrap();
        assert_eq!(fwd.from_chat, pn);
        assert!(fwd.selected.contains(&pn));
    }

    #[test]
    fn toasts_auto_expire_and_cancel_edit_restores_stashed_reply() {
        let mut s = AppUiState::default();
        let quote = QuotedMessage {
            message_id: MessageId::new("q1"),
            sender_name: "Ana".into(),
            preview: "original".into(),
            thumbnail_path: None,
            remote_jid: None,
        };
        s.editing_message = Some((ChatId::new("a@s.whatsapp.net"), MessageId::new("m1")));
        s.stashed_draft_for_edit = Some("draft".into());
        s.stashed_reply_for_edit = Some(quote.clone());
        s.cancel_edit_preserving_draft();
        assert_eq!(s.composer_draft.text, "draft");
        assert_eq!(s.reply_to, Some(quote));

        s.push_toast("Copied", false);
        assert_eq!(s.toasts.len(), 1);
        let mut rt = rune::Runtime::new(
            s,
            |_, _| rune::el(),
            (400.0, 300.0),
            rune::Env::new(true, 1.0),
        );
        rt.update(|s, tx| {
            assert!(!s.expire_toasts(10.0, tx));
            assert_eq!(s.toasts.len(), 1);
            assert!(!s.expire_toasts(13.5, tx));
            assert_eq!(s.toasts.len(), 1);
            assert!(s.expire_toasts(14.1, tx));
            assert!(s.toasts.is_empty());
        });
    }

    #[test]
    fn remote_history_request_uses_oldest_message_and_deduplicates() {
        let mut s = AppUiState::default();
        let a = ChatId::new("a@s.whatsapp.net");
        let mut oldest = incoming_msg("a@s.whatsapp.net", "m1", 900);
        oldest.outgoing = true;
        s.messages.insert(
            a.clone(),
            vec![oldest, incoming_msg("a@s.whatsapp.net", "m2", 2_000)],
        );
        s.request_remote_history(&a);
        assert!(s.dispatched_commands.is_empty());

        s.connection = ConnectionState::Connected;
        s.request_remote_history(&a);
        assert!(s.fetching_remote_history.contains(&a));
        assert_eq!(
            s.dispatched_commands,
            [UiCommand::FetchRemoteHistory {
                chat: a.clone(),
                oldest_id: MessageId::new("m1"),
                oldest_from_me: true,
                oldest_timestamp: 900,
                count: DEFAULT_MESSAGE_PAGE_SIZE as u32,
            }]
        );
        s.request_remote_history(&a);
        assert_eq!(s.dispatched_commands.len(), 1);

        s.active_chat = Some(a.clone());
        assert!(s.apply_event(BackendEvent::RemoteHistoryFetched {
            chat: a.clone(),
            added: 0,
        }));
        assert!(!s.fetching_remote_history.contains(&a));
        assert!(s.remote_history_exhausted.contains(&a));
        s.request_remote_history(&a);
        assert_eq!(s.dispatched_commands.len(), 1);
    }

    #[test]
    fn contacts_directory_and_chat_started_state_workflow() {
        let mut s = AppUiState::default();
        let contact = |id: &str, name: &str| ContactInfo {
            id: UserId::new(id),
            name: Some(name.into()),
            push_name: None,
            phone: None,
            about: None,
            avatar_path: None,
        };
        let zoe = contact("zoe@s.whatsapp.net", "Zoe");
        let ana = contact("ana@s.whatsapp.net", "Ana");
        assert!(s.apply_event(BackendEvent::ContactsLoaded(vec![
            zoe.clone(),
            ana.clone()
        ])));
        assert_eq!(s.contact_directory.len(), 2);
        assert_eq!(
            s.contact_directory
                .iter()
                .map(|c| c.display_name())
                .collect::<Vec<_>>(),
            ["Ana", "Zoe"]
        );
        assert_eq!(s.contacts.get(&ana.id), Some(&ana));

        let mut renamed = ana.clone();
        renamed.name = Some("Ana Updated".into());
        s.info_drawer_open = true;
        assert!(s.apply_event(BackendEvent::ContactInfoLoaded(renamed.clone())));
        assert_eq!(s.contacts.get(&ana.id), Some(&renamed));
        assert_eq!(s.contact_directory[0].name.as_deref(), Some("Ana Updated"));

        s.open_new_chat();
        assert!(s.new_chat_open);
        assert!(s.new_chat_query.focused);
        assert_eq!(s.dispatched_commands.last(), Some(&UiCommand::LoadContacts));
        s.close_new_chat();
        assert!(!s.new_chat_open);
        assert!(s.new_chat_query.text.is_empty());

        s.open_new_chat();
        let target = ChatId::new("zoe@s.whatsapp.net");
        s.chats.push(chat("zoe@s.whatsapp.net", 0, false));
        assert!(s.apply_event(BackendEvent::ChatStarted(target.clone())));
        assert!(!s.new_chat_open);
        assert_eq!(s.active_chat, Some(target.clone()));
        assert!(
            s.dispatched_commands
                .contains(&UiCommand::OpenChat { chat: target })
        );
    }

    #[test]
    fn starred_messages_scope_unstar_and_close_workflow() {
        let mut s = AppUiState::default();
        let a = ChatId::new("a@s.whatsapp.net");
        let mut m1 = incoming_msg("a@s.whatsapp.net", "m1", 100);
        m1.starred = true;
        let mut m2 = incoming_msg("b@s.whatsapp.net", "m2", 200);
        m2.starred = true;

        s.open_starred(None);
        assert!(s.starred_open && s.starred_loading);
        assert!(s.dispatched_commands.contains(&UiCommand::LoadStarredMessages {
            chat: None,
            limit: crate::ui::starred::STARRED_LIMIT,
        }));
        assert!(!s.apply_event(BackendEvent::StarredMessagesLoaded {
            chat: Some(a.clone()),
            messages: vec![m1.clone()],
        }));
        assert!(
            s.apply_event(BackendEvent::StarredMessagesLoaded {
                chat: None,
                messages: vec![m2.clone(), m1.clone()],
            })
        );
        assert_eq!(s.starred_messages.len(), 2);
        assert!(!s.starred_loading);

        s.dispatched_commands.clear();
        s.open_starred(Some(a.clone()));
        assert_eq!(s.starred_chat, Some(a.clone()));
        assert!(s.dispatched_commands.contains(&UiCommand::LoadStarredMessages {
            chat: Some(a.clone()),
            limit: crate::ui::starred::STARRED_LIMIT,
        }));
        assert!(
            s.apply_event(BackendEvent::StarredMessagesLoaded {
                chat: Some(a.clone()),
                messages: vec![m1.clone()],
            })
        );
        assert_eq!(s.starred_messages.len(), 1);

        let mut unstarred = m1;
        unstarred.starred = false;
        assert!(s.apply_event(BackendEvent::MessageUpserted(unstarred)));
        assert!(s.starred_messages.is_empty());

        s.close_starred();
        assert!(!s.starred_open && s.starred_chat.is_none());
        assert!(s.starred_messages.is_empty() && !s.starred_loading);
    }

    #[test]
    fn clear_chat_confirmation_defaults_to_keeping_starred_messages() {
        let mut s = AppUiState::default();
        let a = ChatId::new("a@s.whatsapp.net");
        s.clear_chat_delete_starred = true;
        s.request_clear_chat(a.clone());
        assert_eq!(s.confirm_clear_chat, Some(a));
        assert!(!s.clear_chat_delete_starred);
        s.clear_chat_delete_starred = true;
        s.cancel_clear_chat();
        assert!(s.confirm_clear_chat.is_none());
        assert!(!s.clear_chat_delete_starred);
    }

    #[test]
    fn disconnect_clears_fetching_remote_history_and_merge_migrates_flags() {
        let lid = ChatId::new("123@lid");
        let pn = ChatId::new("555@s.whatsapp.net");
        let mut s = AppUiState {
            connection: ConnectionState::Connected,
            ..Default::default()
        };
        s.messages
            .insert(lid.clone(), vec![incoming_msg("123@lid", "m1", 900)]);
        s.remote_history_exhausted.insert(pn.clone());
        s.request_remote_history(&lid);
        assert!(s.fetching_remote_history.contains(&lid));

        s.apply_event(BackendEvent::ChatMerged {
            from: lid,
            into: chat("555@s.whatsapp.net", 0, false),
        });
        assert!(s.fetching_remote_history.contains(&pn));
        assert!(s.remote_history_exhausted.contains(&pn));

        assert!(s.apply_event(BackendEvent::ConnectionChanged(
            ConnectionState::Disconnected {
                reason: "offline".into(),
            },
        )));
        assert!(s.fetching_remote_history.is_empty());
    }

    #[test]
    fn view_once_media_downloads_opens_once_and_cleans_up_on_close() {
        let mut s = AppUiState::default();
        let chat_id = ChatId::new("ana@s.whatsapp.net");
        let path = std::env::temp_dir().join(format!(
            "whatsapp-rune-view-once-{}.jpg",
            std::process::id()
        ));
        std::fs::write(&path, b"view").unwrap();
        let mut msg = incoming_msg("ana@s.whatsapp.net", "vo1", 1_000);
        msg.view_once = true;
        msg.kind = MessageKind::Image {
            media: crate::domain::MediaMeta {
                mime_type: "image/jpeg".into(),
                local_path: Some(path.clone()),
                status: MediaStatus::NotDownloaded,
                ..crate::domain::MediaMeta::default()
            },
            caption: None,
        };
        s.active_chat = Some(chat_id.clone());
        s.messages.insert(chat_id.clone(), vec![msg.clone()]);
        s.request_view_once_open(chat_id.clone(), msg.id.clone());
        assert_eq!(s.pending_view_once_open, Some((chat_id.clone(), msg.id.clone())));
        assert!(s.dispatched_commands.contains(&UiCommand::DownloadMedia {
            chat: chat_id.clone(),
            message_id: msg.id.clone(),
        }));
        assert!(s.apply_event(BackendEvent::MediaUpdated {
            chat: chat_id.clone(),
            message_id: msg.id.clone(),
            media: crate::domain::MediaMeta {
                mime_type: "image/jpeg".into(),
                local_path: Some(path.clone()),
                status: MediaStatus::Ready,
                ..crate::domain::MediaMeta::default()
            },
        }));
        assert!(s.pending_view_once_open.is_none());
        assert!(s.lightbox.is_some());
        assert!(s.message(&chat_id, &msg.id).unwrap().view_once_opened);
        assert!(s.dispatched_commands.contains(&UiCommand::MarkViewOnceOpened {
            chat: chat_id.clone(),
            message_id: msg.id.clone(),
        }));
        s.close_lightbox();
        assert!(!path.exists());
        let stored = s.message(&chat_id, &msg.id).unwrap();
        assert_eq!(stored.kind.media().unwrap().status, MediaStatus::NotDownloaded);
        assert!(stored.kind.media().unwrap().local_path.is_none());
    }

    #[test]
    fn stickers_loaded_event_replaces_visible_catalog() {
        let mut s = AppUiState::default();
        assert!(!s.stickers_loaded);
        let entry = StickerEntry {
            filehash: "hash".into(),
            path: PathBuf::from("sticker.webp"),
            favorite: true,
            recent: true,
            last_used: 10,
            width: Some(512),
            height: Some(512),
        };
        assert!(s.apply_event(BackendEvent::StickersLoaded(vec![entry.clone()])));
        assert!(s.stickers_loaded);
        assert_eq!(s.stickers, vec![entry]);
        assert!(!s.apply_event(BackendEvent::StickersLoaded(s.stickers.clone())));
    }

    #[test]
    fn multi_select_orders_bulk_actions_and_clears_on_switch_and_escape() {
        let a = ChatId::new("a@s.whatsapp.net");
        let b = ChatId::new("b@s.whatsapp.net");
        let mut s = AppUiState {
            chats: vec![chat("a@s.whatsapp.net", 0, false), chat("b@s.whatsapp.net", 0, false)],
            active_chat: Some(a.clone()),
            ..Default::default()
        };
        s.messages.insert(
            a.clone(),
            vec![
                incoming_msg("a@s.whatsapp.net", "m1", 100),
                incoming_msg("a@s.whatsapp.net", "m2", 200),
                incoming_msg("a@s.whatsapp.net", "m3", 300),
            ],
        );
        assert!(s.begin_message_selection(&a, &MessageId::new("m3")));
        s.toggle_message_selection(&a, &MessageId::new("m1"));
        assert_eq!(
            s.selected_message_ids_in_order(&a),
            vec![MessageId::new("m1"), MessageId::new("m3")]
        );
        assert!(s.selected_should_star(&a));
        assert!(s.toggle_selected_stars(&a));
        assert!(s.message(&a, &MessageId::new("m1")).unwrap().starred);
        assert!(s.message(&a, &MessageId::new("m3")).unwrap().starred);
        assert_eq!(
            s.dispatched_commands
                .iter()
                .filter(|command| matches!(
                    command,
                    UiCommand::SetStarred { starred: true, .. }
                ))
                .count(),
            2
        );
        assert!(!s.selected_should_star(&a));
        assert!(s.toggle_selected_stars(&a));
        assert!(!s.message(&a, &MessageId::new("m1")).unwrap().starred);
        assert!(!s.message(&a, &MessageId::new("m3")).unwrap().starred);

        s.dispatched_commands.clear();
        assert!(s.delete_selected_for_me(&a));
        assert!(s.selected_messages.is_none());
        assert_eq!(
            s.dispatched_commands
                .iter()
                .filter(|command| matches!(
                    command,
                    UiCommand::DeleteMessage {
                        for_everyone: false,
                        ..
                    }
                ))
                .count(),
            2
        );

        s.begin_message_selection(&a, &MessageId::new("m2"));
        s.select_chat(b);
        assert!(s.selected_messages.is_none());

        s.active_chat = Some(a.clone());
        s.begin_message_selection(&a, &MessageId::new("m1"));
        assert!(s.selection_active_for(&a));
        assert!(crate::ui::root::close_topmost_overlay(&mut s));
        assert!(s.selected_messages.is_none());
    }

    #[test]
    fn admin_delete_eligibility_and_bulk_confirm_workflow() {
        use crate::domain::GroupParticipant;
        let group = ChatId::new("1203630000@g.us");
        let own = UserId::new("15559999999@s.whatsapp.net");
        let member = |id: &str, admin: bool| GroupParticipant {
            id: UserId::new(id),
            name: Some(id.into()),
            is_admin: admin,
            is_super_admin: false,
            wire: None,
        };
        let mut group_chat = chat("1203630000@g.us", 0, false);
        group_chat.kind = ChatKind::Group;
        let mut s = AppUiState {
            chats: vec![group_chat],
            own_user_id: Some(own.clone()),
            active_chat: Some(group.clone()),
            ..Default::default()
        };
        s.group_info.insert(
            group.clone(),
            GroupInfo {
                id: group.clone(),
                subject: "Team".into(),
                description: None,
                owner: None,
                created_at: None,
                participants: vec![
                    member("15559999999@s.whatsapp.net", true),
                    member("15550001111@s.whatsapp.net", false),
                ],
                admins_only: false,
                ephemeral_expiration: 0,
                locked: false,
                membership_approval: false,
                member_add_mode_all: false,
                invite_link: None,
                is_community: false,
                is_announcement_group: false,
                linked_parent_id: None,
            },
        );
        let incoming = incoming_msg("1203630000@g.us", "incoming", 100);
        let mut outgoing = incoming.clone();
        outgoing.id = MessageId::new("own");
        outgoing.outgoing = true;
        s.messages
            .insert(group.clone(), vec![incoming, outgoing]);
        assert!(s.is_own_user_group_admin(&group));
        assert!(s.begin_message_selection(&group, &MessageId::new("incoming")));
        assert!(s.selected_can_delete_for_everyone(&group));
        s.toggle_message_selection(&group, &MessageId::new("own"));
        assert!(s.selected_can_delete_for_everyone(&group));
        assert!(s.request_delete_selected_for_everyone(&group));
        assert!(s.confirm_bulk_delete_for_everyone.is_some());
        s.dispatched_commands.clear();
        assert!(s.confirm_delete_selected_for_everyone());
        assert!(s.confirm_bulk_delete_for_everyone.is_none());
        assert!(s.selected_messages.is_none());
        let deleted: Vec<_> = s
            .dispatched_commands
            .iter()
            .filter_map(|command| match command {
                UiCommand::DeleteMessage {
                    message_id,
                    for_everyone: true,
                    ..
                } => Some(message_id.clone()),
                _ => None,
            })
            .collect();
        assert_eq!(deleted.len(), 2);

        let mut demoted = s.group_info.get(&group).unwrap().clone();
        demoted.participants[0].is_admin = false;
        s.group_info.insert(group.clone(), demoted);
        assert!(!s.is_own_user_group_admin(&group));
        s.begin_message_selection(&group, &MessageId::new("incoming"));
        assert!(!s.selected_can_delete_for_everyone(&group));
        s.begin_message_selection(&group, &MessageId::new("own"));
        assert!(s.selected_can_delete_for_everyone(&group));
    }

    #[test]
    fn reply_privately_and_message_info_state_workflow() {
        let group = ChatId::new("1203630000@g.us");
        let bob = ChatId::new("15550002222@s.whatsapp.net");
        let mut group_chat = chat("1203630000@g.us", 0, false);
        group_chat.kind = ChatKind::Group;
        let mut s = AppUiState {
            chats: vec![group_chat],
            active_chat: Some(group.clone()),
            ..Default::default()
        };
        s.contacts.insert(
            UserId::new(bob.as_str()),
            ContactInfo {
                id: UserId::new(bob.as_str()),
                name: Some("Bob".into()),
                push_name: None,
                phone: None,
                about: None,
                avatar_path: None,
            },
        );
        let mut msg = incoming_msg("1203630000@g.us", "g1", 100);
        msg.sender_id = UserId::new(bob.as_str());
        msg.sender_name = "Bob".into();
        msg.kind = MessageKind::Text("hello group".into());
        s.messages.insert(group.clone(), vec![msg.clone()]);

        assert!(s.start_private_reply(&group, &msg.id));
        assert_eq!(s.active_chat, Some(bob.clone()));
        let quote = s.reply_to.as_ref().expect("private reply staged");
        assert_eq!(quote.message_id, msg.id);
        assert_eq!(quote.remote_jid, Some(group.clone()));
        assert!(s.chats.iter().any(|chat| chat.id == bob && chat.title == "Bob"));
        s.composer_draft = TextEdit::new("private reply");
        assert!(crate::ui::composer::submit_composer(&mut s));
        assert!(s.dispatched_commands.iter().any(|command| matches!(
            command,
            UiCommand::SendText {
                chat,
                text,
                reply_to,
                reply_chat,
                ..
            } if chat == &bob
                && text == "private reply"
                && reply_to.as_ref() == Some(&msg.id)
                && reply_chat.as_ref() == Some(&group)
        )));

        s.dispatched_commands.clear();
        s.open_message_info(&group, &msg.id);
        assert!(s.message_info.is_some());
        assert_eq!(
            s.dispatched_commands.last(),
            Some(&UiCommand::LoadMessageInfo {
                chat: group.clone(),
                message_id: msg.id.clone(),
            })
        );
        let receipts = vec![MessageReceiptEntry {
            user_id: UserId::new(bob.as_str()),
            user_name: Some("Bob".into()),
            delivered_at: Some(10),
            read_at: Some(11),
            played_at: None,
        }];
        assert!(s.apply_event(BackendEvent::MessageInfoLoaded {
            chat: group.clone(),
            message_id: msg.id.clone(),
            receipts: receipts.clone(),
        }));
        let info = s.message_info.as_ref().unwrap();
        assert!(info.loaded);
        assert_eq!(info.receipts, receipts);
        assert!(crate::ui::root::close_topmost_overlay(&mut s));
        assert!(s.message_info.is_none());
    }

    #[test]
    fn gallery_open_load_tabs_downloads_and_removals_workflow() {
        let mut s = AppUiState::default();
        let chat_id = ChatId::new("ana@s.whatsapp.net");
        let mut photo = incoming_msg("ana@s.whatsapp.net", "photo", 1_000);
        photo.kind = MessageKind::Image {
            media: crate::domain::MediaMeta::default(),
            caption: Some("beach".into()),
        };
        let note = incoming_msg("ana@s.whatsapp.net", "note", 2_000);

        s.open_gallery(chat_id.clone());
        let gallery = s.gallery.as_ref().unwrap();
        assert_eq!(gallery.chat, chat_id);
        assert!(gallery.loading && gallery.messages.is_empty());
        assert_eq!(gallery.tab, GalleryTab::Media);
        assert!(s.dispatched_commands.contains(&UiCommand::LoadChatGallery {
            chat: chat_id.clone(),
            limit: crate::ui::gallery::GALLERY_LIMIT,
        }));

        assert!(s.apply_event(BackendEvent::ChatGalleryLoaded {
            chat: chat_id.clone(),
            messages: vec![note.clone(), photo.clone()],
        }));
        let gallery = s.gallery.as_ref().unwrap();
        assert!(!gallery.loading);
        assert_eq!(gallery.messages.len(), 2);
        assert_eq!(s.gallery_cache.get(&chat_id).map(Vec::len), Some(2));

        s.select_gallery_tab(GalleryTab::Links);
        assert_eq!(s.gallery.as_ref().unwrap().tab, GalleryTab::Links);
        assert!(s.request_gallery_download(&chat_id, &photo.id));
        assert!(s.dispatched_commands.contains(&UiCommand::DownloadMedia {
            chat: chat_id.clone(),
            message_id: photo.id.clone(),
        }));
        assert!(matches!(
            s.gallery
                .as_ref()
                .unwrap()
                .messages
                .iter()
                .find(|m| m.id == photo.id)
                .unwrap()
                .kind
                .media()
                .unwrap()
                .status,
            MediaStatus::Downloading(_)
        ));
        let ready = crate::domain::MediaMeta {
            mime_type: "image/jpeg".into(),
            local_path: Some(PathBuf::from("/tmp/photo.jpg")),
            status: MediaStatus::Ready,
            ..crate::domain::MediaMeta::default()
        };
        assert!(s.apply_event(BackendEvent::MediaUpdated {
            chat: chat_id.clone(),
            message_id: photo.id.clone(),
            media: ready.clone(),
        }));
        let gallery_photo = s
            .gallery
            .as_ref()
            .unwrap()
            .messages
            .iter()
            .find(|m| m.id == photo.id)
            .unwrap();
        assert_eq!(gallery_photo.kind.media(), Some(&ready));
        let cached_photo = s
            .gallery_cache
            .get(&chat_id)
            .unwrap()
            .iter()
            .find(|m| m.id == photo.id)
            .unwrap();
        assert_eq!(cached_photo.kind.media(), Some(&ready));

        assert!(s.apply_event(BackendEvent::MessageRemoved {
            chat: chat_id.clone(),
            message_id: note.id.clone(),
        }));
        assert!(s
            .gallery
            .as_ref()
            .is_some_and(|g| g.messages.len() == 1));

        s.close_gallery();
        assert!(s.gallery.is_none());
        assert!(s.gallery_cache.contains_key(&chat_id));
        s.open_gallery(chat_id.clone());
        let reopened = s.gallery.as_ref().unwrap();
        assert!(!reopened.loading);
        assert_eq!(reopened.messages.len(), 1);
    }

    #[test]
    fn search_filters_activate_empty_query_and_combine_with_query() {
        use crate::domain::SearchMediaFilter;

        let mut s = AppUiState::default();
        s.toggle_search_filter(SearchMediaFilter::Photos);
        assert_eq!(s.search_filter, Some(SearchMediaFilter::Photos));
        assert!(s.search_active);
        let request_id = s.global_search_request_id;
        assert_eq!(
            s.dispatched_commands.last(),
            Some(&UiCommand::Search {
                request_id,
                query: String::new(),
                chat: None,
                filter: Some(SearchMediaFilter::Photos),
                limit: 40,
            })
        );

        s.search_input = TextEdit::new("beach");
        s.toggle_search_filter(SearchMediaFilter::Links);
        assert_eq!(s.search_filter, Some(SearchMediaFilter::Links));
        let request_id = s.global_search_request_id;
        assert_eq!(
            s.dispatched_commands.last(),
            Some(&UiCommand::Search {
                request_id,
                query: "beach".into(),
                chat: None,
                filter: Some(SearchMediaFilter::Links),
                limit: 40,
            })
        );

        s.toggle_search_filter(SearchMediaFilter::Links);
        assert_eq!(s.search_filter, None);
        let request_id = s.global_search_request_id;
        assert_eq!(
            s.dispatched_commands.last(),
            Some(&UiCommand::Search {
                request_id,
                query: "beach".into(),
                chat: None,
                filter: None,
                limit: 40,
            })
        );

        s.search_input = TextEdit::default();
        s.toggle_search_filter(SearchMediaFilter::Videos);
        assert!(s.search_active);
        s.toggle_search_filter(SearchMediaFilter::Videos);
        assert!(!s.search_active && s.search_filter.is_none());

        let chat_id = ChatId::new("ana@s.whatsapp.net");
        s.search_filter = Some(SearchMediaFilter::Audio);
        s.trigger_search("hello".into(), Some(chat_id.clone()));
        let request_id = s.global_search_request_id;
        assert_eq!(
            s.dispatched_commands.last(),
            Some(&UiCommand::Search {
                request_id,
                query: "hello".into(),
                chat: Some(chat_id),
                filter: None,
                limit: 40,
            })
        );
    }

    #[test]
    fn contact_info_side_data_block_report_and_security_workflow() {
        let mut s = AppUiState::default();
        let user = UserId::new("ana@s.whatsapp.net");
        let chat_id = ChatId::new(user.as_str());
        s.active_chat = Some(chat_id.clone());
        s.info_drawer_open = true;
        let info = ContactInfo {
            id: user.clone(),
            name: Some("Ana".into()),
            push_name: None,
            phone: Some("15550001111".into()),
            about: None,
            avatar_path: None,
        };
        assert!(s.apply_event(BackendEvent::ContactInfoLoaded(info.clone())));
        assert!(s.common_groups_loaded.contains(&user));
        assert!(s.blocklist_loaded);
        assert!(s.dispatched_commands.contains(&UiCommand::LoadCommonGroups {
            user: user.clone(),
        }));
        assert!(s
            .dispatched_commands
            .contains(&UiCommand::LoadBlocklist));
        assert!(s.dispatched_commands.iter().any(|command| matches!(
            command,
            UiCommand::LoadChatGallery { chat, .. } if chat == &chat_id
        )));
        s.common_groups_loaded.clear();
        s.dispatched_commands.clear();
        s.apply_event(BackendEvent::ContactInfoLoaded(info));
        assert_eq!(s.dispatched_commands.len(), 2);
        assert!(s
            .dispatched_commands
            .contains(&UiCommand::LoadCommonGroups { user: user.clone() }));
        assert!(s.dispatched_commands.iter().any(|command| matches!(
            command,
            UiCommand::LoadChatGallery { chat, .. } if chat == &chat_id
        )));

        let group = GroupInfo {
            id: ChatId::new("120363000001@g.us"),
            subject: "Team".into(),
            description: None,
            owner: None,
            created_at: None,
            participants: vec![crate::domain::GroupParticipant {
                id: user.clone(),
                name: None,
                is_admin: false,
                is_super_admin: false,
                wire: None,
            }],
            admins_only: false,
            ephemeral_expiration: 0,
            locked: false,
            membership_approval: false,
            member_add_mode_all: false,
            invite_link: None,
            is_community: false,
            is_announcement_group: false,
            linked_parent_id: None,
        };
        assert!(s.apply_event(BackendEvent::CommonGroupsLoaded {
            user: user.clone(),
            groups: vec![group.clone()],
        }));
        assert_eq!(s.common_groups.get(&user), Some(&vec![group]));
        assert!(s.apply_event(BackendEvent::BlocklistLoaded(vec![user.clone()])));
        assert!(s.blocklist.contains(&user));
        assert!(!s.apply_event(BackendEvent::BlocklistLoaded(vec![user.clone()])));

        s.open_security_code(user.clone(), "Ana".into());
        assert!(s.security_code.as_ref().is_some_and(|state| state.loading));
        assert!(s
            .dispatched_commands
            .contains(&UiCommand::FetchSecurityCode { user: user.clone() }));
        let digits = "123456789012345678901234567890123456789012345678901234567890";
        assert!(s.apply_event(BackendEvent::SecurityCodeLoaded {
            user: user.clone(),
            digits: digits.into(),
            qr_data: None,
        }));
        let state = s.security_code.as_ref().unwrap();
        assert!(!state.loading);
        assert_eq!(state.digits, digits);
        assert!(!s.apply_event(BackendEvent::SecurityCodeLoaded {
            user: UserId::new("other@s.whatsapp.net"),
            digits: String::new(),
            qr_data: None,
        }));
        s.close_security_code();
        assert!(s.security_code.is_none());

        s.dispatched_commands.clear();
        s.open_report_dialog(chat_id.clone(), None, "Ana".into());
        assert!(!s.report_dialog.as_ref().unwrap().block_after);
        s.toggle_report_block();
        assert!(s.report_dialog.as_ref().unwrap().block_after);
        s.submit_report_dialog();
        assert!(s.report_dialog.is_none());
        assert_eq!(
            s.dispatched_commands,
            [UiCommand::ReportSpam {
                chat: chat_id.clone(),
                message_id: None,
                block_after: true,
            }]
        );

        s.dispatched_commands.clear();
        s.request_block_contact(user.clone());
        assert_eq!(s.confirm_block_user, Some(user.clone()));
        s.cancel_block_contact();
        assert!(s.confirm_block_user.is_none());
        s.request_block_contact(user.clone());
        s.confirm_block_contact();
        assert!(s.confirm_block_user.is_none());
        s.unblock_contact(user.clone());
        assert_eq!(
            s.dispatched_commands,
            [
                UiCommand::SetBlocked {
                    user: user.clone(),
                    blocked: true,
                },
                UiCommand::SetBlocked {
                    user,
                    blocked: false,
                },
            ]
        );
    }

    #[test]
    fn jump_to_date_dispatches_and_accepts_around_page_without_pending_search() {
        let mut s = AppUiState::default();
        let chat_id = ChatId::new("ana@s.whatsapp.net");
        s.active_chat = Some(chat_id.clone());
        s.chat_search.date_popover_open = true;
        s.chat_search.date_input = TextEdit::new("2026-12-16");
        s.request_jump_to_date(chat_id.clone(), 1_797_379_200);
        assert!(!s.chat_search.date_popover_open);
        assert!(s.chat_search.date_input.text.is_empty());
        assert_eq!(
            s.dispatched_commands.last(),
            Some(&UiCommand::JumpToDate {
                chat: chat_id.clone(),
                timestamp: 1_797_379_200,
            })
        );

        let anchor = MessageId::new("m2");
        let messages = vec![incoming_msg("ana@s.whatsapp.net", "m2", 1_797_379_200)];
        assert!(s.apply_event(BackendEvent::MessagesAroundLoaded {
            chat: chat_id.clone(),
            anchor: anchor.clone(),
            messages,
        }));
        assert_eq!(s.highlighted_message, Some(anchor.clone()));
        assert_eq!(s.pending_reveal, Some((chat_id, anchor)));
    }

    #[test]
    fn nav_sections_switch_and_chats_clears_archive_filter() {
        let mut s = AppUiState::default();
        assert_eq!(s.nav_section, NavSection::Chats);
        s.nav_to(NavSection::Calls);
        assert_eq!(s.nav_section, NavSection::Calls);
        s.filter = ChatFilter::Archived;
        s.go_to_chats();
        assert_eq!(s.nav_section, NavSection::Chats);
        assert_eq!(s.filter, ChatFilter::All);
        assert_eq!(
            s.dispatched_commands.last(),
            Some(&UiCommand::LoadChats {
                filter: ChatFilter::All,
            })
        );

        s.dispatched_commands.clear();
        s.nav_to(NavSection::Status);
        s.toggle_archived_chats();
        assert_eq!(s.nav_section, NavSection::Chats);
        assert_eq!(s.filter, ChatFilter::Archived);
        assert_eq!(
            s.dispatched_commands.last(),
            Some(&UiCommand::LoadChats {
                filter: ChatFilter::Archived,
            })
        );
        s.toggle_archived_chats();
        assert_eq!(s.filter, ChatFilter::All);
        assert_eq!(
            s.dispatched_commands.last(),
            Some(&UiCommand::LoadChats {
                filter: ChatFilter::All,
            })
        );
    }

    #[test]
    fn own_profile_dialog_lifecycle_syncs_event_and_dispatches_edits() {
        let mut s = AppUiState::default();
        assert!(!s.own_profile_open);
        assert!(!s.has_blocking_modal());
        s.open_own_profile();
        assert!(s.own_profile_open);
        assert!(s.has_blocking_modal());
        assert_eq!(s.dispatched_commands.last(), Some(&UiCommand::LoadOwnProfile));

        let profile = OwnProfile {
            user_id: Some(UserId::new("15550000000@s.whatsapp.net")),
            push_name: "Alex Rivera".into(),
            about: Some("Building calm software".into()),
            about_emoji: Some("✨".into()),
            about_expires_at: None,
            username: Some("alexrivera".into()),
            phone: Some("15550000000".into()),
            avatar_path: None,
        };
        assert!(s.apply_event(BackendEvent::OwnProfileLoaded(profile.clone())));
        assert_eq!(s.own_profile.as_ref(), Some(&profile));
        assert_eq!(
            s.own_user_id,
            Some(UserId::new("15550000000@s.whatsapp.net"))
        );
        assert_eq!(s.own_profile_name_input.text, "Alex Rivera");
        assert_eq!(s.own_profile_about_input.text, "Building calm software");
        assert_eq!(s.own_profile_emoji_input.text, "✨");
        assert!(!s.apply_event(BackendEvent::OwnProfileLoaded(profile.clone())));

        s.own_profile_name_input = TextEdit::new("  Alex Updated  ");
        s.mark_own_profile_dirty();
        let updated = OwnProfile {
            push_name: "Server Name".into(),
            ..profile.clone()
        };
        assert!(s.apply_event(BackendEvent::OwnProfileLoaded(updated)));
        assert_eq!(s.own_profile_name_input.text, "  Alex Updated  ");
        s.submit_own_profile_name();
        assert_eq!(
            s.dispatched_commands.last(),
            Some(&UiCommand::SetOwnPushName {
                name: "Alex Updated".into(),
            })
        );

        s.own_profile_about_input = TextEdit::new("  Building things  ");
        s.own_profile_emoji_input = TextEdit::new(" 🔥 ");
        s.own_profile_duration = TextStatusDuration::Hours24;
        s.submit_own_text_status();
        assert_eq!(
            s.dispatched_commands.last(),
            Some(&UiCommand::SetOwnTextStatus {
                text: "Building things".into(),
                emoji: Some("🔥".into()),
                duration_secs: Some(86_400),
            })
        );

        let before = s.dispatched_commands.len();
        s.own_profile_name_input = TextEdit::new("   ");
        s.submit_own_profile_name();
        assert_eq!(s.dispatched_commands.len(), before);
        s.own_profile_about_input = TextEdit::default();
        s.own_profile_emoji_input = TextEdit::default();
        s.submit_own_text_status();
        assert_eq!(s.dispatched_commands.len(), before);
        assert!(s.toasts.iter().any(|toast| toast.is_error));

        s.clear_own_text_status();
        assert_eq!(
            s.dispatched_commands.last(),
            Some(&UiCommand::ClearOwnTextStatus)
        );
        assert!(s.own_profile_about_input.text.is_empty());
        assert!(s.own_profile_emoji_input.text.is_empty());

        s.submit_own_profile_picture(PathBuf::from("/tmp/photo.png"));
        assert_eq!(
            s.dispatched_commands.last(),
            Some(&UiCommand::SetOwnProfilePicture {
                path: PathBuf::from("/tmp/photo.png"),
            })
        );
        s.remove_own_profile_picture();
        assert_eq!(
            s.dispatched_commands.last(),
            Some(&UiCommand::RemoveOwnProfilePicture)
        );

        s.close_own_profile();
        assert!(!s.own_profile_open);
        assert!(!s.has_blocking_modal());
    }

#[test]
fn video_lightbox_and_chat_switch_stop_playback_and_clean_audio() {
    use crate::media::DecodedFrame;
    let dir = std::env::temp_dir().join(format!(
        "whatsapp-rune-video-state-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let chat_id = ChatId::new("ana@s.whatsapp.net");
    let other = ChatId::new("bob@s.whatsapp.net");
    let msg_id = MessageId::new("video-1");
    let path = dir.join("clip.mp4");
    std::fs::write(&path, b"video").unwrap();
    let frame = || DecodedFrame {
        width: 2,
        height: 2,
        rgba: vec![255; 16],
        delay_secs: 0.5,
    };
    let mut s = AppUiState::default();
    let mut msg = incoming_msg("ana@s.whatsapp.net", "video-1", 1_000);
    msg.kind = MessageKind::Video {
        media: crate::domain::MediaMeta {
            mime_type: "video/mp4".into(),
            local_path: Some(path.clone()),
            status: MediaStatus::Ready,
            ..crate::domain::MediaMeta::default()
        },
        caption: Some("Clip".into()),
        duration_secs: Some(1),
        gif_playback: false,
    };
    s.chats = vec![chat("ana@s.whatsapp.net", 0, false), chat("bob@s.whatsapp.net", 0, false)];
    s.active_chat = Some(chat_id.clone());
    s.messages.insert(chat_id.clone(), vec![msg.clone()]);
    let audio = dir.join("audio.wav");
    std::fs::write(&audio, b"riff").unwrap();
    s.video_playback
        .load_decoded(
            chat_id.clone(),
            msg_id.clone(),
            path.clone(),
            false,
            vec![frame(), frame()],
            Some(audio.clone()),
        )
        .unwrap();
    s.video_playback.set_muted(false);
    s.video_playback.play();
    s.open_video_lightbox(VideoLightboxState::for_message(&msg, path.clone()));
    assert!(s.video_lightbox.is_some());
    assert!(s.has_blocking_modal());
    assert!(s.video_playback.is_playing());
    s.toggle_video_lightbox_playback();
    assert!(!s.video_playback.is_playing());
    s.toggle_video_lightbox_playback();
    assert!(s.video_playback.is_playing());
    s.toggle_video_mute();
    assert!(s.video_playback.muted());
    s.seek_video(0.5);
    assert!((s.video_playback.position_secs() - 0.5).abs() < 1e-6);
    s.select_chat(other.clone());
    assert!(s.video_lightbox.is_none());
    assert_eq!(s.video_playback.status(), None);
    assert!(!audio.exists());
    assert!(!s.has_blocking_modal());

    let mut s = AppUiState::default();
    s.video_playback
        .load_decoded(
            chat_id.clone(),
            msg_id.clone(),
            path.clone(),
            false,
            vec![frame()],
            None,
        )
        .unwrap();
    s.video_playback.play();
    s.open_video_lightbox(VideoLightboxState::for_message(&msg, path.clone()));
    s.close_video_lightbox();
    assert!(s.video_lightbox.is_none());
    assert_eq!(s.video_playback.status(), None);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn inline_gif_cache_plays_cached_animation_and_evicts() {
    use crate::media::{DecodedAnimation, DecodedFrame};
    let gif_id = MessageId::new("gif-1");
    let chat_id = ChatId::new("ana@s.whatsapp.net");
    let mut s = AppUiState::default();
    let frame = DecodedFrame {
        width: 2,
        height: 2,
        rgba: vec![128; 16],
        delay_secs: 0.25,
    };
    let animation = DecodedAnimation {
        width: 2,
        height: 2,
        frames: vec![frame.clone(), frame],
        total_duration_secs: 0.5,
    };
    let first = s.video_playback.image_for_frame(&animation.frames[0]);
    s.inline_gif_cache
        .insert(chat_id.clone(), gif_id.clone(), animation, first);
    assert!(s.inline_gif_cache.contains(&chat_id, &gif_id));
    assert!(s.inline_gif_cache.preview_image(&chat_id, &gif_id).is_some());
    s.start_video_playback(
        chat_id.clone(),
        gif_id.clone(),
        PathBuf::from("clip.gif"),
        true,
    );
    let status = s.video_playback.status().unwrap();
    assert!(status.playing && status.is_gif && status.looping && status.muted);
    s.toggle_inline_video(
        chat_id.clone(),
        gif_id.clone(),
        PathBuf::from("clip.gif"),
        true,
    );
    assert!(!s.video_playback.is_playing());
    s.close_video_lightbox();
    assert_eq!(s.video_playback.status(), None);

    for index in 0..12 {
        let frame = DecodedFrame {
            width: 2,
            height: 2,
            rgba: vec![index as u8; 16],
            delay_secs: 0.1,
        };
        let animation = DecodedAnimation {
            width: 2,
            height: 2,
            frames: vec![frame],
            total_duration_secs: 0.1,
        };
        s.inline_gif_cache.insert(
            chat_id.clone(),
            MessageId::new(format!("gif-{index}")),
            animation,
            None,
        );
    }
    assert!(s.inline_gif_cache.len() <= 8);
    assert!(
        s.inline_gif_cache
            .contains(&chat_id, &MessageId::new("gif-11"))
    );
    assert!(
        !s.inline_gif_cache
            .contains(&chat_id, &MessageId::new("gif-0"))
    );
}

}

#[test]
fn group_admin_events_update_invite_link_and_join_requests() {
    let mut s = AppUiState::default();
    let chat = ChatId::new("120363025@g.us");
    s.active_chat = Some(chat.clone());
    let mut info = crate::domain::GroupInfo {
        id: chat.clone(),
        subject: "Design Team".into(),
        description: None,
        owner: None,
        created_at: None,
        participants: Vec::new(),
        admins_only: false,
        ephemeral_expiration: 0,
        locked: false,
        membership_approval: true,
        member_add_mode_all: true,
        invite_link: Some("https://chat.whatsapp.com/AbCdEfGh".into()),
        is_community: false,
        is_announcement_group: false,
        linked_parent_id: None,
    };
    assert!(s.apply_event(BackendEvent::GroupInfoLoaded(info.clone())));
    assert_eq!(
        s.group_invite_links.get(&chat).map(String::as_str),
        Some("https://chat.whatsapp.com/AbCdEfGh")
    );
    assert!(s.group_info[&chat].membership_approval);
    assert!(s.group_info[&chat].member_add_mode_all);
    assert!(!s.apply_event(BackendEvent::GroupInfoLoaded(info.clone())));

    info.invite_link = None;
    let reset_link = "https://chat.whatsapp.com/ZyXwVuTs".to_owned();
    assert!(s.apply_event(BackendEvent::GroupInviteLinkLoaded {
        chat: chat.clone(),
        link: reset_link.clone(),
    }));
    assert_eq!(
        s.group_invite_links.get(&chat).map(String::as_str),
        Some(reset_link.as_str())
    );
    assert_eq!(
        s.group_info[&chat].invite_link.as_deref(),
        Some(reset_link.as_str())
    );
    assert!(!s.apply_event(BackendEvent::GroupInviteLinkLoaded {
        chat: chat.clone(),
        link: reset_link,
    }));

    let requests = vec![
        GroupJoinRequest {
            user_id: UserId::new("15550001111@s.whatsapp.net"),
            name: Some("Ada".into()),
            requested_at: 1_700_000_000,
        },
        GroupJoinRequest {
            user_id: UserId::new("15550002222@s.whatsapp.net"),
            name: None,
            requested_at: 1_700_000_100,
        },
    ];
    assert!(s.apply_event(BackendEvent::GroupJoinRequestsLoaded {
        chat: chat.clone(),
        requests: requests.clone(),
    }));
    assert!(s.group_join_requests_loaded.contains(&chat));
    assert_eq!(s.group_join_requests[&chat], requests);
    assert!(s.apply_event(BackendEvent::GroupJoinRequestsLoaded {
        chat: chat.clone(),
        requests: Vec::new(),
    }));
    assert!(s.group_join_requests[&chat].is_empty());
    assert!(!s.apply_event(BackendEvent::GroupJoinRequestsLoaded {
        chat,
        requests: Vec::new(),
    }));
}

#[test]
fn chat_started_closes_group_admin_dialogs_and_menus() {
    let mut s = AppUiState::default();
    let chat = ChatId::new("120363025@g.us");
    let user = UserId::new("15550001111@s.whatsapp.net");
    s.create_group_dialog = Some(CreateGroupDialogState {
        name: TextEdit::new("Team"),
        query: TextEdit::default(),
        avatar_path: None,
        selected: HashSet::new(),
    });
    s.join_group_dialog = Some(JoinGroupDialogState {
        input: TextEdit::new("AbCdEfGh"),
    });
    s.add_participants_dialog = Some(AddParticipantsDialogState {
        chat: chat.clone(),
        query: TextEdit::default(),
        selected: HashSet::new(),
    });
    s.participant_menu = Some((chat.clone(), user.clone()));
    s.confirm_leave_group = Some(chat.clone());
    assert!(s.has_blocking_modal());
    s.apply_event(BackendEvent::ChatStarted(chat.clone()));
    assert!(s.create_group_dialog.is_none());
    assert!(s.join_group_dialog.is_none());
    assert!(s.add_participants_dialog.is_none());
    assert!(s.participant_menu.is_none());
    assert!(s.confirm_leave_group.is_none());
    assert_eq!(s.active_chat, Some(chat));
}

#[test]
fn opening_settings_requests_privacy_and_blocklist_once_per_open() {
    let mut s = AppUiState {
        settings_open: true,
        ..AppUiState::default()
    };
    assert!(s.sync_settings_overlay());
    assert!(s.privacy_loading);
    assert_eq!(
        s.dispatched_commands,
        vec![UiCommand::LoadPrivacySettings, UiCommand::LoadBlocklist]
    );
    assert!(!s.sync_settings_overlay());
    assert_eq!(s.dispatched_commands.len(), 2);
    s.close_settings();
    assert!(!s.settings_open);
    assert!(!s.privacy_loading);
    s.open_settings();
    assert!(s.settings_open);
    assert_eq!(
        s.dispatched_commands,
        vec![
            UiCommand::LoadPrivacySettings,
            UiCommand::LoadBlocklist,
            UiCommand::LoadPrivacySettings,
            UiCommand::LoadBlocklist,
        ]
    );
}

#[test]
fn privacy_settings_event_and_blocklist_unblock_flow() {
    let mut s = AppUiState {
        privacy_loading: true,
        ..AppUiState::default()
    };
    let mut privacy = crate::domain::PrivacySettings {
        loaded: true,
        default_disappearing_secs: 604_800,
        ..crate::domain::PrivacySettings::default()
    };
    privacy.set_scope(
        crate::domain::PrivacySettingKind::LastSeen,
        Some(crate::domain::PrivacyScope::Contacts),
    );
    assert!(s.apply_event(BackendEvent::PrivacySettingsLoaded(privacy.clone())));
    assert_eq!(s.privacy, privacy);
    assert!(!s.privacy_loading);
    assert!(!s.apply_event(BackendEvent::PrivacySettingsLoaded(privacy)));

    let user = UserId::new("15550001111@s.whatsapp.net");
    assert!(s.apply_event(BackendEvent::BlocklistLoaded(vec![user.clone()])));
    assert!(s.blocklist_loaded);
    s.unblock_contact(user.clone());
    assert!(
        s.dispatched_commands
            .contains(&UiCommand::SetBlocked {
                user,
                blocked: false,
            })
    );
}

#[test]
fn keep_chats_archived_setting_loads_from_backend() {
    let mut s = AppUiState::default();
    assert!(s.settings.keep_chats_archived);
    let settings = AppSettings {
        keep_chats_archived: false,
        ..AppSettings::default()
    };
    assert!(s.apply_event(BackendEvent::SettingsLoaded(settings)));
    assert!(!s.settings.keep_chats_archived);
}

#[test]
fn visible_media_auto_download_respects_granular_flags_and_view_once() {
    use crate::domain::{
        MediaMeta, MediaStatus, MessageId, MessageItem, MessageKind, ReceiptState,
    };

    let chat_id = ChatId::new("ana@s.whatsapp.net");
    let make = |id: &str, kind: MessageKind, view_once: bool| MessageItem {
        id: MessageId::new(id),
        chat_id: chat_id.clone(),
        sender_id: UserId::new("ana@s.whatsapp.net"),
        sender_name: "Ana".into(),
        outgoing: false,
        timestamp: 1_000,
        kind,
        reply_to: None,
        reactions: Vec::new(),
        receipt: ReceiptState::Delivered,
        edited: false,
        deleted: false,
        starred: false,
        forwarded: false,
        mentions: Vec::new(),
        view_once,
        view_once_opened: false,
        kept: false,
        ephemeral_expiration: 0,
        link_preview: None,
    };
    let media = || MediaMeta {
        status: MediaStatus::NotDownloaded,
        ..MediaMeta::default()
    };
    let mut s = AppUiState::default();
    s.settings.auto_download_documents = true;
    s.messages.insert(
        chat_id.clone(),
        vec![
            make(
                "photo",
                MessageKind::Image {
                    media: media(),
                    caption: None,
                },
                false,
            ),
            make(
                "video",
                MessageKind::Video {
                    media: media(),
                    caption: None,
                    duration_secs: None,
                    gif_playback: false,
                },
                false,
            ),
            make(
                "doc",
                MessageKind::Document {
                    media: media(),
                    file_name: "a.pdf".into(),
                    caption: None,
                },
                false,
            ),
            make(
                "view-once",
                MessageKind::Image {
                    media: media(),
                    caption: None,
                },
                true,
            ),
        ],
    );
    assert!(s.download_visible_media(&chat_id, 0..4));
    assert_eq!(
        s.dispatched_commands,
        vec![
            UiCommand::DownloadMedia {
                chat: chat_id.clone(),
                message_id: MessageId::new("photo"),
            },
            UiCommand::DownloadMedia {
                chat: chat_id.clone(),
                message_id: MessageId::new("doc"),
            },
        ]
    );
    s.dispatched_commands.clear();
    s.messages.insert(
        chat_id.clone(),
        vec![make(
            "video",
            MessageKind::Video {
                media: media(),
                caption: None,
                duration_secs: None,
                gif_playback: true,
            },
            false,
        )],
    );
    s.settings.auto_download_videos = true;
    assert!(s.download_visible_media(&chat_id, 0..1));
    assert_eq!(
        s.dispatched_commands,
        vec![UiCommand::DownloadMedia {
            chat: chat_id.clone(),
            message_id: MessageId::new("video"),
        }]
    );
    s.dispatched_commands.clear();
    s.settings.auto_download_photos = false;
    s.messages.insert(
        chat_id.clone(),
        vec![make(
            "photo-2",
            MessageKind::Image {
                media: media(),
                caption: None,
            },
            false,
        )],
    );
    assert!(!s.download_visible_media(&chat_id, 0..1));
    assert!(s.dispatched_commands.is_empty());
}

#[cfg(test)]
mod label_lock_state_tests {
    use super::*;

    fn chat(id: &str) -> ChatSummary {
        ChatSummary {
            id: ChatId::new(id),
            kind: crate::domain::ChatKind::Direct,
            title: id.into(),
            avatar_path: None,
            initials: "A".into(),
            last_message_preview: String::new(),
            last_sender: None,
            last_media: None,
            last_message_ts: 1_000,
            last_message_outgoing: false,
            last_receipt: None,
            unread_count: 0,
            pinned: false,
            muted_until: None,
            archived: false,
            typing_users: Vec::new(),
            ephemeral_expiration: 0,
            pinned_message_id: None,
            pinned_until: None,
            favorite: false,
            locked: false,
            label_ids: Vec::new(),
        }
    }

    #[test]
    fn labels_loaded_updates_labels_filter_and_resets_removed_label_filter() {
        let mut s = AppUiState::default();
        let mut a = chat("a@s.whatsapp.net");
        a.label_ids = vec!["work".into()];
        a.favorite = true;
        let mut b = chat("b@s.whatsapp.net");
        b.locked = true;
        b.label_ids = vec!["work".into()];
        let mut c = chat("c@s.whatsapp.net");
        c.label_ids = vec!["family".into()];
        s.chats = vec![a, b, c];
        s.filter = ChatFilter::Label("work".into());
        let labels = vec![
            ChatLabel {
                id: "work".into(),
                name: "Work".into(),
                color: 2,
                order_index: 0,
            },
            ChatLabel {
                id: "family".into(),
                name: "Family".into(),
                color: 5,
                order_index: 1,
            },
        ];
        assert!(s.apply_event(BackendEvent::LabelsLoaded(labels.clone())));
        assert_eq!(s.labels, labels);
        assert!(s.labels_loaded);
        assert_eq!(s.filtered_chats().len(), 1);
        assert_eq!(s.filtered_chats()[0].id.as_str(), "a@s.whatsapp.net");
        assert!(!s.apply_event(BackendEvent::LabelsLoaded(labels)));
        assert!(!s.labels.is_empty());

        s.apply_event(BackendEvent::LabelsLoaded(Vec::new()));
        assert!(s.labels.is_empty());
        assert_eq!(s.filter, ChatFilter::All);
        assert_eq!(s.filtered_chats().len(), 2);
        assert_eq!(s.filtered_chats()[0].id.as_str(), "a@s.whatsapp.net");
        assert_eq!(s.filtered_chats()[1].id.as_str(), "c@s.whatsapp.net");
    }

    #[test]
    fn locked_chat_passcode_gate_unlocks_and_resets_when_leaving_locked_filter() {
        let mut s = AppUiState::default();
        let mut a = chat("a@s.whatsapp.net");
        a.locked = true;
        let mut b = chat("b@s.whatsapp.net");
        b.favorite = true;
        s.chats = vec![a, b];
        crate::ui::sidebar::set_filter(&mut s, ChatFilter::Locked);
        assert_eq!(s.filtered_chats().len(), 1);
        assert!(s.locked_chats_accessible());
        let (hash, salt) = crate::domain::make_chat_lock_passcode("1234");
        s.settings.chat_lock_passcode_hash = Some(hash);
        s.settings.chat_lock_passcode_salt = Some(salt);
        assert!(!s.locked_chats_accessible());
        assert!(!s.try_unlock_locked_chats("0000"));
        assert!(!s.locked_chats_accessible());
        assert_eq!(s.lock_gate_error.as_deref(), Some("Incorrect passcode"));
        assert!(s.try_unlock_locked_chats("1234"));
        assert!(s.locked_chats_accessible());
        assert_eq!(s.filtered_chats().len(), 1);

        crate::ui::sidebar::set_filter(&mut s, ChatFilter::All);
        assert!(!s.locked_chats_unlocked);
        assert_eq!(s.filtered_chats().len(), 1);
        assert_eq!(s.filtered_chats()[0].id.as_str(), "b@s.whatsapp.net");
        crate::ui::sidebar::set_filter(&mut s, ChatFilter::Favorites);
        assert_eq!(s.filtered_chats().len(), 1);
        assert_eq!(s.filtered_chats()[0].id.as_str(), "b@s.whatsapp.net");
        crate::ui::sidebar::set_filter(&mut s, ChatFilter::Locked);
        assert!(!s.locked_chats_accessible());
        assert_eq!(s.filtered_chats().len(), 1);
    }
    #[test]
    fn channels_select_live_updates_votes_and_dialog_lifecycle_work() {
        let mut s = AppUiState::default();
        let channel = ChatId::new("120363000000000001@newsletter");
        let summary = crate::domain::ChannelSummary {
            id: channel.clone(),
            name: "Design Weekly".into(),
            description: Some("Product updates".into()),
            invite_code: Some("AbCd1234".into()),
            subscriber_count: 1200,
            verified: true,
            muted: false,
            role: crate::domain::ChannelRole::Subscriber,
            avatar_path: None,
            preview_text: None,
            last_post_at: None,
        };
        assert!(s.apply_event(BackendEvent::ChannelsLoaded(vec![summary.clone()])));
        assert!(s.channels_loaded);
        assert_eq!(s.channels, vec![summary]);
        s.dispatched_commands.clear();

        s.select_channel(channel.clone());
        assert_eq!(s.selected_channel, Some(channel.clone()));
        assert_eq!(
            s.dispatched_commands,
            [
                UiCommand::LoadChannelPosts {
                    channel: channel.clone(),
                    before_server_id: None,
                },
                UiCommand::SubscribeChannelLive {
                    channel: channel.clone(),
                },
            ]
        );
        s.dispatched_commands.clear();

        let post = ChannelPost {
            server_id: 10,
            message_id: "POST10".into(),
            timestamp: 1_700_000_000,
            views_count: 5,
            kind: ChannelPostKind::Text("Hello".into()),
            reactions: Vec::new(),
            my_reaction: None,
            edited: false,
        };
        let poll = ChannelPost {
            server_id: 11,
            message_id: "POST11".into(),
            timestamp: 1_700_000_100,
            views_count: 0,
            kind: ChannelPostKind::Poll {
                question: "Ready?".into(),
                options: vec![
                    crate::domain::ChannelPollOption {
                        name: "Yes".into(),
                        vote_count: 2,
                    },
                    crate::domain::ChannelPollOption {
                        name: "No".into(),
                        vote_count: 1,
                    },
                ],
                my_votes: Vec::new(),
            },
            reactions: Vec::new(),
            my_reaction: None,
            edited: false,
        };
        assert!(s.apply_event(BackendEvent::ChannelPostsLoaded {
            channel: channel.clone(),
            posts: vec![poll.clone(), post.clone()],
            append_older: false,
        }));
        assert_eq!(s.channel_posts[&channel].len(), 2);
        assert_eq!(s.channel_posts[&channel][0].server_id, 10);
        assert_eq!(s.channel_oldest_server_id(&channel), Some(10));

        s.toggle_channel_reaction(channel.clone(), 10, "👍");
        let post_after = &s.channel_posts[&channel][0];
        assert_eq!(post_after.my_reaction.as_deref(), Some("👍"));
        assert_eq!(
            post_after.reactions,
            [ChannelReactionCount {
                emoji: "👍".into(),
                count: 1,
            }]
        );
        assert_eq!(
            s.dispatched_commands.last(),
            Some(&UiCommand::ReactToChannelPost {
                channel: channel.clone(),
                server_id: 10,
                emoji: "👍".into(),
            })
        );
        s.dispatched_commands.clear();
        s.toggle_channel_reaction(channel.clone(), 10, "👍");
        assert_eq!(s.channel_posts[&channel][0].my_reaction, None);
        assert!(s.channel_posts[&channel][0].reactions.is_empty());
        assert_eq!(
            s.dispatched_commands.last(),
            Some(&UiCommand::ReactToChannelPost {
                channel: channel.clone(),
                server_id: 10,
                emoji: String::new(),
            })
        );
        s.dispatched_commands.clear();

        s.vote_channel_poll(channel.clone(), 11, vec!["No".into()]);
        assert_eq!(
            s.dispatched_commands.last(),
            Some(&UiCommand::VoteChannelPoll {
                channel: channel.clone(),
                server_id: 11,
                option_names: vec!["No".into()],
            })
        );
        let kind = &s.channel_posts[&channel][1].kind;
        let ChannelPostKind::Poll {
            options, my_votes, ..
        } = kind
        else {
            panic!("poll expected");
        };
        assert_eq!(my_votes, &vec!["No".to_owned()]);
        assert_eq!(options[0].vote_count, 2);
        assert_eq!(options[1].vote_count, 2);
        s.dispatched_commands.clear();

        let mut live = post.clone();
        live.reactions = vec![ChannelReactionCount {
            emoji: "🔥".into(),
            count: 4,
        }];
        assert!(s.apply_event(BackendEvent::ChannelLiveUpdated {
            channel: channel.clone(),
            posts: vec![live],
        }));
        assert_eq!(
            s.channel_posts[&channel][0].reactions[0],
            ChannelReactionCount {
                emoji: "🔥".into(),
                count: 4,
            }
        );

        let older = ChannelPost {
            server_id: 5,
            message_id: "POST5".into(),
            timestamp: 1_699_999_900,
            views_count: 1,
            kind: ChannelPostKind::Revoked,
            reactions: Vec::new(),
            my_reaction: None,
            edited: false,
        };
        assert!(s.apply_event(BackendEvent::ChannelPostsLoaded {
            channel: channel.clone(),
            posts: vec![older],
            append_older: true,
        }));
        assert_eq!(s.channel_posts[&channel].len(), 3);
        assert_eq!(s.channel_posts[&channel][0].server_id, 5);

        crate::ui::channels::open_join_channel_dialog(&mut s);
        s.channel_join_dialog.as_mut().unwrap().input = TextEdit::new(
            "https://whatsapp.com/channel/AbCd1234",
        );
        s.dispatched_commands.clear();
        crate::ui::channels::close_join_channel_dialog(&mut s);
        assert!(s.channel_join_dialog.is_none());

        assert!(s.apply_event(BackendEvent::ChannelsLoaded(Vec::new())));
        assert!(s.channels.is_empty());
        assert_eq!(s.selected_channel, None);
        assert!(s.channel_posts.is_empty());
    }

}

#[cfg(test)]
mod community_comment_state_tests {
    use super::*;
    use crate::domain::ReceiptState;

    fn comment_message(chat: &str, id: &str, body: &str) -> MessageItem {
        MessageItem {
            id: MessageId::new(id),
            chat_id: ChatId::new(chat),
            sender_id: UserId::new("ana@s.whatsapp.net"),
            sender_name: "Ana".into(),
            outgoing: false,
            timestamp: 1_000,
            kind: MessageKind::Text(body.into()),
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
            link_preview: None,
        }
    }

    #[test]
    fn community_selection_subgroup_actions_and_deactivation_workflow() {
        let mut s = AppUiState::default();
        s.nav_to(NavSection::Communities);
        assert!(s
            .dispatched_commands
            .contains(&UiCommand::LoadCommunities));
        let community = ChatId::new("1203630001@g.us");
        let announcement = ChatId::new("1203630002@g.us");
        let joinable = ChatId::new("1203630003@g.us");
        let subgroups = vec![
            CommunitySubgroup {
                id: announcement.clone(),
                subject: "Announcements".into(),
                description: None,
                is_announcement: true,
                is_general: false,
                is_member: true,
                participant_count: Some(10),
            },
            CommunitySubgroup {
                id: joinable.clone(),
                subject: "Meetups".into(),
                description: None,
                is_announcement: false,
                is_general: false,
                is_member: false,
                participant_count: Some(4),
            },
        ];
        let summary = CommunitySummary {
            id: community.clone(),
            subject: "Design Community".into(),
            description: Some("Crits and meetups".into()),
            avatar_path: None,
            announcement_chat_id: Some(announcement.clone()),
            is_admin: true,
            subgroups: subgroups.clone(),
        };
        assert!(s.apply_event(BackendEvent::CommunitiesLoaded(vec![summary.clone()])));
        assert!(!s.apply_event(BackendEvent::CommunitiesLoaded(vec![summary])));
        assert!(s.is_announcement_chat(&announcement));
        assert!(!s.is_announcement_chat(&joinable));

        s.dispatched_commands.clear();
        s.select_community(community.clone());
        assert_eq!(s.selected_community, Some(community.clone()));
        assert_eq!(
            s.dispatched_commands.last(),
            Some(&UiCommand::LoadCommunitySubgroups {
                community: community.clone(),
            })
        );
        let mut joined = subgroups.clone();
        joined[1].is_member = true;
        assert!(s.apply_event(BackendEvent::CommunitySubgroupsLoaded {
            community: community.clone(),
            subgroups: joined.clone(),
        }));
        assert_eq!(s.community_subgroups[&community], joined);
        assert!(s.communities[0].subgroups[1].is_member);
        assert!(!s.apply_event(BackendEvent::CommunitySubgroupsLoaded {
            community: community.clone(),
            subgroups: joined,
        }));

        s.dispatched_commands.clear();
        s.join_subgroup(community.clone(), joinable.clone());
        assert_eq!(
            s.dispatched_commands.last(),
            Some(&UiCommand::JoinCommunitySubgroup {
                community: community.clone(),
                subgroup: joinable.clone(),
            })
        );

        s.dispatched_commands.clear();
        s.open_create_subgroup(community.clone());
        assert!(s.create_subgroup_dialog.is_some());
        assert!(s.dispatched_commands.contains(&UiCommand::LoadContacts));
        let user = UserId::new("bob@s.whatsapp.net");
        s.contact_directory.push(ContactInfo {
            id: user.clone(),
            name: Some("Bob".into()),
            push_name: None,
            phone: None,
            about: None,
            avatar_path: None,
        });
        if let Some(dialog) = s.create_subgroup_dialog.as_mut() {
            dialog.name = TextEdit::new("Portfolio reviews");
            dialog.selected.insert(user.clone());
        }
        s.submit_create_subgroup();
        assert!(s.create_subgroup_dialog.is_none());
        assert_eq!(
            s.dispatched_commands.last(),
            Some(&UiCommand::CreateCommunitySubgroup {
                community: community.clone(),
                name: "Portfolio reviews".into(),
                participants: vec![user],
            })
        );

        s.open_link_subgroup(community.clone());
        assert!(s.link_subgroup_dialog.is_some());
        s.link_subgroup(community.clone(), joinable.clone());
        assert!(s.link_subgroup_dialog.is_none());
        assert_eq!(
            s.dispatched_commands.last(),
            Some(&UiCommand::LinkCommunitySubgroup {
                community: community.clone(),
                subgroup: joinable,
            })
        );

        s.request_deactivate_community(community.clone());
        assert!(s.confirm_deactivate_community.is_some());
        assert!(s.has_blocking_modal());
        assert!(crate::ui::root::close_topmost_overlay(&mut s));
        assert!(s.confirm_deactivate_community.is_none());
        s.request_deactivate_community(community.clone());
        s.confirm_deactivate_community();
        assert!(s.confirm_deactivate_community.is_none());
        assert_eq!(s.selected_community, None);
        assert_eq!(
            s.dispatched_commands.last(),
            Some(&UiCommand::DeactivateCommunity {
                community: community.clone(),
            })
        );
    }

    #[test]
    fn comment_thread_modal_loads_counts_sends_and_closes_on_escape() {
        let mut s = AppUiState::default();
        let chat = ChatId::new("1203630002@g.us");
        let parent = MessageId::new("post-1");
        s.messages.insert(
            chat.clone(),
            vec![comment_message(chat.as_str(), "post-1", "Welcome")],
        );
        s.open_comments(chat.clone(), parent.clone());
        assert!(s.comments_dialog.is_some());
        assert!(s.has_blocking_modal());
        assert!(s.comments_dialog.as_ref().is_some_and(|dialog| dialog.loading));
        assert_eq!(
            s.dispatched_commands.last(),
            Some(&UiCommand::LoadMessageComments {
                chat: chat.clone(),
                parent_message_id: parent.clone(),
            })
        );

        let comment = CommentItem {
            id: MessageId::new("c1"),
            chat_id: chat.clone(),
            parent_message_id: parent.clone(),
            sender_id: UserId::new("bob@s.whatsapp.net"),
            sender_name: "Bob".into(),
            outgoing: false,
            timestamp: 1_100,
            text: "Nice post".into(),
        };
        assert!(s.apply_event(BackendEvent::MessageCommentsLoaded {
            chat: chat.clone(),
            parent_message_id: parent.clone(),
            comments: vec![comment],
        }));
        let dialog = s.comments_dialog.as_ref().unwrap();
        assert!(!dialog.loading);
        assert_eq!(dialog.comments.len(), 1);
        assert_eq!(s.comment_count(&chat, &parent), 1);
        assert!(!s.apply_event(BackendEvent::MessageCommentsLoaded {
            chat: chat.clone(),
            parent_message_id: parent.clone(),
            comments: s.comments_dialog.as_ref().unwrap().comments.clone(),
        }));

        assert!(s.apply_event(BackendEvent::CommentCountsUpdated {
            chat: chat.clone(),
            counts: vec![(parent.clone(), 3)],
        }));
        assert_eq!(s.comment_count(&chat, &parent), 3);
        assert!(!s.apply_event(BackendEvent::CommentCountsUpdated {
            chat: chat.clone(),
            counts: vec![(parent.clone(), 3)],
        }));

        s.dispatched_commands.clear();
        if let Some(dialog) = s.comments_dialog.as_mut() {
            dialog.input = TextEdit::new("  Thanks!  ");
        }
        s.submit_comment_dialog();
        assert_eq!(
            s.dispatched_commands.last(),
            Some(&UiCommand::SendMessageComment {
                chat: chat.clone(),
                parent_message_id: parent.clone(),
                text: "Thanks!".into(),
            })
        );
        assert!(s
            .comments_dialog
            .as_ref()
            .is_some_and(|dialog| dialog.input.text.is_empty()));

        assert!(crate::ui::root::close_topmost_overlay(&mut s));
        assert!(s.comments_dialog.is_none());
        assert!(!s.has_blocking_modal());
    }

    #[test]
    fn active_call_events_timer_call_link_dialog_and_escape_workflow() {
        use crate::domain::{ActiveCallState, CallPhaseUi};
        let mut s = AppUiState::default();
        let call = ActiveCallState {
            call_id: "C1".into(),
            peer_chat: Some(ChatId::new("a@s.whatsapp.net")),
            title: "Ada".into(),
            is_group: false,
            is_video: false,
            phase: CallPhaseUi::Dialing,
            connected_at: None,
            muted: false,
            speaker_muted: false,
            participants: Vec::new(),
            call_link_url: None,
        };
        assert!(s.apply_event(BackendEvent::ActiveCallUpdated(Some(call.clone()))));
        assert_eq!(s.active_call.as_ref(), Some(&call));
        assert!(s.call_expanded);
        assert!(!s.apply_event(BackendEvent::ActiveCallUpdated(Some(call.clone()))));
        let mut muted = call.clone();
        muted.muted = true;
        assert!(s.apply_event(BackendEvent::ActiveCallUpdated(Some(muted.clone()))));
        assert!(s.active_call.as_ref().unwrap().muted);
        let mut speaker = muted.clone();
        speaker.speaker_muted = true;
        assert!(s.apply_event(BackendEvent::ActiveCallUpdated(Some(speaker.clone()))));
        assert!(s.active_call.as_ref().unwrap().speaker_muted);
        assert!(!s.apply_event(BackendEvent::ActiveCallUpdated(Some(speaker))));

        crate::ui::active_call::open_call_link_dialog(&mut s);
        assert!(s.call_link_dialog.is_some());
        assert!(s.has_blocking_modal());
        assert!(s.apply_event(BackendEvent::CallLinkCreated {
            url: "https://call.whatsapp.com/voice/Token".into(),
            is_video: false,
        }));
        assert_eq!(
            s.call_link_dialog.as_ref().unwrap().created_url.as_deref(),
            Some("https://call.whatsapp.com/voice/Token")
        );
        assert!(!s.apply_event(BackendEvent::CallLinkCreated {
            url: "https://call.whatsapp.com/voice/Token".into(),
            is_video: false,
        }));
        s.dispatched_commands.clear();
        s.call_link_dialog.as_mut().unwrap().input = TextEdit::new("not a link with spaces");
        crate::ui::active_call::submit_join_call_link(&mut s);
        assert!(s.call_link_dialog.is_some());
        assert!(s.dispatched_commands.is_empty());
        assert!(s.toasts.iter().any(|toast| toast.is_error));
        assert!(crate::ui::root::close_topmost_overlay(&mut s));
        assert!(s.call_link_dialog.is_none());
        assert!(s.active_call.is_some());
        let mut disconnected = s.active_call.clone().unwrap();
        disconnected.phase = CallPhaseUi::Connected;
        disconnected.connected_at = Some(crate::ui::format::now_ts() - 65);
        assert!(s.apply_event(BackendEvent::ActiveCallUpdated(Some(disconnected.clone()))));
        let view = |_: &AppUiState, _: &mut rune::Cx<AppUiState>| rune::el();
        let mut rt = rune::Runtime::new(
            AppUiState::default(),
            view,
            (100.0, 100.0),
            rune::Env::new(true, 1.0),
        );
        rt.update(|state, tx| {
            state.active_call = Some(disconnected);
            assert!(state.poll_active_call(10.0, tx));
            assert!((65..=66).contains(&state.call_elapsed_secs));
            state.active_call = None;
            assert!(state.poll_active_call(10.5, tx));
            assert_eq!(state.call_elapsed_secs, 0);
        });
        assert!(s.call_expanded);
        assert!(crate::ui::root::close_topmost_overlay(&mut s));
        assert!(!s.call_expanded);
        assert!(s.active_call.is_some());
        assert!(!s
            .dispatched_commands
            .iter()
            .any(|command| matches!(command, UiCommand::HangUpCall)));
        crate::ui::active_call::open_call_link_dialog(&mut s);
        s.call_link_dialog.as_mut().unwrap().input =
            TextEdit::new("https://call.whatsapp.com/voice/JoinTok");
        crate::ui::active_call::submit_join_call_link(&mut s);
        assert_eq!(
            s.dispatched_commands.last(),
            Some(&UiCommand::JoinCallLink {
                url_or_token: "https://call.whatsapp.com/voice/JoinTok".into(),
            })
        );
        assert!(s.call_link_dialog.is_none());
    }
}

#[cfg(test)]
mod call_state_tests {
    use super::*;
    use crate::domain::{CallDirection, CallOutcome, CallRecord};

    fn call(call_id: &str, outcome: CallOutcome, started_at: i64) -> CallRecord {
        CallRecord {
            call_id: call_id.into(),
            peer_id: UserId::new("ana@s.whatsapp.net"),
            peer_name: "Ana".into(),
            chat_id: Some(ChatId::new("ana@s.whatsapp.net")),
            direction: CallDirection::Incoming,
            is_video: false,
            is_group: false,
            outcome,
            started_at,
            duration_secs: Some(60),
            participants: vec![UserId::new("ana@s.whatsapp.net")],
        }
    }

    fn alert(call_id: &str) -> IncomingCallAlert {
        IncomingCallAlert {
            call_id: call_id.into(),
            caller: UserId::new("ana@s.whatsapp.net"),
            caller_name: "Ana".into(),
            caller_avatar: None,
            group_jid: None,
            is_video: true,
            is_group: false,
            received_at: 500,
        }
    }

    #[test]
    fn calls_load_filter_select_message_and_delete_work() {
        let mut s = AppUiState::default();
        let missed = call("c1", CallOutcome::Missed, 100);
        let connected = CallRecord {
            call_id: "c2".into(),
            peer_id: UserId::new("bob@s.whatsapp.net"),
            peer_name: "Bob".into(),
            chat_id: Some(ChatId::new("bob@s.whatsapp.net")),
            direction: CallDirection::Outgoing,
            is_video: true,
            is_group: false,
            outcome: CallOutcome::Connected,
            started_at: 200,
            duration_secs: Some(135),
            participants: vec![UserId::new("bob@s.whatsapp.net")],
        };
        assert!(s.apply_event(BackendEvent::CallLogsLoaded(vec![
            connected.clone(),
            missed.clone(),
        ])));
        assert!(s.calls_loaded);
        assert!(!s.missed_calls_unseen);
        assert_eq!(s.calls.len(), 2);
        assert_eq!(s.filtered_calls()[0].call_id, "c2");
        assert_eq!(s.filtered_calls().len(), 2);
        s.call_filter = CallFilter::Missed;
        let filtered = s.filtered_calls();
        assert_eq!(filtered.len(), 1);
        assert_eq!(filtered[0].call_id, "c1");
        assert!(!s.apply_event(BackendEvent::CallLogsLoaded(vec![
            connected.clone(),
            missed.clone(),
        ])));
        s.call_filter = CallFilter::All;

        s.select_call("c2".into());
        assert_eq!(
            s.selected_call_record().map(|record| record.call_id.as_str()),
            Some("c2")
        );
        s.dispatched_commands.clear();
        s.message_call_peer(ChatId::new("bob@s.whatsapp.net"));
        assert_eq!(s.nav_section, NavSection::Chats);
        assert_eq!(s.active_chat, Some(ChatId::new("bob@s.whatsapp.net")));
        assert!(s.dispatched_commands.iter().any(|command| matches!(
            command,
            UiCommand::OpenChat { chat } if chat == &ChatId::new("bob@s.whatsapp.net")
        )));

        s.dispatched_commands.clear();
        s.remove_call_log("c2".into());
        assert_eq!(s.selected_call, None);
        assert!(s.dispatched_commands.contains(&UiCommand::DeleteCallLog {
            call_id: "c2".into(),
        }));
        assert!(s.apply_event(BackendEvent::CallLogsLoaded(vec![missed])));
        assert_eq!(s.calls.len(), 1);
        assert_eq!(s.selected_call, None);
    }

    #[test]
    fn missed_calls_mark_unseen_away_from_calls_and_clear_when_opening_tab() {
        let mut s = AppUiState::default();
        let missed = call("c1", CallOutcome::Missed, 100);
        assert!(s.apply_event(BackendEvent::CallLogsLoaded(Vec::new())));
        assert!(s.apply_event(BackendEvent::CallLogsLoaded(vec![missed.clone()])));
        assert!(s.missed_calls_unseen);
        s.dispatched_commands.clear();
        s.nav_to(NavSection::Calls);
        assert!(!s.missed_calls_unseen);
        assert_eq!(s.dispatched_commands.last(), Some(&UiCommand::LoadCallLogs));

        let newer = call("c2", CallOutcome::Missed, 300);
        assert!(s.apply_event(BackendEvent::CallLogsLoaded(vec![
            newer.clone(),
            missed.clone(),
        ])));
        assert!(!s.missed_calls_unseen);
        s.nav_to(NavSection::Chats);
        assert!(s.apply_event(BackendEvent::IncomingCallEnded {
            call_id: "c9".into(),
            reason: "missed".into(),
        }));
        assert!(s.missed_calls_unseen);
        s.nav_to(NavSection::Calls);
        assert!(!s.missed_calls_unseen);
    }

    #[test]
    fn incoming_call_banner_handles_silence_decline_and_clear_dialog() {
        let mut s = AppUiState::default();
        let first = alert("ring-1");
        assert!(s.apply_event(BackendEvent::IncomingCallRinging(first.clone())));
        assert_eq!(s.incoming_call.as_ref(), Some(&first));
        s.dispatched_commands.clear();
        s.silence_incoming_call();
        assert!(s.incoming_call.is_none());
        assert_eq!(
            s.dispatched_commands.last(),
            Some(&UiCommand::SilenceIncomingCall {
                call_id: "ring-1".into(),
            })
        );

        let second = alert("ring-2");
        assert!(s.apply_event(BackendEvent::IncomingCallRinging(second)));
        s.dispatched_commands.clear();
        s.decline_incoming_call();
        assert!(s.incoming_call.is_none());
        assert_eq!(
            s.dispatched_commands.last(),
            Some(&UiCommand::DeclineIncomingCall {
                call_id: "ring-2".into(),
            })
        );

        s.incoming_call = Some(alert("ring-3"));
        assert!(s.apply_event(BackendEvent::IncomingCallEnded {
            call_id: "ring-3".into(),
            reason: "declined".into(),
        }));
        assert!(s.incoming_call.is_none());
        assert!(!crate::ui::root::close_topmost_overlay(&mut s));

        s.request_clear_call_logs();
        assert!(s.confirm_clear_calls);
        assert!(s.has_blocking_modal());
        assert!(crate::ui::root::close_topmost_overlay(&mut s));
        assert!(!s.confirm_clear_calls);
        assert!(!s.has_blocking_modal());
    }
}
