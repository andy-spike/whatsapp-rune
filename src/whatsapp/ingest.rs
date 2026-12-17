use std::collections::HashSet;
use std::path::{Path, PathBuf};

use whatsapp_rust::Jid;
use whatsapp_rust::prelude::{MessageBuilderExt, MessageExt, wa};
use whatsapp_rust::types::call::{
    CallAction, CallEndedElsewhere, ElsewhereOutcome, IncomingCall, MissedCall,
};
use whatsapp_rust::types::events::{
    CallLogHistory, CallLogSync, Event, GroupUpdate, InboundMessage, Receipt, UndecryptableMessage,
};
use whatsapp_rust::types::message::{EditAttribute, MessageInfo};
use whatsapp_rust::types::presence::{ChatActivity, PresenceStatus, ReceiptType};
use whatsapp_rust::wacore::event::decrypt_event_response_with_secret;
use whatsapp_rust::wacore::poll::{
    PollVoteCiphertext, compute_option_hash, decrypt_poll_vote_with_secret,
};
use whatsapp_rust::wacore::stanza::groups::GroupNotificationAction;
use whatsapp_rust::wacore_binary::JidExt;
use whatsapp_rust::waproto::protobuf::Message as _;

use super::convert::{self, Content};
use super::core::{ChatFlags, Core, PendingAction, now, set_last};
use super::jid;
use crate::bridge::BackendEvent;
use crate::domain::{
    AuthPrompt, CallDirection, CallOutcome, CallRecord, ChatId, ChatKind, ChatLabel, ChatSummary,
    CommentItem, ConnectionState, EventRsvp, EventRsvpStatus, GroupParticipant, IncomingCallAlert,
    MessageId, Mention, MessageItem, MessageKind, NotificationPayload, PollOption, PollVote,
    PresenceState, QuotedMessage, Reaction, ReceiptState, StatusItem, UserId,
};
use crate::storage::{HistoryExistingUpdate, PendingMutation, PendingMutationKind};

#[derive(Debug, PartialEq, Eq)]
pub enum Signal {
    Connected,
    Disconnected,
    LoggedOut,
    Ended,
    Syncing {
        done: bool,
    },
    OnDemandHistorySynced {
        session_id: String,
        chats: Vec<(ChatId, usize)>,
    },
    AutoDownload(ChatId, MessageId),
    RefreshAvatar {
        chat: ChatId,
        removed: bool,
    },
    RefreshAvatars,
    FetchAvatars(Vec<ChatId>),
    FetchGroupInfo(ChatId),
    JoinedGroup {
        chat: ChatId,
        at: i64,
    },
}

fn state(core: &Core, state: ConnectionState) {
    core.emit(BackendEvent::ConnectionChanged(state));
}

fn auth(core: &Core, prompt: AuthPrompt) {
    core.emit(BackendEvent::Auth(prompt));
}

fn ended(core: &Core, reason: impl Into<String>) -> Vec<Signal> {
    state(
        core,
        ConnectionState::Disconnected {
            reason: reason.into(),
        },
    );
    vec![Signal::Ended]
}

pub fn handle(core: &Core, event: &Event) -> Vec<Signal> {
    if let Some(signals) = handle_connection_event(core, event) {
        return signals;
    }
    match event {
        Event::Messages(batch) => {
            let live = matches!(
                batch.origin,
                whatsapp_rust::types::events::BatchOrigin::Live
            );
            if batch.hook_committed {
                return if live {
                    announce_committed(core, &batch.messages)
                } else {
                    Vec::new()
                };
            }
            return batch
                .iter()
                .filter_map(|inbound| message(core, inbound, live))
                .collect();
        }
        Event::HistorySync(sync) => {
            let progress = sync.progress().map(|p| (p.min(100) as f32) / 100.0);
            state(core, ConnectionState::Syncing { progress });
            let synced = match history_stream(
                core,
                sync.compressed_bytes(),
                sync.decompressed_size() as u64,
            ) {
                Ok(synced) => {
                    let hash = crate::storage::sha256_hex(sync.compressed_bytes());
                    let _ = core.checked(core.store.mark_staged_history_ingested_by_hash(&hash));
                    synced
                }
                Err(error) => {
                    tracing::error!(
                        sync_type = sync.sync_type(),
                        chunk_order = ?sync.chunk_order(),
                        %error,
                        "dropped an unreadable chat history chunk"
                    );
                    core.error(None, "Could not read part of the chat history");
                    Vec::new()
                }
            };
            let mut signals = vec![Signal::Syncing {
                done: sync.progress().is_some_and(|p| p >= 100),
            }];
            if let Some(session_id) = sync.peer_data_request_session_id() {
                signals.push(Signal::OnDemandHistorySynced {
                    session_id: session_id.to_owned(),
                    chats: synced,
                });
            }
            return signals;
        }
        Event::UndecryptableMessage(event) => undecryptable(core, event),
        Event::OfflineSyncCompleted(_) => {
            state(core, ConnectionState::Connected);
            return vec![Signal::RefreshAvatars];
        }
        Event::PictureUpdate(update) => {
            return vec![Signal::RefreshAvatar {
                chat: chat_id(core, &update.jid),
                removed: update.removed,
            }];
        }
        Event::Receipt(update) => return receipt(core, update).into_iter().collect(),
        Event::GroupUpdate(update) => return group_update(core, update).into_iter().collect(),
        Event::ServerAck(ack) => server_ack(core, ack),
        Event::ChatPresence(update) => chat_presence(core, update),
        Event::Presence(update) => user_presence(core, update),
        Event::NewsletterLiveUpdate(update) => return newsletter_live_update(core, update),
        Event::CallLogSync(update) => return call_log_sync(core, update),
        Event::CallLogHistory(history) => return call_log_history(core, history),
        Event::IncomingCall(incoming) => return incoming_call_event(core, incoming),
        Event::MissedCall(missed) => return missed_call_event(core, missed),
        Event::CallEndedElsewhere(ended) => return call_ended_elsewhere_event(core, ended),
        _ => handle_app_state_event(core, event),
    }
    Vec::new()
}

struct IncomingMeta {
    caller: UserId,
    caller_name: String,
    caller_avatar: Option<PathBuf>,
    group_jid: Option<ChatId>,
    is_video: bool,
    is_group: bool,
    received_at: i64,
}

fn incoming_meta(core: &Core, incoming: &IncomingCall) -> IncomingMeta {
    let (caller_alt, action_video, action_group, action_is_group) = match &incoming.action {
        CallAction::Offer {
            caller_pn,
            is_video,
            group_jid,
            ..
        } => (
            caller_pn.clone(),
            *is_video,
            group_jid.clone(),
            group_jid.is_some(),
        ),
        CallAction::OfferNotice {
            is_video,
            is_group,
            ..
        } => (None, *is_video, None, *is_group),
        _ => (None, false, None, false),
    };
    let caller = UserId::new(core.canonical(&incoming.from, caller_alt.as_ref()));
    let group_jid = action_group
        .or_else(|| {
            incoming
                .group
                .as_ref()
                .and_then(|group| group.group_jid.clone())
        })
        .map(|jid| ChatId::new(core.canonical(&jid, None)));
    let is_group = action_is_group || group_jid.is_some() || incoming.group.is_some();
    let received_at = incoming
        .timestamp
        .map(|ts| normalize_call_secs(ts.as_secs()))
        .filter(|&ts| ts > 0)
        .unwrap_or_else(now);
    let caller_name = incoming_caller_name(core, &caller, incoming.notify.as_deref());
    let caller_avatar = caller_avatar_path(core, &caller);
    IncomingMeta {
        caller,
        caller_name,
        caller_avatar,
        group_jid,
        is_video: action_video,
        is_group,
        received_at,
    }
}

fn incoming_caller_name(core: &Core, caller: &UserId, notify: Option<&str>) -> String {
    if let Some(contact) = core.contact(caller.as_str()) {
        let name = contact.display_name();
        if !name.trim().is_empty() {
            return name;
        }
    }
    if let Some(name) = notify.map(str::trim).filter(|name| !name.is_empty()) {
        return name.to_owned();
    }
    let name = core.name_of(caller.as_str());
    if name.trim().is_empty() {
        "Unknown caller".to_owned()
    } else {
        name
    }
}

fn caller_avatar_path(core: &Core, caller: &UserId) -> Option<PathBuf> {
    core.contact(caller.as_str())
        .and_then(|contact| contact.avatar_path)
        .or_else(|| {
            core.get_chat(&ChatId::new(caller.as_str()))
                .and_then(|chat| chat.avatar_path)
        })
}

fn record_avatar_path(core: &Core, record: &CallRecord) -> Option<PathBuf> {
    let chat_id = record.chat_target();
    core.get_chat(&chat_id)
        .and_then(|chat| chat.avatar_path)
        .or_else(|| {
            core.contact(record.peer_id.as_str())
                .and_then(|contact| contact.avatar_path)
        })
}

fn is_own_user(core: &Core, user: &str) -> bool {
    let own = core.own();
    if own.is(user) {
        return true;
    }
    let canonical = core.canonical_str(user);
    own.is(&canonical)
}

fn normalize_call_secs(value: i64) -> i64 {
    if value >= 100_000_000_000 {
        value / 1000
    } else {
        value
    }
}

fn call_display_name(
    core: &Core,
    is_group: bool,
    chat_id: Option<&ChatId>,
    peer_id: &UserId,
) -> String {
    if is_group && let Some(chat_id) = chat_id {
        if let Some(group) = core.get_group(chat_id) {
            let subject = group.subject.trim();
            if !subject.is_empty() {
                return subject.to_owned();
            }
        }
        if let Some(chat) = core.get_chat(chat_id) {
            let title = chat.title.trim();
            if !title.is_empty() {
                return title.to_owned();
            }
        }
    }
    let name = core.name_of(peer_id.as_str());
    if name.trim().is_empty() {
        "Unknown".to_owned()
    } else {
        name
    }
}

fn call_participants(core: &Core, record: &wa::CallLogRecord) -> Vec<UserId> {
    let mut users = Vec::new();
    for participant in &record.participants {
        let Some(raw) = participant.user_jid.as_deref() else {
            continue;
        };
        let Some(parsed) = jid::parse(raw) else {
            continue;
        };
        let canonical = core.canonical(&parsed, None);
        if canonical.is_empty() {
            continue;
        }
        let user = UserId::new(canonical);
        if !users.contains(&user) {
            users.push(user);
        }
    }
    users
}

fn call_outcome(record: &wa::CallLogRecord) -> CallOutcome {
    use whatsapp_rust::prelude::wa::call_log_record::CallResult as ProtoResult;
    let result = record.call_result;
    if result == Some(ProtoResult::CONNECTED) || result == Some(ProtoResult::ACCEPTEDELSEWHERE) {
        CallOutcome::Connected
    } else if result == Some(ProtoResult::MISSED) || result == Some(ProtoResult::ABANDONED) {
        CallOutcome::Missed
    } else if result == Some(ProtoResult::REJECTED) {
        CallOutcome::Declined
    } else if result == Some(ProtoResult::CANCELLED) {
        CallOutcome::Cancelled
    } else if result == Some(ProtoResult::UNAVAILABLE)
        || result == Some(ProtoResult::FAILED)
        || result == Some(ProtoResult::INVALID)
    {
        CallOutcome::Unavailable
    } else if result == Some(ProtoResult::ONGOING) || result == Some(ProtoResult::UPCOMING) {
        CallOutcome::Ongoing
    } else if record.duration.unwrap_or(0) > 0 {
        CallOutcome::Connected
    } else {
        CallOutcome::Missed
    }
}

