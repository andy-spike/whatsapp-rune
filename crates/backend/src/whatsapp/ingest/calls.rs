use super::*;

pub struct IncomingMeta {
    pub caller: UserId,
    pub caller_name: String,
    pub caller_avatar: Option<PathBuf>,
    pub group_jid: Option<ChatId>,
    pub is_video: bool,
    pub is_group: bool,
    pub received_at: i64,
}

pub fn incoming_meta(core: &Core, incoming: &IncomingCall) -> IncomingMeta {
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
            is_video, is_group, ..
        } => (None, *is_video, None, *is_group),
        _ => (None, false, None, false),
    };
    let caller_jid = if incoming.from.is_group() && !incoming.action.call_creator().is_group() {
        incoming.action.call_creator()
    } else {
        &incoming.from
    };
    let caller_alt_for_jid = if !incoming.from.is_group() && caller_jid == &incoming.from {
        caller_alt.as_ref()
    } else {
        None
    };
    let caller = UserId::new(core.canonical(caller_jid, caller_alt_for_jid));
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
    let notify_or_username = incoming
        .notify
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
        .or_else(|| {
            incoming
                .caller_username
                .as_deref()
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(|value| {
                    if value.starts_with('@') {
                        value.to_owned()
                    } else {
                        format!("@{value}")
                    }
                })
        });
    let caller_name = incoming_caller_name(core, &caller, notify_or_username.as_deref());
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

pub fn is_raw_lid_text(jid: &str, text: &str) -> bool {
    if !jid.ends_with("@lid") {
        return false;
    }
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return true;
    }
    let local = jid
        .strip_suffix("@lid")
        .unwrap_or(jid)
        .split(':')
        .next()
        .unwrap_or("");
    trimmed == local || trimmed.bytes().all(|byte| byte.is_ascii_digit())
}

pub fn incoming_caller_name(core: &Core, caller: &UserId, notify: Option<&str>) -> String {
    let canonical = core.canonical_str(caller.as_str());
    let raw_lid =
        |text: &str| is_raw_lid_text(&canonical, text) || is_raw_lid_text(caller.as_str(), text);
    let contact = core.contact(&canonical).or_else(|| {
        (canonical != caller.as_str())
            .then(|| core.contact(caller.as_str()))
            .flatten()
    });
    if let Some(contact) = contact {
        if let Some(name) = contact
            .name
            .as_deref()
            .map(str::trim)
            .filter(|name| !name.is_empty() && !raw_lid(name))
        {
            return name.to_owned();
        }
        if let Some(push_name) = contact
            .push_name
            .as_deref()
            .map(str::trim)
            .filter(|name| !name.is_empty() && !raw_lid(name))
        {
            return push_name.to_owned();
        }
    }
    if let Some(name) = notify
        .map(str::trim)
        .filter(|name| !name.is_empty() && !raw_lid(name))
    {
        return name.to_owned();
    }
    let chat = core
        .get_chat(&ChatId::new(&canonical))
        .or_else(|| {
            (canonical != caller.as_str())
                .then(|| core.get_chat(&ChatId::new(caller.as_str())))
                .flatten()
        });
    if let Some(chat) = chat {
        let title = chat.title.trim();
        if !title.is_empty() && !raw_lid(title) {
            return title.to_owned();
        }
    }
    if let Some(phone) = jid::phone_of(&canonical) {
        return format!("+{phone}");
    }
    "Unknown caller".to_owned()
}

pub fn caller_avatar_path(core: &Core, caller: &UserId) -> Option<PathBuf> {
    core.contact(caller.as_str())
        .and_then(|contact| contact.avatar_path)
        .or_else(|| {
            core.get_chat(&ChatId::new(caller.as_str()))
                .and_then(|chat| chat.avatar_path)
        })
}

pub fn record_avatar_path(core: &Core, record: &CallRecord) -> Option<PathBuf> {
    let chat_id = record.chat_target();
    core.get_chat(&chat_id)
        .and_then(|chat| chat.avatar_path)
        .or_else(|| {
            core.contact(record.peer_id.as_str())
                .and_then(|contact| contact.avatar_path)
        })
}

pub fn is_own_user(core: &Core, user: &str) -> bool {
    let own = core.own();
    if own.is(user) {
        return true;
    }
    let canonical = core.canonical_str(user);
    own.is(&canonical)
}

pub fn normalize_call_secs(value: i64) -> i64 {
    if value >= 100_000_000_000 {
        value / 1000
    } else {
        value
    }
}

