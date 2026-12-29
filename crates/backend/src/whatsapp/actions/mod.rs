use super::core::{
    ChatFlags, Core, OwnStatusMeta, PendingAction, PendingReadBatches, jid_of, lock, now, set_last,
};
use super::errors;
use super::jid;
use super::outgoing::{NOT_CONNECTED, encode_group_avatar, raw_message};
use super::{convert, core, ingest, outgoing};
use crate::bridge::{BackendEvent, OutgoingMediaKind};
use crate::domain::{
    CHANNEL_PAGE_SIZE, AccountNotices, CallOutcome, CallRecord, ChannelAdminInfo, ChannelFollower,
    ChannelInvitePreview, ChannelPollOption, ChannelPost, ChannelPostKind, ChannelReactionCount,
    ChannelRole, ChannelSummary, ChatFilter, ChatId, ChatKind, ChatLabel, ChatSummary, CommentItem,
    ArchivedStatus, CommunitySubgroup, CommunitySummary, ContactInfo, EventRsvp, EventRsvpStatus,
    ExportOutcome, GroupInfo,
    GroupInvitePreview, GroupJoinRequest, GroupParticipant, GroupParticipantAction,
    MUTED_FOREVER, MediaMeta, MediaViewCursor, MediaViewFilter, MediaViewSort, Mention, MediaStatus,
    MessageId, MessageItem, MessageKind, OwnProfile,
    PollOption, PollVote, PresenceState, PrivacyListLoadState, PrivacyScope, PrivacySettingKind,
    PrivacySettings, Reaction, ReceiptState, ReportedGroupMessageEntry, STATUS_TTL_SECS,
    ScheduledMessageItem, ScheduledSendOutcome, ScheduledState, SearchMediaFilter, StatusAudience,
    StatusAudienceChoice, StatusAudienceMode, StatusAudienceSync, StatusAuthorGroup, StatusContent,
    StatusItem, StatusViewerEntry, UserId, UsernameLookupOutcome, full_avatar_path,
};
use crate::media::StickerCatalog;
use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::io::{Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};
use whatsapp_rust::download::MediaType;
use whatsapp_rust::download::{DownloadLimits, DownloadParams, DownloadWriter, Downloadable};
use whatsapp_rust::http::HttpRequest;
use whatsapp_rust::prelude::{Client, MessageBuilderExt, MessageExt, wa};
use whatsapp_rust::types::message::{EditAttribute, MessageInfo, MessageSource};
use whatsapp_rust::upload::UploadOptions;
use whatsapp_rust::wacore::poll::compute_option_hash;
use whatsapp_rust::wacore_binary::JidExt;
use whatsapp_rust::waproto::protobuf::{Enumeration as _, MessageField};
use whatsapp_rust::{
    BlockingError, ClearChatOptions, CommunityError, CreateCommunityOptions, CreateSubgroupOptions,
    EditRequest, EventCreationParams, EventResponseType, GroupCreateOptions, GroupDescription,
    GroupError, GroupHierarchy, GroupHistoryAddResult, GroupHistoryShareOutcome,
    GroupParticipantOptions, GroupSubject, Jid, JoinGroupResult, LinkSubgroupOptions,
    MediaRetryResult, MediaReuploadRequest, MemberAddMode, MemberLinkMode,
    MemberShareHistoryMode, MembershipApprovalMode, MessageRef, NewsletterMediaType,
    NewsletterMessage, NewsletterMessageType, NewsletterMetadata, NewsletterMyAddOns,
    NewsletterRole, NewsletterVerification, PinDuration, PreviousDescription,
    ProfilePictureLookup, ProfilePictureRequest, ProfilePictureTarget, ProfilePictureType,
    PushNameOutcome, SecurityCodeVersion, SpamFlow, SpamReportRequest, StarredMessages,
    StatusPrivacySetting, StatusSendOptions, SubgroupKind, SubgroupVisibility, TextStatusExpiry,
};

mod business;
mod calls;
mod channel_admin;
mod channel_ops;
mod channel_publish;
mod channels;
mod chat_theme;
mod chats;
mod comments;
mod communities;
mod community_features;
mod community_manage;
mod contacts;
mod expiry;
mod export;
mod group_admin;
mod group_features;
mod group_history;
mod groups;
mod labels;
mod media;
mod media_view;
mod message_ops;
mod messages;
mod notices;
mod offline;
mod polls;
mod privacy;
mod privacy_exceptions;
mod profile;
mod quick_replies;
mod recovery;
mod safety;
mod scheduled;
mod status_actions;
mod status_audience;
mod storage;
mod status_viewers;
mod statuses;
mod stickers;
mod usernames;

pub use self::business::*;
pub use self::calls::*;
pub use self::channel_admin::*;
pub use self::channel_ops::*;
pub use self::channel_publish::*;
pub use self::channels::*;
pub use self::chat_theme::*;
pub use self::chats::*;
pub use self::comments::*;
pub use self::communities::*;
pub use self::community_features::*;
pub use self::community_manage::*;
pub use self::contacts::*;
pub use self::expiry::*;
pub use self::export::*;
pub use self::group_admin::*;
pub use self::group_features::*;
pub use self::group_history::*;
pub use self::groups::*;
pub use self::labels::*;
pub use self::media::*;
pub use self::media_view::*;
pub use self::message_ops::*;
pub use self::messages::*;
pub use self::notices::*;
pub use self::offline::*;
pub use self::polls::*;
pub use self::privacy::*;
pub use self::privacy_exceptions::*;
pub use self::profile::*;
pub use self::quick_replies::*;
pub use self::recovery::*;
pub use self::safety::*;
pub use self::scheduled::*;
pub use self::status_actions::*;
pub use self::status_audience::*;
pub use self::storage::*;
pub use self::status_viewers::*;
pub use self::statuses::*;
pub use self::stickers::*;
pub use self::usernames::*;

#[cfg(test)]
mod tests;