fn call_record_from_proto(
    core: &Core,
    call_id: String,
    creator: Option<UserId>,
    from_me: bool,
    fallback_ts: i64,
    record: &wa::CallLogRecord,
) -> Option<CallRecord> {
    let call_id = call_id.trim().to_owned();
    if call_id.is_empty() {
        return None;
    }
    let group_id = record
        .group_jid
        .as_deref()
        .and_then(jid::parse)
        .map(|parsed| ChatId::new(core.canonical(&parsed, None)));
    let is_group = group_id.is_some();
    let participants = call_participants(core, record);
    let creator = creator.or_else(|| {
        record
            .call_creator_jid
            .as_deref()
            .and_then(jid::parse)
            .map(|parsed| UserId::new(core.canonical(&parsed, None)))
    });
    let peer_id = creator
        .clone()
        .filter(|user| !is_own_user(core, user.as_str()))
        .or_else(|| {
            participants
                .iter()
                .find(|user| !is_own_user(core, user.as_str()))
                .cloned()
        })
        .or(creator)
        .or_else(|| participants.first().cloned())
        .unwrap_or_else(|| UserId::new(String::new()));
    let chat_id = if is_group {
        group_id.clone()
    } else if peer_id.as_str().is_empty() {
        None
    } else {
        Some(ChatId::new(peer_id.as_str()))
    };
    let peer_name = call_display_name(core, is_group, group_id.as_ref(), &peer_id);
    let record_started = normalize_call_secs(record.start_time.unwrap_or(0));
    let started_at = if record_started > 0 {
        record_started
    } else if fallback_ts > 0 {
        normalize_call_secs(fallback_ts)
    } else {
        now()
    };
    let duration_secs = record.duration.and_then(|seconds| {
        (0..=i64::from(u32::MAX))
            .contains(&seconds)
            .then_some(seconds as u32)
    });
    Some(CallRecord {
        call_id,
        peer_id,
        peer_name,
        chat_id,
        direction: if from_me {
            CallDirection::Outgoing
        } else {
            CallDirection::Incoming
        },
        is_video: record.is_video.unwrap_or(false),
        is_group,
        outcome: call_outcome(record),
        started_at,
        duration_secs,
        participants,
    })
}

fn stored_call_log(core: &Core, call_id: &str) -> Option<CallRecord> {
    core.checked(core.store.list_call_logs(usize::MAX))?
        .into_iter()
        .find(|record| record.call_id == call_id)
}

fn live_call_record(
    core: &Core,
    call_id: String,
    meta: Option<&IncomingMeta>,
    caller: &UserId,
    outcome: CallOutcome,
    timestamp: i64,
) -> CallRecord {
    let is_group = meta.is_some_and(|meta| meta.is_group);
    let is_video = meta.is_some_and(|meta| meta.is_video);
    let group_jid = meta.and_then(|meta| meta.group_jid.clone());
    let peer_id = caller.clone();
    let chat_id = if is_group {
        group_jid.clone()
    } else if peer_id.as_str().is_empty() {
        None
    } else {
        Some(ChatId::new(peer_id.as_str()))
    };
    let peer_name = match meta {
        Some(meta) if !is_group => meta.caller_name.clone(),
        _ => call_display_name(core, is_group, group_jid.as_ref(), &peer_id),
    };
    CallRecord {
        call_id,
        peer_id,
        peer_name,
        chat_id,
        direction: CallDirection::Incoming,
        is_video,
        is_group,
        outcome,
        started_at: if timestamp > 0 { timestamp } else { now() },
        duration_secs: None,
        participants: vec![caller.clone()],
    }
}

fn call_notification_body(is_group: bool, is_video: bool, missed: bool) -> String {
    let kind = if is_video { "video" } else { "voice" };
    match (missed, is_group) {
        (true, true) => format!("Missed group {kind} call"),
        (true, false) => format!("Missed {kind} call"),
        (false, true) => format!("Incoming group {kind} call"),
        (false, false) => format!("Incoming {kind} call"),
    }
}

fn refresh_call_record(core: &Core, record: &mut CallRecord) {
    let peer_name = call_display_name(
        core,
        record.is_group,
        record.chat_id.as_ref(),
        &record.peer_id,
    );
    if !peer_name.trim().is_empty() {
        record.peer_name = peer_name;
    }
    if record.participants.is_empty() && !record.peer_id.as_str().is_empty() {
        record.participants.push(record.peer_id.clone());
    }
}

fn call_log_sync(core: &Core, update: &CallLogSync) -> Vec<Signal> {
    let creator = UserId::new(core.canonical(&update.call_creator_jid, None));
    let fallback_ts = update.timestamp.as_secs();
    if let Some(record) = call_record_from_proto(
        core,
        update.call_id.clone(),
        Some(creator),
        update.from_me,
        fallback_ts,
        &update.record,
    ) {
        let _ = core.checked(core.store.upsert_call_log(&record));
    }
    super::actions::load_call_logs(core);
    Vec::new()
}

fn call_log_history(core: &Core, history: &CallLogHistory) -> Vec<Signal> {
    let creator_jid = history.call_creator_jid.clone().or_else(|| {
        history
            .record
            .call_creator_jid
            .as_deref()
            .and_then(jid::parse)
    });
    let creator = creator_jid
        .as_ref()
        .map(|parsed| UserId::new(core.canonical(parsed, None)));
    let from_me = history.from_me.unwrap_or_else(|| {
        creator
            .as_ref()
            .is_some_and(|creator| is_own_user(core, creator.as_str()))
    });
    let fallback_ts = history
        .timestamp
        .map(|ts| ts.as_secs())
        .unwrap_or_else(now);
    if let Some(call_id) = history.record.call_id.clone()
        && let Some(record) = call_record_from_proto(
            core,
            call_id,
            creator,
            from_me,
            fallback_ts,
            &history.record,
        )
    {
        let _ = core.checked(core.store.upsert_call_log(&record));
    }
    super::actions::load_call_logs(core);
    Vec::new()
}

fn incoming_call_event(core: &Core, incoming: &IncomingCall) -> Vec<Signal> {
    let call_id = incoming.action.call_id().trim().to_owned();
    if call_id.is_empty() {
        return Vec::new();
    }
    let meta = incoming_meta(core, incoming);
    let mut record = live_call_record(
        core,
        call_id.clone(),
        Some(&meta),
        &meta.caller,
        CallOutcome::Ongoing,
        meta.received_at,
    );
    refresh_call_record(core, &mut record);
    core.remember_incoming_call(call_id.clone(), incoming.clone());
    let _ = core.checked(core.store.upsert_call_log(&record));
    core.emit(BackendEvent::IncomingCallRinging(IncomingCallAlert {
        call_id: call_id.clone(),
        caller: meta.caller.clone(),
        caller_name: meta.caller_name.clone(),
        caller_avatar: meta.caller_avatar.clone(),
        group_jid: meta.group_jid.clone(),
        is_video: meta.is_video,
        is_group: meta.is_group,
        received_at: meta.received_at,
    }));
    if core.settings().notifications_enabled {
        core.emit(BackendEvent::Notify(NotificationPayload {
            chat_id: record.chat_target(),
            message_id: MessageId::new(format!("call-ringing-{call_id}")),
            title: if meta.is_group {
                record.peer_name.clone()
            } else {
                meta.caller_name.clone()
            },
            body: call_notification_body(meta.is_group, meta.is_video, false),
            avatar_path: meta.caller_avatar.clone(),
        }));
    }
    super::actions::load_call_logs(core);
    Vec::new()
}

fn missed_call_event(core: &Core, missed: &MissedCall) -> Vec<Signal> {
    let ended = core.take_incoming_call(&missed.call_id);
    let meta = ended.as_ref().map(|incoming| incoming_meta(core, incoming));
    let caller = meta
        .as_ref()
        .map(|meta| meta.caller.clone())
        .unwrap_or_else(|| UserId::new(core.canonical(&missed.from, None)));
    let ended_ts = normalize_call_secs(missed.timestamp.as_secs()).max(0);
    let mut record = stored_call_log(core, &missed.call_id).unwrap_or_else(|| {
        live_call_record(
            core,
            missed.call_id.clone(),
            meta.as_ref(),
            &caller,
            CallOutcome::Missed,
            ended_ts,
        )
    });
    if record.started_at <= 0 {
        record.started_at = if ended_ts > 0 { ended_ts } else { now() };
    }
    if record.peer_id.as_str().is_empty() {
        record.peer_id = caller;
    }
    refresh_call_record(core, &mut record);
    record.outcome = CallOutcome::Missed;
    record.duration_secs = None;
    let _ = core.checked(core.store.upsert_call_log(&record));
    core.emit(BackendEvent::IncomingCallEnded {
        call_id: missed.call_id.clone(),
        reason: "missed".to_owned(),
    });
    if core.settings().notifications_enabled {
        core.emit(BackendEvent::Notify(NotificationPayload {
            chat_id: record.chat_target(),
            message_id: MessageId::new(format!("call-missed-{}", missed.call_id)),
            title: record.peer_name.clone(),
            body: call_notification_body(record.is_group, record.is_video, true),
            avatar_path: record_avatar_path(core, &record),
        }));
    }
    super::actions::load_call_logs(core);
    Vec::new()
}

fn call_ended_elsewhere_event(core: &Core, ended: &CallEndedElsewhere) -> Vec<Signal> {
    let ringing = core.take_incoming_call(&ended.call_id);
    let meta = ringing.as_ref().map(|incoming| incoming_meta(core, incoming));
    let caller = meta
        .as_ref()
        .map(|meta| meta.caller.clone())
        .unwrap_or_else(|| UserId::new(core.canonical(&ended.from, None)));
    let accepted = ended.outcome == ElsewhereOutcome::Accepted;
    let outcome = if accepted {
        CallOutcome::Connected
    } else {
        CallOutcome::Declined
    };
    let reason = if accepted {
        "accepted_elsewhere"
    } else {
        "rejected_elsewhere"
    };
    let ended_ts = normalize_call_secs(ended.timestamp.as_secs()).max(0);
    let mut record = stored_call_log(core, &ended.call_id).unwrap_or_else(|| {
        live_call_record(
            core,
            ended.call_id.clone(),
            meta.as_ref(),
            &caller,
            outcome,
            ended_ts,
        )
    });
    if record.started_at <= 0 {
        record.started_at = if ended_ts > 0 { ended_ts } else { now() };
    }
    if record.peer_id.as_str().is_empty() {
        record.peer_id = caller;
    }
    refresh_call_record(core, &mut record);
    record.outcome = outcome;
    if outcome == CallOutcome::Declined {
        record.duration_secs = None;
    }
    let _ = core.checked(core.store.upsert_call_log(&record));
    core.emit(BackendEvent::IncomingCallEnded {
        call_id: ended.call_id.clone(),
        reason: reason.to_owned(),
    });
    super::actions::load_call_logs(core);
    Vec::new()
}

fn newsletter_live_update(
    core: &Core,
    update: &whatsapp_rust::types::events::NewsletterLiveUpdate,
) -> Vec<Signal> {
    let channel = ChatId::new(update.newsletter_jid.to_non_ad_string());
    let mut cached = core.channel_posts(&channel);
    let posts = super::actions::apply_channel_live_update(&mut cached, &update.messages);
    if posts.is_empty() {
        return Vec::new();
    }
    core.set_channel_posts(&channel, cached);
    core.emit(BackendEvent::ChannelLiveUpdated { channel, posts });
    Vec::new()
}