pub fn call_display_name(
    core: &Core,
    is_group: bool,
    chat_id: Option<&ChatId>,
    peer_id: &UserId,
) -> String {
    if is_group {
        if let Some(chat_id) = chat_id {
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
        return "Group call".to_owned();
    }
    incoming_caller_name(core, peer_id, None)
}

pub fn call_participants(core: &Core, record: &wa::CallLogRecord) -> Vec<UserId> {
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

pub fn call_outcome(record: &wa::CallLogRecord) -> CallOutcome {
    use whatsapp_rust::prelude::wa::call_log_record::CallResult as ProtoResult;
    let result = record.call_result;
    if result == Some(ProtoResult::CONNECTED) {
        CallOutcome::Connected
    } else if result == Some(ProtoResult::ACCEPTEDELSEWHERE) {
        CallOutcome::AcceptedElsewhere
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

pub fn call_record_from_proto(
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

pub fn stored_call_log(core: &Core, call_id: &str) -> Option<CallRecord> {
    core.checked(core.store.get_call_log(call_id)).flatten()
}

pub fn live_call_record(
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

pub fn call_notification_body(is_group: bool, is_video: bool, missed: bool) -> String {
    let kind = if is_video { "video" } else { "voice" };
    match (missed, is_group) {
        (true, true) => format!("Missed group {kind} call"),
        (true, false) => format!("Missed {kind} call"),
        (false, true) => format!("Incoming group {kind} call"),
        (false, false) => format!("Incoming {kind} call"),
    }
}

fn is_placeholder_call_name(name: &str) -> bool {
    let trimmed = name.trim();
    trimmed.is_empty()
        || trimmed.eq_ignore_ascii_case("unknown")
        || trimmed.eq_ignore_ascii_case("unknown caller")
        || trimmed.eq_ignore_ascii_case("group call")
}

pub fn refresh_call_record(core: &Core, record: &mut CallRecord) {
    let peer_name = call_display_name(
        core,
        record.is_group,
        record.chat_id.as_ref(),
        &record.peer_id,
    );
    if !peer_name.trim().is_empty()
        && (!is_placeholder_call_name(&peer_name) || is_placeholder_call_name(&record.peer_name))
    {
        record.peer_name = peer_name;
    }
    if record.participants.is_empty() && !record.peer_id.as_str().is_empty() {
        record.participants.push(record.peer_id.clone());
    }
}

pub fn sync_call_to_chat_message(core: &Core, record: &CallRecord, allow_create_chat: bool) {
    if record.outcome == CallOutcome::Ongoing || record.call_id.trim().is_empty() {
        return;
    }
    let chat = core.resolve_merged(&record.chat_target());
    if chat.as_str().is_empty() || !jid::parse(chat.as_str()).is_some_and(|parsed| jid::is_chat(&parsed))
    {
        return;
    }
    if !allow_create_chat && core.get_chat(&chat).is_none() {
        return;
    }
    let id = MessageId::new(format!("call:{}", record.call_id));
    if core.checked(core.store.has_deleted_message_tombstone(&chat, &id)) == Some(true) {
        return;
    }
    if record.started_at > 0
        && let Some((cleared_before, deleted_at)) = core
            .checked(core.store.get_chat_history_cutoff(&chat))
            .flatten()
    {
        let cutoff = cleared_before.max(deleted_at);
        if cutoff > 0 && record.started_at <= cutoff {
            return;
        }
    }
    let outgoing = record.direction == CallDirection::Outgoing;
    let mut outcome = record.outcome;
    let incoming_duration = record.duration_secs.filter(|&duration| duration > 0);
    let mut duration_secs = incoming_duration;
    if let Some(existing) = core.get_message(&chat, &id) {
        if let MessageKind::Call {
            outcome: existing_outcome,
            duration_secs: existing_duration,
            ..
        } = existing.kind
        {
            if existing_outcome == CallOutcome::AcceptedElsewhere
                && outcome == CallOutcome::Connected
            {
                outcome = CallOutcome::AcceptedElsewhere;
            }
            if existing_outcome == CallOutcome::RejectedElsewhere
                && outcome == CallOutcome::Declined
            {
                outcome = CallOutcome::RejectedElsewhere;
            }
            duration_secs = incoming_duration.or(existing_duration);
        }
    } else if core.checked(core.store.has_nearby_call_message(
        &chat,
        record.started_at,
        record.is_video,
        outgoing,
    )) == Some(true)
    {
        return;
    }
    let item = MessageItem {
        id,
        chat_id: chat,
        sender_id: if outgoing {
            UserId::new(core.own().id())
        } else {
            record.peer_id.clone()
        },
        sender_name: if outgoing {
            "You".to_owned()
        } else {
            record.peer_name.clone()
        },
        outgoing,
        timestamp: record.started_at,
        seq: 0,
        kind: MessageKind::Call {
            call_id: Some(record.call_id.clone()),
            is_video: record.is_video,
            is_group: record.is_group,
            outcome,
            duration_secs,
        },
        reply_to: None,
        reactions: Vec::new(),
        receipt: if outgoing {
            ReceiptState::Sent
        } else {
            ReceiptState::Read
        },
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
    let _ = core.insert_message_with_chat(item, None, false, |summary, saved| {
        if saved.timestamp >= summary.last_message_ts {
            set_last(summary, saved);
        }
    });
}

pub fn call_log_sync(core: &Core, update: &CallLogSync) -> Vec<Signal> {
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
        sync_call_to_chat_message(core, &record, true);
    }
    super::actions::load_call_logs(core);
    Vec::new()
}

pub fn call_log_history(core: &Core, history: &CallLogHistory) -> Vec<Signal> {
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
    let fallback_ts = history.timestamp.map(|ts| ts.as_secs()).unwrap_or_else(now);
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
        sync_call_to_chat_message(core, &record, false);
    }
    super::actions::load_call_logs(core);
    Vec::new()
}
