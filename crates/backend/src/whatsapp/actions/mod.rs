use super::core::{
    ChatFlags, Core, OwnStatusMeta, PendingAction, PendingReadBatches, jid_of, lock, now, set_last,
};
use super::errors;
use super::jid;
use super::outgoing::{NOT_CONNECTED, encode_group_avatar, raw_message};
use super::{convert, core, ingest, outgoing};
use crate::bridge::{BackendEvent, OutgoingMediaKind};
use crate::domain::{
    CHANNEL_PAGE_SIZE, CallOutcome, CallRecord, ChannelPollOption, ChannelPost, ChannelPostKind,
    ChannelReactionCount, ChannelRole, ChannelSummary, ChatFilter, ChatId, ChatKind, ChatLabel,
    ChatSummary, CommentItem, CommunitySubgroup, CommunitySummary, ContactInfo, EventRsvp,
    EventRsvpStatus, GroupInfo, GroupJoinRequest, GroupParticipant, GroupParticipantAction,
    MUTED_FOREVER, MediaMeta, Mention, MediaStatus, MessageId, MessageItem, MessageKind, OwnProfile,
    PollOption, PollVote, PresenceState, PrivacyScope, PrivacySettingKind, PrivacySettings,
    ScheduledMessageItem, ScheduledSendOutcome, ScheduledState,
    Reaction, ReceiptState, STATUS_TTL_SECS, SearchMediaFilter, StatusAuthorGroup, StatusContent,
    StatusItem, UserId, full_avatar_path,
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
    GroupError, GroupHierarchy, GroupParticipantOptions, GroupSubject, Jid, JoinGroupResult,
    MediaRetryResult, MediaReuploadRequest, MemberAddMode, MembershipApprovalMode, MessageRef,
    NewsletterMediaType, NewsletterMessage, NewsletterMessageType, NewsletterMetadata,
    NewsletterMyAddOns, NewsletterRole, NewsletterVerification, PinDuration, PreviousDescription,
    ProfilePictureLookup, ProfilePictureRequest, ProfilePictureTarget, ProfilePictureType,
    PushNameOutcome, SecurityCodeVersion, SpamFlow, SpamReportRequest, StarredMessages,
    StatusPrivacySetting, StatusSendOptions, SubgroupKind, TextStatusExpiry,
};

mod calls;
mod channel_ops;
mod channel_publish;
mod channels;
mod chat_theme;
mod chats;
mod comments;
mod communities;
mod community_manage;
mod contacts;
mod group_admin;
mod groups;
mod labels;
mod media;
mod message_ops;
mod messages;
mod polls;
mod privacy;
mod profile;
mod safety;
mod scheduled;
mod status_actions;
mod statuses;
mod stickers;

pub use self::calls::*;
pub use self::channel_ops::*;
pub use self::channel_publish::*;
pub use self::channels::*;
pub use self::chat_theme::*;
pub use self::chats::*;
pub use self::comments::*;
pub use self::communities::*;
pub use self::community_manage::*;
pub use self::contacts::*;
pub use self::group_admin::*;
pub use self::groups::*;
pub use self::labels::*;
pub use self::media::*;
pub use self::message_ops::*;
pub use self::messages::*;
pub use self::polls::*;
pub use self::privacy::*;
pub use self::profile::*;
pub use self::safety::*;
pub use self::scheduled::*;
pub use self::status_actions::*;
pub use self::statuses::*;
pub use self::stickers::*;

#[cfg(test)]
mod tests;