fn handle_connection_event(core: &Core, event: &Event) -> Option<Vec<Signal>> {
    match event {
        Event::PairingQrCode(qr) => {
            state(core, ConnectionState::Linking);
            core.show_qr(qr.code.clone(), now() + qr.timeout.as_secs() as i64);
        }
        Event::PairingCode(pairing) => {
            state(core, ConnectionState::Linking);
            auth(
                core,
                AuthPrompt::PairingCode {
                    code: pairing.code.clone(),
                },
            );
        }
        Event::PairingCodeError(failure) => {
            let text = failure.error.to_string();
            if text.to_ascii_lowercase().contains("already") {
                return Some(Vec::new());
            }
            core.link_by_code(false);
            auth(
                core,
                AuthPrompt::Error(format!("Pairing code failed: {text}")),
            );
        }
        Event::PairingQrCodesExhausted(_) => {
            auth(
                core,
                AuthPrompt::Error("The QR code expired. Try linking again.".into()),
            );
            state(core, ConnectionState::Unlinked);
            return Some(vec![Signal::Ended]);
        }
        Event::QrScannedWithoutMultidevice(_) => auth(
            core,
            AuthPrompt::Error("Update WhatsApp on your phone to link this device.".into()),
        ),
        Event::PairPasskeyRequest(_) => auth(
            core,
            AuthPrompt::Error("Passkey verification is not supported yet.".into()),
        ),
        Event::PairSuccess(paired) => {
            core.set_own(Some(&paired.id), Some(&paired.lid));
            core.reset_linking();
            auth(core, AuthPrompt::None);
            state(core, ConnectionState::Connecting);
        }
        Event::PairError(failure) => auth(
            core,
            AuthPrompt::Error(format!("Linking failed: {}", failure.error)),
        ),
        Event::Connected(_) => {
            auth(core, AuthPrompt::None);
            state(core, ConnectionState::Connected);
            return Some(vec![Signal::Connected]);
        }
        Event::Disconnected(disconnected) => {
            state(
                core,
                ConnectionState::Disconnected {
                    reason: disconnected.reason.to_string(),
                },
            );
            return Some(vec![Signal::Disconnected]);
        }
        Event::LoggedOut(_) => return Some(vec![Signal::LoggedOut]),
        Event::StreamReplaced(_) => return Some(ended(core, "WhatsApp was opened somewhere else")),
        Event::ConnectFailure(failure) => {
            let reason = format!("Connection refused ({:?})", failure.reason);
            if failure.reason.should_reconnect() {
                state(core, ConnectionState::Disconnected { reason });
                return Some(vec![Signal::Disconnected]);
            } else {
                return Some(ended(core, reason));
            }
        }
        Event::TemporaryBan(ban) => {
            return Some(ended(
                core,
                format!(
                    "Account temporarily banned for {} hours ({})",
                    ban.expire.as_secs().div_ceil(3600),
                    ban.code
                ),
            ));
        }
        Event::ClientOutdated(_) => {
            return Some(ended(
                core,
                "This app is out of date. Update it to connect.",
            ));
        }
        _ => return None,
    }
    Some(Vec::new())
}

fn server_ack(core: &Core, ack: &whatsapp_rust::types::events::ServerAck) {
    if ack.class.as_deref().is_some_and(|class| class != "message") {
        return;
    }
    if let Some(code) = &ack.error
        && let Some(action) = core.record_nack(&ack.id, code)
    {
        rollback_action(core, action, code);
        return;
    }
    let chat = super::core::lock(&core.sending)
        .remove(&ack.id)
        .or_else(|| ack.from.as_ref().map(|from| chat_id(core, from)))
        .map(|c| core.resolve_merged(&c));
    if let Some(chat) = chat {
        let msg_id = MessageId::new(ack.id.as_str());
        if let Some(code) = &ack.error {
            if core.checked(core.store.set_receipt_failed(&chat, &msg_id)) == Some(true) {
                core.emit_message_and_preview(&chat, &msg_id);
                core.error(
                    Some(chat.clone()),
                    format!("Message rejected by server (code {code})"),
                );
            }
            return;
        }
        if let Some(ts) = ack.timestamp {
            let secs = ts.as_secs();
            if secs > 0
                && core.checked(core.store.set_message_timestamp(&chat, &msg_id, secs))
                    == Some(true)
            {
                core.emit_message_and_preview(&chat, &msg_id);
            }
        }
        core.receipts(&chat, &[msg_id], ReceiptState::Sent);
    }
}

fn rollback_action(core: &Core, action: PendingAction, code: &str) {
    match action {
        PendingAction::Edit {
            chat,
            id,
            old_body,
            old_raw,
        } => {
            let (chat, updated) = {
                let _guard = super::core::lock(&core.writes);
                let chat = core.resolve_merged(&chat);
                let updated = core.get_chat(&chat).is_some()
                    && core.checked(core.store.update_body(&chat, &id, &old_body)) == Some(true);
                if updated && let Some(raw) = old_raw {
                    let _ = core.checked(core.store.set_raw_message(&chat, &id, &raw));
                }
                (chat, updated)
            };
            if updated {
                core.emit_message_and_preview(&chat, &id);
            }
            core.error(
                Some(chat),
                format!("Could not edit message (server code {code})"),
            );
        }
        PendingAction::Revoke {
            chat,
            id,
            mut old_item,
        } => {
            let (chat, updated) = {
                let _guard = super::core::lock(&core.writes);
                let chat = core.resolve_merged(&chat);
                old_item.chat_id = chat.clone();
                let updated = core.get_chat(&chat).is_some()
                    && core
                        .checked(core.store.replace_message(&old_item))
                        .is_some();
                (chat, updated)
            };
            if updated {
                core.emit_message_and_preview(&chat, &id);
            }
            core.error(
                Some(chat),
                format!("Could not delete message for everyone (server code {code})"),
            );
        }
        PendingAction::React {
            chat,
            id,
            previous,
            own_sender,
        } => {
            let restore = previous.unwrap_or(Reaction {
                emoji: String::new(),
                sender_id: own_sender,
                sender_name: Some("You".to_owned()),
            });
            let (chat, updated) = {
                let _guard = super::core::lock(&core.writes);
                let chat = core.resolve_merged(&chat);
                let updated = core.get_chat(&chat).is_some()
                    && core.checked(core.store.set_reaction(&chat, &id, &restore)) == Some(true);
                (chat, updated)
            };
            if updated {
                core.emit_message(&chat, &id);
            }
            core.error(Some(chat), format!("Could not react (server code {code})"));
        }
    }
}

fn chat_presence(core: &Core, update: &whatsapp_rust::types::events::ChatPresenceUpdate) {
    let source = &update.source;
    if source.is_from_me {
        return;
    }
    if let Some(alt) = source.sender_alt.as_ref() {
        if !source.is_group {
            core.learn(&source.chat, alt);
        }
        core.learn(&source.sender, alt);
    }
    let chat = if source.is_group {
        source.chat.to_non_ad_string()
    } else {
        core.canonical(&source.chat, source.sender_alt.as_ref())
    };
    let user = core.canonical(&source.sender, source.sender_alt.as_ref());
    let chat = ChatId::new(chat);
    let user = UserId::new(user);
    match update.state {
        ChatActivity::Typing => core.set_presence(&chat, &user, PresenceState::Composing),
        ChatActivity::RecordingAudio => core.set_presence(&chat, &user, PresenceState::Recording),
        _ => core.stopped_typing(&chat, &user),
    }
}

fn user_presence(core: &Core, update: &whatsapp_rust::types::events::PresenceUpdate) {
    let user = core.canonical(&update.from, None);
    let presence = match (&update.status, update.last_seen) {
        (PresenceStatus::Available, _) => PresenceState::Available,
        (_, Some(seen)) => PresenceState::LastSeen(seen.as_secs()),
        _ => PresenceState::Unavailable,
    };
    core.set_presence(
        &ChatId::new(user.as_str()),
        &UserId::new(user.as_str()),
        presence,
    );
}

fn handle_app_state_event(core: &Core, event: &Event) {
    match event {
        Event::PinUpdate(update) => core.set_flags(
            &chat_id(core, &update.jid),
            ChatFlags::pinned(update.action.pinned.unwrap_or(false)),
        ),
        Event::MuteUpdate(update) => core.set_flags(
            &chat_id(core, &update.jid),
            ChatFlags::muted(convert::muted_until(
                update.action.muted,
                update.action.mute_end_timestamp,
            )),
        ),
        Event::ArchiveUpdate(update) => core.set_flags(
            &chat_id(core, &update.jid),
            ChatFlags::archived(update.action.archived.unwrap_or(false)),
        ),
        Event::LockChatUpdate(update) => core.set_chat_locked(
            &chat_id(core, &update.jid),
            update.action.locked.unwrap_or(false),
        ),
        Event::FavoritesUpdate(update) => {
            let mut ids: Vec<ChatId> = Vec::new();
            for favorite in &update.action.favorites {
                let Some(raw) = favorite.id.as_deref() else {
                    continue;
                };
                if let Some(chat) = jid::canonical_chat(core, raw)
                    && !ids.contains(&chat)
                {
                    ids.push(chat);
                }
            }
            if core
                .checked(core.store.replace_favorite_chats(&ids))
                .is_some()
            {
                core.refresh_all_chats();
            }
        }
        Event::LabelEditUpdate(update) => {
            let action = &update.action;
            let deleted = action.deleted.unwrap_or(false);
            if deleted {
                if core
                    .checked(core.store.delete_label(&update.label_id))
                    .is_some()
                {
                    core.emit_labels();
                    core.refresh_all_chats();
                }
            } else if is_custom_label_action(action) {
                let existing = core
                    .labels()
                    .into_iter()
                    .find(|label| label.id == update.label_id);
                let label = ChatLabel {
                    id: update.label_id.clone(),
                    name: action
                        .name
                        .clone()
                        .filter(|name| !name.trim().is_empty())
                        .or_else(|| existing.as_ref().map(|label| label.name.clone()))
                        .unwrap_or_else(|| "List".to_owned()),
                    color: action
                        .color
                        .or_else(|| existing.as_ref().map(|label| label.color))
                        .unwrap_or(0),
                    order_index: action
                        .order_index
                        .or_else(|| existing.as_ref().map(|label| label.order_index))
                        .unwrap_or_else(|| {
                            core.labels()
                                .iter()
                                .map(|label| label.order_index)
                                .max()
                                .unwrap_or(-1)
                                .saturating_add(1)
                        }),
                };
                if core.checked(core.store.upsert_label(&label)).is_some() {
                    core.emit_labels();
                }
            }
        }
        Event::LabelAssociationUpdate(update) => {
            let chat = chat_id(core, &update.chat_jid);
            if core
                .checked(core.store.set_chat_label(
                    &chat,
                    &update.label_id,
                    update.action.labeled.unwrap_or(false),
                ))
                .is_some()
            {
                core.refresh_chat(&chat);
            }
        }
        Event::MarkChatAsReadUpdate(update) => {
            let read = update.action.read.unwrap_or(true);
            core.update_chat(&chat_id(core, &update.jid), |chat| {
                chat.unread_count = if read { 0 } else { chat.unread_count.max(1) };
                true
            });
        }
        Event::StarUpdate(update) => {
            let chat = chat_id(core, &update.chat_jid);
            let id = MessageId::new(update.message_id.as_str());
            let starred = update.action.starred.unwrap_or(false);
            if core.checked(core.store.set_starred(&chat, &id, starred)) == Some(true) {
                core.emit_message(&chat, &id);
            }
        }
        Event::DeleteMessageForMeUpdate(update) => {
            let chat = chat_id(core, &update.chat_jid);
            remove_message(core, &chat, &MessageId::new(update.message_id.as_str()));
        }
        Event::DeleteChatUpdate(update) => {
            let at = update
                .action
                .message_range
                .as_option()
                .and_then(|r| r.last_message_timestamp)
                .and_then(|ts| normalize_secs(ts.max(0) as u64))
                .unwrap_or_else(|| {
                    update
                        .action_timestamp
                        .unwrap_or(update.timestamp)
                        .as_secs()
                });
            remove_chat(core, &chat_id(core, &update.jid), at, false, true);
        }
        Event::ClearChatUpdate(update) => {
            let at = update
                .action
                .message_range
                .as_option()
                .and_then(|r| r.last_message_timestamp)
                .and_then(|ts| normalize_secs(ts.max(0) as u64))
                .unwrap_or_else(|| {
                    update
                        .action_timestamp
                        .unwrap_or(update.timestamp)
                        .as_secs()
                });
            remove_chat(
                core,
                &chat_id(core, &update.jid),
                at,
                true,
                update.delete_starred,
            );
        }
        Event::ContactUpdate(update) => {
            let alias = |value: &Option<String>| value.as_deref().and_then(jid::parse);
            for other in [alias(&update.action.lid_jid), alias(&update.action.pn_jid)]
                .into_iter()
                .flatten()
            {
                core.learn(&update.jid, &other);
            }
            let user = core.canonical(&update.jid, alias(&update.action.pn_jid).as_ref());
            let name = update
                .action
                .full_name
                .as_deref()
                .or(update.action.first_name.as_deref());
            core.update_contact(&user, name, None);
        }
        Event::ContactRemoved(update) => {
            core.forget_contact_name(&chat_id(core, &update.jid).0);
        }
        Event::ContactNumberChanged(update) => {
            for (pn, lid) in [
                (&update.old_jid, update.old_lid.as_ref()),
                (&update.new_jid, update.new_lid.as_ref()),
            ] {
                if let Some(lid) = lid {
                    core.learn(pn, lid);
                }
            }
            core.move_number(
                &chat_id(core, &update.old_jid),
                &chat_id(core, &update.new_jid),
            );
        }
        Event::OfflineSyncInterrupted(update) => {
            tracing::warn!(
                total = update.total,
                delivered = update.delivered,
                "the offline message backlog was interrupted; the rest arrives after reconnecting"
            );
        }
        Event::AppStateSyncFailed(update) => {
            tracing::warn!(
                fatal = update.fatal.len(),
                retryable = update.retryable.len(),
                skipped = update.skipped.len(),
                "syncing chat settings with the phone failed"
            );
            if !update.fatal.is_empty() {
                core.error(
                    None,
                    "Some chat settings (pins, mutes, archives, stars) couldn't sync with your phone",
                );
            }
        }
        Event::DisableLinkPreviewsUpdate(update) => {
            let mut settings = core.settings();
            if settings.disable_link_previews != update.previews_disabled {
                settings.disable_link_previews = update.previews_disabled;
                core.set_settings(settings);
            }
        }
        Event::UnarchiveChatsSettingUpdate(update) => {
            let keep_archived = !update.unarchive_chats;
            let mut settings = core.settings();
            if settings.keep_chats_archived != keep_archived {
                settings.keep_chats_archived = keep_archived;
                core.set_settings(settings);
            }
        }
        Event::FavoriteStickerUpdate(update) => {
            let favorite = update.action.is_favorite.unwrap_or(false);
            let timestamp = update.timestamp.as_secs();
            let filehash = update.filehash.clone();
            let width = update.action.width;
            let height = update.action.height;
            let has_path = core
                .sticker_entries()
                .iter()
                .any(|entry| entry.filehash == filehash && !entry.path.as_os_str().is_empty());
            let path = if favorite && !has_path {
                find_local_sticker(core, &filehash)
            } else {
                None
            };
            core.update_sticker_catalog(|catalog| {
                catalog.set_favorite(&filehash, favorite, timestamp, path, width, height)
            });
        }
        Event::RemoveRecentStickerUpdate(update) => {
            let cutoff = update.action.last_sticker_sent_ts.map(sync_ts_to_secs);
            let filehash = update.filehash.clone();
            core.update_sticker_catalog(|catalog| catalog.remove_recent(&filehash, cutoff));
        }
        Event::UserStatusMuteUpdate(update) => {
            let user = UserId::new(core.canonical(&update.jid, None));
            let muted = update.action.muted.unwrap_or(false);
            if core
                .checked(core.store.set_status_muted(&user, muted))
                .is_some()
            {
                super::actions::load_statuses(core);
            }
        }
        _ => {}
    }
}

fn is_custom_label_action(
    action: &whatsapp_rust::prelude::wa::sync_action_value::LabelEditAction,
) -> bool {
    match action.r#type {
        Some(whatsapp_rust::prelude::wa::sync_action_value::label_edit_action::ListType::CUSTOM) => {
            true
        }
        Some(whatsapp_rust::prelude::wa::sync_action_value::label_edit_action::ListType::NONE) => {
            action.predefined_id.is_none()
        }
        Some(_) => false,
        None => action.predefined_id.is_none(),
    }
}

fn sync_ts_to_secs(raw: i64) -> i64 {
    if raw >= 100_000_000_000 {
        raw / 1000
    } else {
        raw
    }
}

fn find_local_sticker(core: &Core, filehash: &str) -> Option<PathBuf> {
    fn scan(dir: &Path, filehash: &str) -> Option<PathBuf> {
        let entries = std::fs::read_dir(dir).ok()?;
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                if let Some(found) = scan(&path, filehash) {
                    return Some(found);
                }
            } else if path
                .extension()
                .and_then(|extension| extension.to_str())
                .is_some_and(|extension| extension.eq_ignore_ascii_case("webp"))
                && crate::media::sticker_filehash_of_path(&path).as_deref() == Some(filehash)
            {
                return Some(path);
            }
        }
        None
    }
    scan(&core.media_dir, filehash).or_else(|| {
        scan(
            &core.cache_dir.join(crate::media::stickers::STICKERS_DIR),
            filehash,
        )
    })
}

fn chat_id(core: &Core, jid: &Jid) -> ChatId {
    ChatId::new(core.canonical(jid, None))
}

pub fn remove_message(core: &Core, chat: &ChatId, id: &MessageId) {
    if core.checked(core.store.delete_message(chat, id)) == Some(true) {
        core.emit(BackendEvent::MessageRemoved {
            chat: chat.clone(),
            message_id: id.clone(),
        });
        core.refresh_preview(chat);
    }
}

pub(super) fn remove_chat(core: &Core, chat: &ChatId, at: i64, keep_row: bool, delete_starred: bool) {
    let guard = super::core::lock(&core.writes);
    let Some(mut summary) = core.get_chat(chat) else {
        return;
    };
    if core
        .checked(core.store.clear_messages_before(chat, at, delete_starred))
        .is_none()
    {
        return;
    }
    let remaining_page = core
        .checked(core.store.list_messages(chat, None, 51))
        .unwrap_or_default();
    if !keep_row && remaining_page.is_empty() {
        drop(guard);
        if core.delete_chat(chat) {
            core.emit(BackendEvent::ChatRemoved(chat.clone()));
        }
        return;
    }
    if let Some(newest) = remaining_page.last() {
        set_last(&mut summary, newest);
    } else {
        summary.last_message_ts = 0;
        summary.last_message_preview.clear();
        summary.last_sender = None;
        summary.last_media = None;
        summary.last_message_outgoing = false;
        summary.last_receipt = None;
    }
    let retained_unread = remaining_page
        .iter()
        .filter(|m| !m.outgoing && m.receipt != ReceiptState::Read)
        .count() as u32;
    if remaining_page.len() <= 50 {
        summary.unread_count = summary.unread_count.min(retained_unread);
    }
    let saved = core.checked(core.store.upsert_chat(&summary)).is_some();
    drop(guard);
    if saved {
        core.emit_chat(summary);
    }
    let mut messages = remaining_page;
    let has_more = messages.len() > 50;
    if has_more {
        messages.drain(..messages.len() - 50);
    }
    core.emit(BackendEvent::MessagesLoaded {
        chat: chat.clone(),
        before: None,
        messages,
        has_more,
    });
}

fn group_update(core: &Core, update: &GroupUpdate) -> Option<Signal> {
    use GroupNotificationAction as Action;
    let chat = ChatId::new(update.group_jid.to_non_ad_string());
    if core.lacks_chat(&chat) {
        let own = core.own();
        let left = match &*update.action {
            Action::Delete { .. } => true,
            Action::Remove { participants, .. } => participants
                .iter()
                .any(|p| own.is(&core.canonical(&p.jid, p.phone_number.as_ref()))),
            _ => false,
        };
        return (!left).then(|| Signal::JoinedGroup {
            chat,
            at: update.timestamp.as_secs(),
        });
    }
    if let Action::Subject { subject, .. } = &*update.action {
        core.rename_chat(&chat, subject);
    }
    if let Action::Ephemeral { expiration, .. } = &*update.action {
        core.set_chat_ephemeral(&chat, *expiration);
        if let Some(mut group) = core.get_group(&chat)
            && group.ephemeral_expiration != *expiration
        {
            group.ephemeral_expiration = *expiration;
            if core.checked(core.store.upsert_group(&group)).is_some() {
                core.emit(BackendEvent::GroupInfoLoaded(group));
            }
        }
        return None;
    }
    let mut group = core.get_group(&chat)?;
    let ids =
        |list: &[whatsapp_rust::wacore::stanza::groups::GroupParticipantInfo]| -> Vec<UserId> {
            list.iter()
                .map(|p| UserId::new(core.canonical(&p.jid, p.phone_number.as_ref())))
                .collect()
        };
    let set_admin = |group: &mut crate::domain::GroupInfo, who: Vec<UserId>, admin: bool| {
        for participant in &mut group.participants {
            if who.contains(&participant.id) {
                participant.is_admin = admin;
                participant.is_super_admin &= admin;
            }
        }
    };
    match &*update.action {
        Action::Subject { subject, .. } => group.subject = subject.clone(),
        Action::Description { description, .. } => group.description = description.clone(),
        Action::Announce => group.admins_only = true,
        Action::NotAnnounce => group.admins_only = false,
        Action::Locked { .. } => group.locked = true,
        Action::Unlocked => group.locked = false,
        Action::MembershipApprovalMode { enabled, .. } => {
            group.membership_approval = *enabled;
        }
        Action::MemberAddMode { mode, .. } => {
            group.member_add_mode_all = mode == "all_member_add";
        }
        Action::Add { participants, .. } => {
            for id in ids(participants) {
                if !group.participants.iter().any(|p| p.id == id) {
                    group.participants.push(GroupParticipant {
                        name: Some(core.name_of(id.as_str())),
                        id,
                        is_admin: false,
                        is_super_admin: false,
                        wire: None,
                    });
                }
            }
        }
        Action::Remove { participants, .. } => {
            let gone = ids(participants);
            group.participants.retain(|p| !gone.contains(&p.id));
        }
        Action::Promote { participants, .. } => set_admin(&mut group, ids(participants), true),
        Action::Demote { participants, .. } => set_admin(&mut group, ids(participants), false),
        _ => return None,
    }
    if core.checked(core.store.upsert_group(&group)).is_some() {
        core.emit(BackendEvent::GroupInfoLoaded(group));
    }
    None
}

fn receipt(core: &Core, update: &Receipt) -> Option<Signal> {
    let source = &update.source;
    let alt = if source.is_from_me {
        source.recipient_alt.as_ref()
    } else {
        source.sender_alt.as_ref()
    };
    if !source.chat.is_group()
        && let Some(alt) = alt
    {
        core.learn(&source.chat, alt);
    }
    if let Some(alt) = source.sender_alt.as_ref() {
        core.learn(&source.sender, alt);
    }
    let chat = ChatId::new(if source.chat.is_group() {
        source.chat.to_non_ad_string()
    } else {
        core.canonical(&source.chat, alt)
    });
    let ids: Vec<MessageId> = update
        .message_ids
        .iter()
        .map(|id| MessageId::new(id.as_str()))
        .collect();
    let at = update.timestamp.as_secs();
    let actor = || UserId::new(core.canonical(&source.sender, source.sender_alt.as_ref()));
    match update.r#type {
        ReceiptType::ReadSelf | ReceiptType::PlayedSelf => read_elsewhere(core, &chat, &ids),
        ReceiptType::Read | ReceiptType::Played if source.is_from_me => {
            read_elsewhere(core, &chat, &ids);
        }
        ReceiptType::Delivered if !source.is_from_me => {
            record_receipts(
                core,
                &chat,
                &ids,
                &actor(),
                ReceiptState::Delivered,
                false,
                at,
            );
            core.receipts(&chat, &ids, ReceiptState::Delivered);
        }
        ReceiptType::Read | ReceiptType::Played => {
            let played = update.r#type == ReceiptType::Played;
            let reader = actor();
            record_receipts(core, &chat, &ids, &reader, ReceiptState::Read, played, at);
            if source.chat.is_group() {
                let (read, need_group_info) = core.group_reads(&chat, &ids, &reader);
                core.receipts(&chat, &ids, ReceiptState::Delivered);
                core.receipts(&chat, &read, ReceiptState::Read);
                if need_group_info {
                    return Some(Signal::FetchGroupInfo(chat));
                }
            } else {
                core.receipts(&chat, &ids, ReceiptState::Read);
            }
        }
        _ => {}
    }
    None
}

fn record_receipts(
    core: &Core,
    chat: &ChatId,
    ids: &[MessageId],
    user: &UserId,
    receipt: ReceiptState,
    played: bool,
    at: i64,
) {
    if user.0.is_empty() || (chat.as_str().ends_with("@g.us") && user.0 == chat.0) {
        return;
    }
    for id in ids {
        if core
            .get_message(chat, id)
            .is_some_and(|message| message.outgoing)
        {
            let _ = core.checked(core.store.record_message_receipt(
                chat, id, user, receipt, played, at,
            ));
        }
    }
}

fn read_elsewhere(core: &Core, chat: &ChatId, ids: &[MessageId]) {
    for id in ids {
        core.checked(core.store.update_receipt(chat, id, ReceiptState::Read));
    }
    let _ = core.checked(core.store.mark_incoming_read(chat));
    core.update_chat(chat, |summary| {
        let changed = summary.unread_count != 0;
        summary.unread_count = 0;
        changed
    });
}

struct Author {
    id: String,
    from_me: bool,
}

impl Author {
    fn wrote(&self, core: &Core, target: &MessageItem) -> bool {
        if self.from_me {
            target.outgoing
        } else {
            !target.outgoing && core.canonical_str(target.sender_id.as_str()) == self.id
        }
    }
}

fn quoted(core: &Core, chat: &ChatId, message: &wa::Message) -> Option<QuotedMessage> {
    let (id, participant, preview) = convert::quote(message)?;
    let id = MessageId::new(id);
    let original = core.get_message(chat, &id);
    let sender_name = match (participant, &original) {
        (Some(participant), _) => {
            let participant = core.canonical_str(&participant);
            if core.own().is(&participant) {
                "You".to_owned()
            } else {
                core.name_of(&participant)
            }
        }
        (None, Some(original)) => original.sender_name.clone(),
        (None, None) => String::new(),
    };
    let preview = if preview.is_empty() {
        original
            .as_ref()
            .map(|o| o.kind.preview())
            .unwrap_or_default()
    } else {
        preview
    };
    let thumbnail_path = original.and_then(|o| o.kind.quote_thumbnail());
    Some(QuotedMessage {
        message_id: id,
        sender_name,
        preview,
        thumbnail_path,
        remote_jid: None,
    })
}

const EVERYONE_TOKENS: [&str; 2] = ["all", "everyone"];

fn mentions(core: &Core, message: &wa::Message, body: &str) -> Vec<Mention> {
    let (jids, everyone) = convert::mentioned(message);
    let mut out: Vec<Mention> = jids
        .iter()
        .filter_map(|raw| jid::parse(raw))
        .filter(|address| !address.user.is_empty())
        .map(|address| Mention {
            token: address.user.to_string(),
            user: Some(UserId::new(core.canonical(&address, None))),
            wire: Some(address.to_non_ad_string()),
        })
        .collect();
    if everyone {
        out.extend(
            EVERYONE_TOKENS
                .iter()
                .filter(|token| body.contains(&format!("@{token}")))
                .map(|token| Mention::everyone(token)),
        );
    }
    out
}

#[allow(clippy::too_many_arguments)]
fn item(
    core: &Core,
    chat: &ChatId,
    id: MessageId,
    sender: (&str, &str),
    outgoing: bool,
    timestamp: i64,
    kind: MessageKind,
    message: Option<&wa::Message>,
) -> MessageItem {
    let mentions = message
        .map(|m| mentions(core, m, &kind.preview()))
        .unwrap_or_default();
    let mut item = MessageItem {
        id,
        chat_id: chat.clone(),
        sender_id: UserId::new(sender.0),
        sender_name: sender.1.to_owned(),
        outgoing,
        timestamp,
        kind,
        reply_to: message.and_then(|m| quoted(core, chat, m)),
        reactions: Vec::new(),
        receipt: if outgoing {
            ReceiptState::Sent
        } else {
            ReceiptState::Pending
        },
        edited: false,
        deleted: false,
        starred: false,
        forwarded: message.is_some_and(convert::is_forwarded),
        mentions,
        view_once: false,
        view_once_opened: false,
        kept: false,
        ephemeral_expiration: message
            .and_then(|m| m.get_ephemeral_expiration())
            .unwrap_or(0),
        link_preview: None,
    };
    if let Some(bytes) = message.and_then(convert::thumbnail) {
        core.save_thumbnail(&mut item, bytes);
    }
    if let Some(parsed) = message.and_then(convert::link_preview) {
        item.link_preview = Some(parsed.preview);
        if let Some(bytes) = parsed.thumbnail {
            core.save_link_preview_thumbnail(&mut item, &bytes);
        }
    }
    item
}

fn sender_name(core: &Core, user: &str, from_me: bool, push_name: &str) -> String {
    if from_me {
        return "You".to_owned();
    }
    core.contact(user)
        .and_then(|c| c.name)
        .or_else(|| (!push_name.is_empty()).then(|| push_name.to_owned()))
        .unwrap_or_else(|| core.name_of(user))
}

fn resolve_inbound_timestamp(inbound: &InboundMessage) -> (i64, bool, bool) {
    let info = &inbound.info;
    let recovered = info.unavailable_request_id.is_some();
    let raw_ts = if recovered {
        info.server_timestamp_us
            .map(|us| us / 1_000_000)
            .filter(|&secs| secs > 0)
            .unwrap_or_else(|| info.timestamp.as_secs())
    } else {
        info.timestamp.as_secs()
    };
    let ts = normalize_secs(raw_ts.max(0) as u64).unwrap_or(raw_ts);
    let recent_recovered = recovered && (now() - ts).abs() <= 86_400;
    (ts, recovered, recent_recovered)
}

#[allow(clippy::too_many_arguments)]
fn ingest_new_message(
    core: &Core,
    inbound: &InboundMessage,
    chat: &ChatId,
    id: MessageId,
    author: &Author,
    kind: MessageKind,
    view_once: bool,
    ts: i64,
    recovered: bool,
    recent_recovered: bool,
    effective_live: bool,
) -> Option<Signal> {
    let info = &inbound.info;
    let source = &info.source;
    let group = source.chat.is_group();
    let from_me = author.from_me;

    let existing = core.checked(core.store.get_message(chat, &id))?;
    let replacing_placeholder = existing
        .as_ref()
        .is_some_and(|m| m.kind == MessageKind::Unavailable);
    if let Some(existing) = existing.filter(|_| !replacing_placeholder) {
        if from_me
            && !recovered
            && ts > 0
            && existing.timestamp != ts
            && core.checked(core.store.set_message_timestamp(chat, &id, ts)) == Some(true)
        {
            core.emit_message_and_preview(chat, &id);
        }
        return None;
    }

    let name = sender_name(core, &author.id, from_me, info.push_name.as_str());
    let mut new = item(
        core,
        chat,
        id,
        (&author.id, &name),
        from_me,
        ts,
        kind,
        Some(&inbound.message),
    );
    new.view_once = view_once;
    if new.ephemeral_expiration == 0 {
        new.ephemeral_expiration = inbound.ephemeral_expiration.unwrap_or(0);
    }
    let raw_bytes = inbound.message.get_base_message().encode_to_vec();
    let (new, summary) =
        core.insert_message_with_chat(new, Some(&raw_bytes), false, |summary, saved| {
            if saved.timestamp >= summary.last_message_ts {
                set_last(summary, saved);
            }
            if !replacing_placeholder && (!recovered || recent_recovered) {
                summary.unread_count = if from_me {
                    0
                } else {
                    summary.unread_count.saturating_add(1)
                };
            }
        })?;
    apply_pending_mutations(core, &new.chat_id, &new.id);
    let chat = new.chat_id.clone();
    if !from_me
        && (group
            || matches!(
                &new.kind,
                MessageKind::Poll { .. }
                    | MessageKind::Event { .. }
                    | MessageKind::GroupInvite { .. }
            ))
    {
        core.remember_wire_sender(&chat, &new.id, &source.sender);
    }
    core.stopped_typing(&chat, &new.sender_id);
    if from_me || !effective_live {
        return None;
    }
    match core.get_message(&chat, &new.id) {
        Some(updated) if updated.deleted => None,
        Some(updated) => announce_new(core, &summary, &updated, &name),
        None => announce_new(core, &summary, &new, &name),
    }
}

fn announce_new(
    core: &Core,
    summary: &ChatSummary,
    new: &MessageItem,
    name: &str,
) -> Option<Signal> {
    let who = (summary.kind == ChatKind::Group).then_some(name);
    let settings = core.settings();
    if let Some(body) = convert::notification_body(&settings, summary, who, &new.kind, now()) {
        core.emit(BackendEvent::Notify(NotificationPayload {
            chat_id: new.chat_id.clone(),
            message_id: new.id.clone(),
            title: summary.title.clone(),
            body,
            avatar_path: summary.avatar_path.clone(),
        }));
    }
    (!new.view_once && settings.should_auto_download(&new.kind))
        .then(|| Signal::AutoDownload(new.chat_id.clone(), new.id.clone()))
}

pub fn persist_batch(core: &Core, batch: &[InboundMessage]) {
    for inbound in batch {
        let _ = message(core, inbound, false);
    }
}

pub fn announce_committed(core: &Core, batch: &[InboundMessage]) -> Vec<Signal> {
    let mut signals = Vec::new();
    for inbound in batch {
        if inbound.info.source.is_from_me
            || !matches!(
                convert::classify(&inbound.message),
                Content::Message { .. }
            )
        {
            continue;
        }
        let (_, recovered, recent_recovered) = resolve_inbound_timestamp(inbound);
        if recovered && !recent_recovered {
            continue;
        }
        let Some((chat, _)) = resolve_origin(core, &inbound.info) else {
            continue;
        };
        let chat = core.resolve_merged(&chat);
        let id = MessageId::new(inbound.info.id.as_str());
        let (Some(stored), Some(summary)) = (core.get_message(&chat, &id), core.get_chat(&chat))
        else {
            continue;
        };
        if stored.kind == MessageKind::Unavailable {
            continue;
        }
        let name = stored.sender_name.clone();
        signals.extend(announce_new(core, &summary, &stored, &name));
    }
    signals
}

fn resolve_origin(core: &Core, info: &MessageInfo) -> Option<(ChatId, Author)> {
    let source = &info.source;
    if !jid::is_chat(&source.chat) {
        return None;
    }
    let group = source.chat.is_group();
    let from_me = source.is_from_me;
    let chat_alt = if group {
        None
    } else if from_me {
        source.recipient_alt.as_ref()
    } else {
        source.sender_alt.as_ref()
    };
    if let Some(alt) = chat_alt {
        core.learn(&source.chat, alt);
    }
    if let Some(alt) = &source.sender_alt {
        core.learn(&source.sender, alt);
    }
    let chat = ChatId::new(core.canonical(&source.chat, chat_alt));
    let own = core.own();
    let sender = if from_me && !own.id().is_empty() {
        own.id()
    } else {
        core.canonical(&source.sender, source.sender_alt.as_ref())
    };
    if !from_me {
        core.update_contact(&sender, None, Some(info.push_name.as_str()));
    }
    Some((
        chat,
        Author {
            id: sender,
            from_me,
        },
    ))
}

fn undecryptable(core: &Core, event: &UndecryptableMessage) {
    let info = &event.info;
    tracing::warn!(
        message_id = %info.id,
        unavailable = event.is_unavailable,
        unavailable_type = ?event.unavailable_type,
        decrypt_fail_mode = ?event.decrypt_fail_mode,
        "a message could not be decrypted; storing a placeholder until it is resent"
    );
    let Some((chat, author)) = resolve_origin(core, info) else {
        return;
    };
    let id = MessageId::new(info.id.as_str());
    if core
        .checked(core.store.get_message(&chat, &id))
        .flatten()
        .is_some()
    {
        return;
    }
    let raw_ts = info.timestamp.as_secs();
    let ts = normalize_secs(raw_ts.max(0) as u64).unwrap_or(raw_ts);
    let name = sender_name(core, &author.id, author.from_me, info.push_name.as_str());
    let placeholder = item(
        core,
        &chat,
        id,
        (&author.id, &name),
        author.from_me,
        ts,
        MessageKind::Unavailable,
        None,
    );
    let from_me = author.from_me;
    if let Some((saved, _)) = core.insert_message_with_chat(placeholder, None, false, |summary, saved| {
        if saved.timestamp >= summary.last_message_ts {
            set_last(summary, saved);
        }
        if !from_me {
            summary.unread_count = summary.unread_count.saturating_add(1);
        }
    }) && info.source.chat.is_group()
        && !from_me
    {
        core.remember_wire_sender(&saved.chat_id, &saved.id, &info.source.sender);
    }
}

fn status_message(core: &Core, inbound: &InboundMessage) {
    let info = &inbound.info;
    let source = &info.source;
    if let Content::Revoke { target } = convert::classify(&inbound.message) {
        if core
            .checked(core.store.delete_status(&MessageId::new(target)))
            == Some(true)
        {
            super::actions::load_statuses(core);
        }
        return;
    }
    let Some(mut content) = convert::status_content(&inbound.message) else {
        return;
    };
    if let Some(alt) = &source.sender_alt {
        core.learn(&source.sender, alt);
    }
    let from_me = source.is_from_me;
    let author = core.canonical(&source.sender, source.sender_alt.as_ref());
    let author_name = sender_name(core, &author, from_me, info.push_name.as_str());
    let id = MessageId::new(info.id.as_str());
    let (ts, _, _) = resolve_inbound_timestamp(inbound);
    let ts = if ts > 0 { ts } else { now() };
    if let Some(thumbnail) = convert::thumbnail(&inbound.message) {
        let path = core.status_media_path(&id, "jpg").with_extension("thumb.jpg");
        if std::fs::create_dir_all(&core.media_dir)
            .and_then(|()| std::fs::write(&path, thumbnail))
            .is_ok()
            && let Some(media) = content.media_mut()
        {
            media.thumbnail_path = Some(path);
        }
    }
    let raw_bytes = inbound.message.get_base_message().encode_to_vec();
    let item = StatusItem {
        id,
        author: UserId::new(author),
        author_name,
        wire_author: Some(source.sender.to_non_ad_string()),
        outgoing: from_me,
        timestamp: ts,
        content,
        viewed: from_me,
        raw_proto: None,
    };
    if core
        .checked(core.store.upsert_status(&item, Some(&raw_bytes)))
        .is_some()
    {
        super::actions::load_statuses(core);
    }
}

fn message(core: &Core, inbound: &InboundMessage, live: bool) -> Option<Signal> {
    let info = &inbound.info;
    let source = &info.source;
    if source.chat.is_status_broadcast() {
        status_message(core, inbound);
        return None;
    }
    if !jid::is_chat(&source.chat) {
        return None;
    }
    let group = source.chat.is_group();

    let (chat, author) = resolve_origin(core, info)?;
    let id = MessageId::new(info.id.as_str());
    let (ts, recovered, recent_recovered) = resolve_inbound_timestamp(inbound);
    let effective_live = live && (!recovered || recent_recovered);
    let wire = source.sender.to_non_ad_string();
    if let Some(target) = inbound.comment_target.as_deref()
        && let Some(parent) = target.id.as_deref().filter(|id| !id.is_empty())
    {
        ingest_comment(core, inbound, &chat, &author, parent, ts);
        return None;
    }
    if let Some(secret) = convert::message_secret(&inbound.message) {
        let _ = core.checked(core.store.set_message_secret(&chat, &id, &secret));
    }

    match convert::classify(&inbound.message) {
        Content::Message { kind, view_once } => ingest_new_message(
            core,
            inbound,
            &chat,
            id,
            &author,
            kind,
            view_once,
            ts,
            recovered,
            recent_recovered,
            effective_live,
        ),
        Content::Edit { target, body } => {
            edit(core, &chat, &MessageId::new(target), &author, &body, ts);
            None
        }
        Content::Revoke { target } => {
            let admin = group && info.edit == EditAttribute::AdminRevoke;
            revoke(core, &chat, &MessageId::new(target), &author, admin, ts);
            None
        }
        Content::Reaction { target, emoji } => {
            react(core, &chat, &MessageId::new(target), &author, emoji, ts);
            None
        }
        Content::PollVote {
            target,
            enc_payload,
            enc_iv,
        } => {
            poll_vote(
                core,
                &chat,
                &MessageId::new(target),
                &author,
                &wire,
                &enc_payload,
                &enc_iv,
                ts,
            );
            None
        }
        Content::EventResponse {
            target,
            enc_payload,
            enc_iv,
        } => {
            event_response(
                core,
                &chat,
                &MessageId::new(target),
                &author,
                &wire,
                &enc_payload,
                &enc_iv,
                ts,
            );
            None
        }
        Content::Pin {
            target,
            pin,
            duration_secs,
        } => {
            pin_changed(core, &chat, &MessageId::new(target), pin, duration_secs);
            None
        }
        Content::Keep { target, keep } => {
            keep_changed(core, &chat, &MessageId::new(target), keep);
            None
        }
        Content::EphemeralSetting { duration_secs } => {
            core.set_chat_ephemeral(&chat, duration_secs);
            None
        }
        Content::Ignore => None,
    }
}

fn ingest_comment(
    core: &Core,
    inbound: &InboundMessage,
    chat: &ChatId,
    author: &Author,
    parent: &str,
    ts: i64,
) {
    let Content::Message { kind, .. } = convert::classify(&inbound.message) else {
        return;
    };
    let text = match &kind {
        MessageKind::Text(body) => body.trim().to_owned(),
        _ => kind.searchable_text().unwrap_or_else(|| kind.preview()),
    };
    if text.trim().is_empty() {
        return;
    }
    let parent_message_id = MessageId::new(parent);
    let name = sender_name(
        core,
        &author.id,
        author.from_me,
        inbound.info.push_name.as_str(),
    );
    let comment = CommentItem {
        id: MessageId::new(inbound.info.id.as_str()),
        chat_id: chat.clone(),
        parent_message_id: parent_message_id.clone(),
        sender_id: UserId::new(author.id.as_str()),
        sender_name: name,
        outgoing: author.from_me,
        timestamp: ts,
        text,
    };
    if core.upsert_comment(comment) {
        core.emit(BackendEvent::MessageCommentsLoaded {
            chat: chat.clone(),
            parent_message_id: parent_message_id.clone(),
            comments: core.comments(chat, &parent_message_id),
        });
        core.emit(BackendEvent::CommentCountsUpdated {
            chat: chat.clone(),
            counts: core.comment_counts(chat),
        });
    }
}

fn stage_pending_mutation(
    core: &Core,
    chat: &ChatId,
    target: &MessageId,
    author: &Author,
    ts: i64,
    kind: PendingMutationKind,
) {
    let _ = core.checked(core.store.save_pending_mutation(&PendingMutation {
        chat_id: chat.clone(),
        target_id: target.clone(),
        author_id: UserId::new(author.id.as_str()),
        from_me: author.from_me,
        timestamp: ts,
        kind,
    }));
}

fn apply_pending_mutations(core: &Core, chat: &ChatId, target: &MessageId) {
    let Some(mutations) = core.checked(core.store.take_pending_mutations(chat, target)) else {
        return;
    };
    for mutation in mutations {
        let author = Author {
            id: core.canonical_str(mutation.author_id.as_str()),
            from_me: mutation.from_me,
        };
        match mutation.kind {
            PendingMutationKind::Edit { body } => {
                edit(core, chat, target, &author, &body, mutation.timestamp);
            }
            PendingMutationKind::Revoke { admin } => {
                revoke(core, chat, target, &author, admin, mutation.timestamp);
            }
            PendingMutationKind::React { emoji } => {
                react(core, chat, target, &author, emoji, mutation.timestamp);
            }
            PendingMutationKind::PollVote {
                enc_payload,
                enc_iv,
                voter_wire,
            } => {
                poll_vote(
                    core,
                    chat,
                    target,
                    &author,
                    &voter_wire,
                    &enc_payload,
                    &enc_iv,
                    mutation.timestamp,
                );
            }
            PendingMutationKind::EventResponse {
                enc_payload,
                enc_iv,
                responder_wire,
            } => {
                event_response(
                    core,
                    chat,
                    target,
                    &author,
                    &responder_wire,
                    &enc_payload,
                    &enc_iv,
                    mutation.timestamp,
                );
            }
        }
    }
}

fn edit(core: &Core, chat: &ChatId, target: &MessageId, author: &Author, body: &str, ts: i64) {
    let Some(original) = core.get_message(chat, target) else {
        stage_pending_mutation(
            core,
            chat,
            target,
            author,
            ts,
            PendingMutationKind::Edit {
                body: body.to_owned(),
            },
        );
        return;
    };
    if original.kind == MessageKind::Unavailable {
        stage_pending_mutation(
            core,
            chat,
            target,
            author,
            ts,
            PendingMutationKind::Edit {
                body: body.to_owned(),
            },
        );
        return;
    }
    if original.deleted || !author.wrote(core, &original) {
        return;
    }
    if core.checked(core.store.update_body(chat, target, body)) == Some(true) {
        let updated_raw = match &original.kind {
            MessageKind::Text(_) => Some(wa::Message::text(body)),
            MessageKind::Image { .. } | MessageKind::Video { .. } => {
                super::outgoing::raw_message(core, chat, target)
                    .and_then(|raw| raw.media_with_caption(body))
            }
            _ => None,
        };
        if let Some(updated_raw) = updated_raw {
            let _ = core.checked(core.store.set_raw_message(
                chat,
                target,
                &updated_raw.encode_to_vec(),
            ));
        }
        core.emit_message_and_preview(chat, target);
    }
}

fn revoke(core: &Core, chat: &ChatId, target: &MessageId, author: &Author, admin: bool, ts: i64) {
    let Some(original) = core.get_message(chat, target) else {
        stage_pending_mutation(
            core,
            chat,
            target,
            author,
            ts,
            PendingMutationKind::Revoke { admin },
        );
        return;
    };
    if !admin && !author.wrote(core, &original) {
        return;
    }
    if core.checked(core.store.mark_deleted(chat, target)) == Some(true) {
        core.emit_message_and_preview(chat, target);
    }
}

fn pin_changed(
    core: &Core,
    chat: &ChatId,
    target: &MessageId,
    pin: bool,
    duration_secs: u32,
) {
    if pin {
        let secs = if duration_secs == 0 {
            convert::DEFAULT_PIN_DURATION_SECS
        } else {
            duration_secs
        };
        let until = now().saturating_add(i64::from(secs));
        core.set_chat_pinned_message(chat, Some(target), Some(until));
    } else {
        core.set_chat_pinned_message(chat, None, None);
    }
}

fn keep_changed(core: &Core, chat: &ChatId, target: &MessageId, keep: bool) {
    if core.checked(core.store.set_message_kept(chat, target, keep)) == Some(true) {
        core.emit_message(chat, target);
    }
}

fn react(core: &Core, chat: &ChatId, target: &MessageId, author: &Author, emoji: String, ts: i64) {
    if core.get_message(chat, target).is_none() {
        stage_pending_mutation(
            core,
            chat,
            target,
            author,
            ts,
            PendingMutationKind::React { emoji },
        );
        return;
    }
    let reaction = Reaction {
        emoji,
        sender_id: UserId::new(author.id.as_str()),
        sender_name: Some(sender_name(core, &author.id, author.from_me, "")),
    };
    if core.checked(core.store.set_reaction(chat, target, &reaction)) == Some(true) {
        core.emit_message(chat, target);
    }
}

fn push_unique(list: &mut Vec<String>, value: &str) {
    let value = value.trim();
    if !value.is_empty() && !list.iter().any(|existing| existing == value) {
        list.push(value.to_owned());
    }
}

fn identity_candidates(core: &Core, wire: &str, canonical: &str, from_me: bool) -> Vec<String> {
    let mut out = Vec::new();
    if from_me {
        let own = core.own();
        if let Some(pn) = own.pn.as_deref() {
            push_unique(&mut out, pn);
        }
        if let Some(lid) = own.lid.as_deref() {
            push_unique(&mut out, lid);
        }
    }
    push_unique(&mut out, wire);
    push_unique(&mut out, canonical);
    for base in [wire, canonical] {
        if let Some(other) = core.swap_user(base) {
            push_unique(&mut out, &other);
        }
    }
    out
}

#[allow(clippy::too_many_arguments)]
fn stage_poll_vote(
    core: &Core,
    chat: &ChatId,
    target: &MessageId,
    author: &Author,
    voter_wire: &str,
    enc_payload: &[u8],
    enc_iv: &[u8],
    ts: i64,
) {
    stage_pending_mutation(
        core,
        chat,
        target,
        author,
        ts,
        PendingMutationKind::PollVote {
            enc_payload: enc_payload.to_vec(),
            enc_iv: enc_iv.to_vec(),
            voter_wire: voter_wire.to_owned(),
        },
    );
}

fn decrypt_poll_choice(
    secret: &[u8],
    target: &str,
    enc_payload: &[u8],
    enc_iv: &[u8],
    creators: &[String],
    voters: &[String],
    options: &[PollOption],
) -> Option<Vec<String>> {
    let ciphertext = PollVoteCiphertext {
        enc_payload,
        enc_iv,
    };
    for creator in creators {
        for voter in voters {
            let Ok(hashes) = decrypt_poll_vote_with_secret(
                ciphertext,
                secret,
                target,
                creator,
                voter,
            ) else {
                continue;
            };
            let selected = hashes
                .iter()
                .filter_map(|hash| {
                    options
                        .iter()
                        .find(|option| compute_option_hash(&option.name).as_slice() == hash.as_slice())
                        .map(|option| option.name.clone())
                })
                .collect();
            return Some(selected);
        }
    }
    None
}

#[allow(clippy::too_many_arguments)]
fn poll_vote(
    core: &Core,
    chat: &ChatId,
    target: &MessageId,
    author: &Author,
    voter_wire: &str,
    enc_payload: &[u8],
    enc_iv: &[u8],
    ts: i64,
) {
    let Some(message) = core.get_message(chat, target) else {
        stage_poll_vote(
            core,
            chat,
            target,
            author,
            voter_wire,
            enc_payload,
            enc_iv,
            ts,
        );
        return;
    };
    if message.kind == MessageKind::Unavailable {
        stage_poll_vote(
            core,
            chat,
            target,
            author,
            voter_wire,
            enc_payload,
            enc_iv,
            ts,
        );
        return;
    }
    let MessageKind::Poll { options, .. } = &message.kind else {
        return;
    };
    let Some(secret) = core
        .checked(core.store.get_message_secret(chat, target))
        .flatten()
    else {
        return;
    };
    let creator_wire = core.wire_sender(&message);
    let creators = identity_candidates(
        core,
        &creator_wire,
        message.sender_id.as_str(),
        message.outgoing,
    );
    let voters = identity_candidates(core, voter_wire, author.id.as_str(), author.from_me);
    let Some(selected) = decrypt_poll_choice(
        &secret,
        target.as_str(),
        enc_payload,
        enc_iv,
        &creators,
        &voters,
        options,
    ) else {
        return;
    };
    let voter_name = if author.from_me {
        Some("You".to_owned())
    } else {
        Some(sender_name(core, &author.id, false, ""))
    };
    let mut kind = message.kind.clone();
    if !kind.apply_poll_vote(PollVote {
        voter_id: UserId::new(author.id.as_str()),
        voter_name,
        selected,
        timestamp: ts,
    }) {
        return;
    }
    if core.checked(core.store.update_message_kind(chat, target, &kind)) == Some(true) {
        core.emit_message(chat, target);
    }
}

#[allow(clippy::too_many_arguments)]
fn stage_event_response(
    core: &Core,
    chat: &ChatId,
    target: &MessageId,
    author: &Author,
    responder_wire: &str,
    enc_payload: &[u8],
    enc_iv: &[u8],
    ts: i64,
) {
    stage_pending_mutation(
        core,
        chat,
        target,
        author,
        ts,
        PendingMutationKind::EventResponse {
            enc_payload: enc_payload.to_vec(),
            enc_iv: enc_iv.to_vec(),
            responder_wire: responder_wire.to_owned(),
        },
    );
}

fn decrypt_event(
    secret: &[u8],
    target: &str,
    enc_payload: &[u8],
    enc_iv: &[u8],
    creators: &[String],
    responders: &[String],
) -> Option<wa::message::EventResponseMessage> {
    for creator in creators {
        for responder in responders {
            if let Ok(response) = decrypt_event_response_with_secret(
                enc_payload,
                enc_iv,
                secret,
                target,
                creator,
                responder,
            ) {
                return Some(response);
            }
        }
    }
    None
}

#[allow(clippy::too_many_arguments)]
fn event_response(
    core: &Core,
    chat: &ChatId,
    target: &MessageId,
    author: &Author,
    responder_wire: &str,
    enc_payload: &[u8],
    enc_iv: &[u8],
    ts: i64,
) {
    let Some(message) = core.get_message(chat, target) else {
        stage_event_response(
            core,
            chat,
            target,
            author,
            responder_wire,
            enc_payload,
            enc_iv,
            ts,
        );
        return;
    };
    if message.kind == MessageKind::Unavailable {
        stage_event_response(
            core,
            chat,
            target,
            author,
            responder_wire,
            enc_payload,
            enc_iv,
            ts,
        );
        return;
    }
    if !matches!(message.kind, MessageKind::Event { .. }) {
        return;
    }
    let Some(secret) = core
        .checked(core.store.get_message_secret(chat, target))
        .flatten()
    else {
        return;
    };
    let creator_wire = core.wire_sender(&message);
    let creators = identity_candidates(
        core,
        &creator_wire,
        message.sender_id.as_str(),
        message.outgoing,
    );
    let responders = identity_candidates(core, responder_wire, author.id.as_str(), author.from_me);
    let Some(payload) = decrypt_event(
        &secret,
        target.as_str(),
        enc_payload,
        enc_iv,
        &creators,
        &responders,
    ) else {
        return;
    };
    let Some(status) = payload.response.and_then(|response| match response {
        wa::message::event_response_message::EventResponseType::Going => {
            Some(EventRsvpStatus::Going)
        }
        wa::message::event_response_message::EventResponseType::NotGoing => {
            Some(EventRsvpStatus::NotGoing)
        }
        wa::message::event_response_message::EventResponseType::Maybe => {
            Some(EventRsvpStatus::Maybe)
        }
        _ => None,
    }) else {
        return;
    };
    let timestamp = payload
        .timestamp_ms
        .filter(|ms| *ms > 0)
        .map_or(ts, |ms| ms / 1000);
    let user_name = if author.from_me {
        Some("You".to_owned())
    } else {
        Some(sender_name(core, &author.id, false, ""))
    };
    let mut kind = message.kind.clone();
    if !kind.apply_event_rsvp(EventRsvp {
        user_id: UserId::new(author.id.as_str()),
        user_name,
        status,
        extra_guests: payload.extra_guest_count.unwrap_or(0).max(0) as u32,
        timestamp,
    }) {
        return;
    }
    if core.checked(core.store.update_message_kind(chat, target, &kind)) == Some(true) {
        core.emit_message(chat, target);
    }
}

fn apply_history_metadata(core: &Core, data: &wa::HistorySync) {
    for mapping in &data.phone_number_to_lid_mappings {
        if let (Some(pn), Some(lid)) = (
            mapping.pn_jid.as_deref().and_then(jid::parse),
            mapping.lid_jid.as_deref().and_then(jid::parse),
        ) {
            core.learn(&pn, &lid);
        }
    }
    for entry in &data.pushnames {
        if let (Some(id), Some(name)) = (&entry.id, &entry.pushname) {
            core.update_contact(&core.canonical_str(id), None, Some(name));
        }
    }
}

fn canonical_history_chats(core: &Core, synced: Vec<(ChatId, usize)>) -> Vec<(ChatId, usize)> {
    let mut merged: Vec<(ChatId, usize)> = Vec::new();
    for (chat, added) in synced {
        let chat = core.resolve_merged(&chat);
        if let Some((_, total)) = merged.iter_mut().find(|(existing, _)| *existing == chat) {
            *total = total.saturating_add(added);
        } else {
            merged.push((chat, added));
        }
    }
    merged
}

pub fn history_stream(
    core: &Core,
    compressed: &[u8],
    max_decompressed: u64,
) -> Result<Vec<(ChatId, usize)>, whatsapp_rust::wacore::history_sync::HistorySyncError> {
    let mut stream =
        whatsapp_rust::wacore::history_sync::HistorySyncStream::new(compressed, max_decompressed);
    let mut conversation = wa::Conversation::default();
    let mut synced = Vec::new();
    while stream.next_conversation_into(&mut conversation)? {
        if let Some(entry) = history_conversation(core, &conversation) {
            synced.push(entry);
        }
    }
    let skipped = stream.skipped_conversations();
    if skipped > 0 {
        tracing::warn!(
            skipped,
            "skipped undecodable conversations in a history sync chunk"
        );
    }
    let remainder = stream.remainder()?;
    apply_history_metadata(core, &remainder);
    Ok(canonical_history_chats(core, synced))
}

#[allow(dead_code)]
pub fn history(core: &Core, data: &wa::HistorySync) -> Vec<(ChatId, usize)> {
    apply_history_metadata(core, data);
    let mut synced = Vec::new();
    for conversation in &data.conversations {
        if let Some(entry) = history_conversation(core, conversation) {
            synced.push(entry);
        }
    }
    synced
}

fn history_receipt(status: Option<wa::web_message_info::Status>) -> ReceiptState {
    use wa::web_message_info::Status;
    match status {
        Some(Status::ERROR) => ReceiptState::Failed,
        Some(Status::PENDING) => ReceiptState::Pending,
        Some(Status::DELIVERY_ACK) => ReceiptState::Delivered,
        Some(Status::READ | Status::PLAYED) => ReceiptState::Read,
        _ => ReceiptState::Sent,
    }
}

fn history_conversation(core: &Core, conversation: &wa::Conversation) -> Option<(ChatId, usize)> {
    let address = jid::parse(&conversation.id).filter(jid::is_chat)?;
    let pn = conversation.pn_jid.as_deref().and_then(jid::parse);
    let lid = conversation.lid_jid.as_deref().and_then(jid::parse);
    for alias in [&pn, &lid].into_iter().flatten() {
        core.learn(&address, alias);
    }
    let group = address.is_group();
    let initial_chat = core.resolve_merged(&ChatId::new(core.canonical(&address, pn.as_ref())));

    let mut entries: Vec<&wa::WebMessageInfo> = conversation
        .messages
        .iter()
        .filter_map(|m| m.message.as_option())
        .collect();
    entries.sort_by_key(|m| m.message_timestamp.unwrap_or(0));

    let unread_count = conversation.unread_count.unwrap_or(0) as usize;
    let prepared = prepare_history_entries(core, &initial_chat, group, &entries, unread_count)?;
    let PreparedHistory {
        new: new_items,
        raw,
        wire_senders,
        changes,
        existing_updates,
        secrets,
    } = prepared;
    let (chat, summary, updated_ids, added, new_ids) = {
        let _guard = super::core::lock(&core.writes);
        let chat = core.resolve_merged(&initial_chat);
        if super::core::lock(&core.deleted_chats).contains(&chat) {
            return None;
        }
        let mut new = new_items;
        let added = new.len();
        let new_ids: Vec<MessageId> = new.iter().map(|m| m.id.clone()).collect();
        for msg in &mut new {
            msg.chat_id = chat.clone();
        }
        let updated_ids = core.checked(core.store.commit_history_conversation(
            &chat,
            &existing_updates,
            &new,
            &raw,
            &wire_senders,
        ))?;
        let summary = write_history_summary_locked(core, &chat, group, conversation);
        (chat, summary, updated_ids, added, new_ids)
    };
    if let Some(summary) = summary {
        core.emit_chat(summary);
    }
    for id in updated_ids {
        core.emit_message_and_preview(&chat, &id);
    }
    for (id, secret) in secrets {
        let _ = core.checked(core.store.set_message_secret(&chat, &id, &secret));
    }
    for id in &new_ids {
        apply_pending_mutations(core, &chat, id);
    }
    for (author, change, admin, ts) in changes {
        match change {
            Content::Edit { target, body } => {
                edit(core, &chat, &MessageId::new(target), &author, &body, ts);
            }
            Content::Revoke { target } => {
                revoke(core, &chat, &MessageId::new(target), &author, admin, ts);
            }
            Content::Reaction { target, emoji } => {
                react(core, &chat, &MessageId::new(target), &author, emoji, ts);
            }
            Content::PollVote {
                target,
                enc_payload,
                enc_iv,
            } => {
                poll_vote(
                    core,
                    &chat,
                    &MessageId::new(target),
                    &author,
                    author.id.as_str(),
                    &enc_payload,
                    &enc_iv,
                    ts,
                );
            }
            Content::EventResponse {
                target,
                enc_payload,
                enc_iv,
            } => {
                event_response(
                    core,
                    &chat,
                    &MessageId::new(target),
                    &author,
                    author.id.as_str(),
                    &enc_payload,
                    &enc_iv,
                    ts,
                );
            }
            Content::Pin {
                target,
                pin,
                duration_secs,
            } => {
                pin_changed(core, &chat, &MessageId::new(target), pin, duration_secs);
            }
            Content::Keep { target, keep } => {
                keep_changed(core, &chat, &MessageId::new(target), keep);
            }
            Content::EphemeralSetting { duration_secs } => {
                core.set_chat_ephemeral(&chat, duration_secs);
            }
            Content::Message { .. } | Content::Ignore => {}
        }
    }
    Some((chat, added))
}

struct PreparedHistory {
    new: Vec<MessageItem>,
    raw: Vec<(MessageId, Vec<u8>)>,
    wire_senders: Vec<(MessageId, String)>,
    changes: Vec<(Author, Content, bool, i64)>,
    existing_updates: Vec<HistoryExistingUpdate>,
    secrets: Vec<(MessageId, Vec<u8>)>,
}

fn prepare_history_entries(
    core: &Core,
    chat: &ChatId,
    group: bool,
    entries: &[&wa::WebMessageInfo],
    unread_count: usize,
) -> Option<PreparedHistory> {
    let own = core.own();
    let author_of = |from_me: bool, participant: Option<&str>| -> Author {
        let id = if from_me {
            own.id()
        } else {
            participant
                .filter(|p| !p.is_empty())
                .map_or_else(|| chat.0.clone(), |p| core.canonical_str(p))
        };
        Author { id, from_me }
    };
    let candidate_ids: Vec<MessageId> = {
        let mut seen: HashSet<MessageId> = HashSet::new();
        let mut ids: Vec<MessageId> = Vec::new();
        for entry in entries {
            let Some(id) = entry
                .key
                .as_option()
                .and_then(|key| key.id.as_deref())
                .filter(|id| !id.is_empty())
            else {
                continue;
            };
            let id = MessageId::new(id);
            if seen.insert(id.clone()) {
                ids.push(id);
            }
        }
        ids
    };
    let existing_map = core.checked(core.store.get_messages_by_ids(chat, &candidate_ids))?;

    let mut new: Vec<MessageItem> = Vec::new();
    let mut raw: Vec<(MessageId, Vec<u8>)> = Vec::new();
    let mut wire_senders: Vec<(MessageId, String)> = Vec::new();
    let mut changes: Vec<(Author, Content, bool, i64)> = Vec::new();
    let mut existing_updates: Vec<HistoryExistingUpdate> = Vec::new();
    let mut secrets: Vec<(MessageId, Vec<u8>)> = Vec::new();
    for entry in entries {
        let Some(key) = entry.key.as_option() else {
            continue;
        };
        let Some(id) = key.id.as_deref().filter(|id| !id.is_empty()) else {
            continue;
        };
        let id = MessageId::new(id);
        let from_me = key.from_me.unwrap_or(false);
        let author = author_of(
            from_me,
            key.participant.as_deref().or(entry.participant.as_deref()),
        );
        let wire_participant = key
            .participant
            .as_deref()
            .or(entry.participant.as_deref())
            .and_then(jid::parse)
            .map(|jid| jid.to_non_ad_string());
        let message = entry.message.as_option();
        if let Some(message) = message
            && let Some(secret) = convert::message_secret(message)
        {
            secrets.push((id.clone(), secret));
        }
        let revoked = message.is_none()
            && entry.message_stub_type == Some(wa::web_message_info::StubType::REVOKE);
        let content = match message {
            Some(message) => convert::classify(message),
            None if revoked => Content::Message {
                kind: MessageKind::System(String::new()),
                view_once: false,
            },
            None if entry.message_stub_type == Some(wa::web_message_info::StubType::CIPHERTEXT) => {
                Content::Message {
                    kind: MessageKind::Unavailable,
                    view_once: false,
                }
            }
            None => Content::Ignore,
        };
        match content {
            Content::Message { kind, view_once } => {
                let entry_ts = entry
                    .message_timestamp
                    .and_then(normalize_secs)
                    .unwrap_or(0);
                let mut carried_receipt = None;
                if let Some(existing) = existing_map.get(&id) {
                    if existing.kind != MessageKind::Unavailable && entry.reactions.is_empty() {
                        let timestamp =
                            (entry_ts > 0 && existing.timestamp != entry_ts).then_some(entry_ts);
                        let mark_deleted = revoked && !existing.deleted;
                        let mark_starred = entry.starred == Some(true) && !existing.starred;
                        let receipt = if existing.outgoing {
                            let next = history_receipt(entry.status);
                            (existing.receipt.advance(next) != existing.receipt).then_some(next)
                        } else {
                            None
                        };
                        if timestamp.is_some() || mark_deleted || mark_starred || receipt.is_some()
                        {
                            existing_updates.push(HistoryExistingUpdate {
                                id,
                                timestamp,
                                mark_deleted,
                                mark_starred,
                                receipt,
                            });
                        }
                        continue;
                    }
                    if existing.kind != MessageKind::Unavailable {
                        carried_receipt = Some(existing.receipt);
                    }
                }
                let name = sender_name(
                    core,
                    &author.id,
                    from_me,
                    entry.push_name.as_deref().unwrap_or(""),
                );
                let mut new_item = item(
                    core,
                    chat,
                    id.clone(),
                    (&author.id, &name),
                    from_me,
                    entry_ts,
                    kind,
                    message,
                );
                new_item.view_once = view_once;
                if new_item.ephemeral_expiration == 0 {
                    new_item.ephemeral_expiration = entry.ephemeral_duration.unwrap_or(0);
                }
                new_item.receipt = match carried_receipt {
                    Some(receipt) if from_me => receipt.advance(history_receipt(entry.status)),
                    Some(receipt) => receipt,
                    None if from_me => history_receipt(entry.status),
                    None => ReceiptState::Read,
                };
                new_item.deleted = revoked;
                new_item.starred = entry.starred.unwrap_or(false);
                apply_history_reactions(core, &mut new_item, &entry.reactions, &author_of);
                if group
                    && !from_me
                    && let Some(wire) = wire_participant.as_deref()
                    && wire != author.id.as_str()
                {
                    wire_senders.push((id.clone(), wire.to_owned()));
                }
                if let Some(message) = message {
                    raw.push((id, message.get_base_message().encode_to_vec()));
                }
                new.push(new_item);
            }
            Content::Ignore => {}
            Content::Edit { target, body }
                if target == id.as_str() && !existing_map.contains_key(&id) =>
            {
                let entry_ts = entry
                    .message_timestamp
                    .and_then(normalize_secs)
                    .unwrap_or(0);
                let name = sender_name(
                    core,
                    &author.id,
                    from_me,
                    entry.push_name.as_deref().unwrap_or(""),
                );
                let mut new_item = item(
                    core,
                    chat,
                    id.clone(),
                    (&author.id, &name),
                    from_me,
                    entry_ts,
                    MessageKind::Text(body),
                    message,
                );
                new_item.edited = true;
                new_item.view_once = message.is_some_and(|m| m.is_view_once());
                if new_item.ephemeral_expiration == 0 {
                    new_item.ephemeral_expiration = entry.ephemeral_duration.unwrap_or(0);
                }
                new_item.receipt = if from_me {
                    history_receipt(entry.status)
                } else {
                    ReceiptState::Read
                };
                new_item.starred = entry.starred.unwrap_or(false);
                apply_history_reactions(core, &mut new_item, &entry.reactions, &author_of);
                if group
                    && !from_me
                    && let Some(wire) = wire_participant.as_deref()
                    && wire != author.id.as_str()
                {
                    wire_senders.push((id.clone(), wire.to_owned()));
                }
                if let Some(message) = message {
                    raw.push((id, message.get_base_message().encode_to_vec()));
                }
                new.push(new_item);
            }
            change => {
                let admin = message.is_some_and(|m| {
                    m.get_base_message()
                        .protocol_message
                        .as_option()
                        .and_then(|p| p.key.as_option())
                        .is_some_and(|k| group && k.from_me == Some(false))
                });
                let ts = entry
                    .message_timestamp
                    .and_then(normalize_secs)
                    .unwrap_or(0);
                changes.push((author, change, admin, ts));
            }
        }
    }
    if unread_count > 0 {
        for item in new
            .iter_mut()
            .rev()
            .filter(|m| !m.outgoing)
            .take(unread_count)
        {
            item.receipt = ReceiptState::Delivered;
        }
    }

    Some(PreparedHistory {
        new,
        raw,
        wire_senders,
        changes,
        existing_updates,
        secrets,
    })
}

fn apply_history_reactions(
    core: &Core,
    item: &mut MessageItem,
    reactions: &[wa::Reaction],
    author_of: &impl Fn(bool, Option<&str>) -> Author,
) {
    for reaction in reactions {
        let Some(key) = reaction.key.as_option() else {
            continue;
        };
        let who = author_of(key.from_me.unwrap_or(false), key.participant.as_deref());
        let emoji = reaction.text.clone().unwrap_or_default();
        let sender_id = UserId::new(who.id.as_str());
        item.reactions.retain(|r| r.sender_id != sender_id);
        if !emoji.is_empty() {
            item.reactions.push(Reaction {
                emoji,
                sender_name: Some(sender_name(core, &who.id, who.from_me, "")),
                sender_id,
            });
        }
    }
}

fn normalize_secs(raw: u64) -> Option<i64> {
    if raw == 0 {
        return None;
    }
    let secs = if raw >= 100_000_000_000 {
        raw / 1_000
    } else {
        raw
    };
    let secs = i64::try_from(secs).ok()?;
    let ceiling = now().saturating_add(86_400);
    Some(secs.min(ceiling))
}

fn write_history_summary_locked(
    core: &Core,
    chat: &ChatId,
    group: bool,
    conversation: &wa::Conversation,
) -> Option<ChatSummary> {
    let newest = core
        .checked(core.store.list_messages(chat, None, 1))
        .and_then(|mut page| page.pop());
    let newest = newest.as_ref();
    let timestamp = conversation
        .conversation_timestamp
        .or(conversation.last_msg_timestamp)
        .and_then(normalize_secs)
        .unwrap_or(0);
    let has_state = conversation.pinned.is_some_and(|p| p > 0)
        || conversation.archived == Some(true)
        || conversation.mute_end_time.is_some()
        || conversation.unread_count.is_some_and(|u| u > 0)
        || conversation.marked_as_unread == Some(true)
        || conversation.ephemeral_expiration.is_some_and(|e| e > 0);
    let existing = core.checked(core.store.get_chat(chat))?;
    if existing.is_none() && newest.is_none() && !has_state {
        return None;
    }
    let name = conversation
        .name
        .as_deref()
        .or(conversation.display_name.as_deref())
        .filter(|n| !n.is_empty());
    let has_address_book_name = !group && core.contact(&chat.0).is_some_and(|c| c.name.is_some());
    let mut summary = existing.unwrap_or_else(|| core.blank_chat(chat));
    if let Some(name) = name.filter(|_| !has_address_book_name) {
        summary.title = name.to_owned();
        summary.initials = jid::initials(name);
    }
    if timestamp >= summary.last_message_ts
        && let Some(unread) = conversation.unread_count
    {
        if timestamp > summary.last_message_ts || summary.last_message_ts == 0 {
            summary.unread_count = unread;
        } else {
            summary.unread_count = summary.unread_count.max(unread);
        }
    }
    if conversation.marked_as_unread == Some(true) {
        summary.unread_count = summary.unread_count.max(1);
    }
    if let Some(newest) = newest {
        set_last(&mut summary, newest);
    } else {
        summary.last_message_ts = 0;
    }
    if let Some(pinned) = conversation.pinned {
        summary.pinned = pinned > 0;
    }
    if let Some(archived) = conversation.archived {
        summary.archived = archived;
    }
    if conversation.mute_end_time.is_some() {
        summary.muted_until = convert::history_muted_until(conversation.mute_end_time);
    }
    if let Some(expiration) = conversation.ephemeral_expiration {
        summary.ephemeral_expiration = expiration;
    }
    core.checked(core.store.upsert_chat(&summary))?;
    Some(summary)
}
