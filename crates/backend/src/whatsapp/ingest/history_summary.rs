use super::*;
use std::collections::HashMap;

pub fn is_initial_bootstrap_sync(sync_type: Option<wa::history_sync::HistorySyncType>) -> bool {
    matches!(
        sync_type,
        Some(
            wa::history_sync::HistorySyncType::INITIAL_BOOTSTRAP
                | wa::history_sync::HistorySyncType::INITIAL_STATUS_V3
        ) | None
    )
}

pub fn apply_history_metadata(core: &Core, data: &wa::HistorySync) {
    let mut seen_pairs: HashSet<(String, String)> = HashSet::new();
    let mut pairs: Vec<(Jid, Jid)> = Vec::new();
    for mapping in &data.phone_number_to_lid_mappings {
        if let (Some(pn), Some(lid)) = (
            mapping.pn_jid.as_deref().and_then(jid::parse),
            mapping.lid_jid.as_deref().and_then(jid::parse),
        ) && seen_pairs.insert((pn.to_non_ad_string(), lid.to_non_ad_string()))
            && !core.knows_mapping(&pn, &lid)
        {
            pairs.push((pn, lid));
        }
    }
    core.learn_batch(&pairs);
    let mut pushnames: HashMap<String, String> = HashMap::new();
    for entry in &data.pushnames {
        if let (Some(id), Some(name)) = (&entry.id, &entry.pushname)
            && !name.is_empty()
        {
            pushnames.insert(core.canonical_str(id), name.clone());
        }
    }
    core.update_pushnames_batch(pushnames.into_iter().collect());
}

pub fn canonical_history_chats(core: &Core, synced: Vec<(ChatId, usize)>) -> Vec<(ChatId, usize)> {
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

pub fn history_existing_timestamp(existing: &MessageItem, entry_ts: i64) -> Option<i64> {
    if entry_ts <= 0 || existing.timestamp == entry_ts {
        return None;
    }
    match existing.kind {
        MessageKind::Unavailable => {
            let corrected = placeholder_timestamp(existing.timestamp, entry_ts);
            (corrected != existing.timestamp).then_some(corrected)
        }
        _ if existing.outgoing || existing.timestamp <= 0 || entry_ts < existing.timestamp => {
            Some(entry_ts)
        }
        _ => None,
    }
}

pub fn history_effective_timestamp(existing: Option<&MessageItem>, entry_ts: i64) -> i64 {
    let Some(existing) = existing else {
        return entry_ts;
    };
    if entry_ts <= 0 {
        return existing.timestamp;
    }
    match existing.kind {
        MessageKind::Unavailable => placeholder_timestamp(existing.timestamp, entry_ts),
        _ if existing.outgoing || existing.timestamp <= 0 => entry_ts,
        _ => entry_ts.min(existing.timestamp),
    }
}

pub fn history_receipt(status: Option<wa::web_message_info::Status>) -> ReceiptState {
    use wa::web_message_info::Status;
    match status {
        Some(Status::ERROR) => ReceiptState::Failed,
        Some(Status::PENDING) => ReceiptState::Pending,
        Some(Status::DELIVERY_ACK) => ReceiptState::Delivered,
        Some(Status::READ | Status::PLAYED) => ReceiptState::Read,
        _ => ReceiptState::Sent,
    }
}

fn resolve_stub_param(core: &Core, raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.contains('@') {
        let canonical = core.canonical_str(trimmed);
        if core.own().is(&canonical) {
            "You".to_owned()
        } else {
            core.name_of(&canonical)
        }
    } else {
        trimmed.to_owned()
    }
}

fn format_stub_names(core: &Core, params: &[String]) -> Option<String> {
    let names: Vec<String> = params
        .iter()
        .map(|raw| resolve_stub_param(core, raw))
        .filter(|name| !name.is_empty())
        .collect();
    (!names.is_empty()).then(|| names.join(", "))
}

pub fn stub_content(core: &Core, entry: &wa::WebMessageInfo) -> Content {
    use wa::web_message_info::StubType;
    let params = &entry.message_stub_parameters;
    let first_raw = params
        .first()
        .map(|raw| raw.trim())
        .filter(|raw| !raw.is_empty());
    let first_lower = first_raw.map(str::to_ascii_lowercase);
    let kind = match entry.message_stub_type {
        Some(StubType::CALL_MISSED_VOICE) => MessageKind::Call {
            call_id: None,
            is_video: false,
            is_group: false,
            outcome: CallOutcome::Missed,
            duration_secs: None,
        },
        Some(StubType::CALL_MISSED_VIDEO) => MessageKind::Call {
            call_id: None,
            is_video: true,
            is_group: false,
            outcome: CallOutcome::Missed,
            duration_secs: None,
        },
        Some(StubType::CALL_MISSED_GROUP_VOICE) => MessageKind::Call {
            call_id: None,
            is_video: false,
            is_group: true,
            outcome: CallOutcome::Missed,
            duration_secs: None,
        },
        Some(StubType::CALL_MISSED_GROUP_VIDEO) => MessageKind::Call {
            call_id: None,
            is_video: true,
            is_group: true,
            outcome: CallOutcome::Missed,
            duration_secs: None,
        },
        Some(StubType::SCHEDULED_CALL_START_MESSAGE) => {
            MessageKind::System("Scheduled call started".to_owned())
        }
        Some(StubType::LINKED_GROUP_CALL_START) => {
            MessageKind::System("Group call started".to_owned())
        }
        Some(StubType::SCHEDULED_CALL_CANCEL) => {
            MessageKind::System("Scheduled call canceled".to_owned())
        }
        Some(StubType::GROUP_CREATE) => MessageKind::System(match first_raw {
            Some(name) => format!("Group \"{name}\" created"),
            None => "Group created".to_owned(),
        }),
        Some(StubType::GROUP_CHANGE_SUBJECT) => MessageKind::System(match first_raw {
            Some(name) => format!("Group name changed to \"{name}\""),
            None => "Group name changed".to_owned(),
        }),
        Some(StubType::GROUP_CHANGE_ICON) => MessageKind::System(
            if first_lower.as_deref() == Some("remove") {
                "Group icon removed"
            } else {
                "Group icon changed"
            }
            .to_owned(),
        ),
        Some(StubType::GROUP_CHANGE_DESCRIPTION) => {
            MessageKind::System("Group description changed".to_owned())
        }
        Some(StubType::GROUP_CHANGE_INVITE_LINK) => {
            MessageKind::System("Group invite link reset".to_owned())
        }
        Some(StubType::GROUP_CHANGE_ANNOUNCE) => MessageKind::System(
            match first_lower.as_deref() {
                Some("on") => "Only admins can send messages",
                Some("off") => "All members can send messages",
                _ => "Group send settings changed",
            }
            .to_owned(),
        ),
        Some(StubType::GROUP_CHANGE_RESTRICT) => MessageKind::System(
            match first_lower.as_deref() {
                Some("on") => "Only admins can edit group info",
                Some("off") => "All members can edit group info",
                _ => "Group info settings changed",
            }
            .to_owned(),
        ),
        Some(StubType::GROUP_MEMBERSHIP_JOIN_APPROVAL_MODE) => MessageKind::System(
            match first_lower.as_deref() {
                Some("on") => "Admin approval for new members turned on",
                Some("off") => "Admin approval for new members turned off",
                _ => "Admin approval for new members changed",
            }
            .to_owned(),
        ),
        Some(StubType::GROUP_PARTICIPANT_ADD) => {
            MessageKind::System(match format_stub_names(core, params) {
                Some(names) => format!("{names} added to the group"),
                None => "Members added to the group".to_owned(),
            })
        }
        Some(StubType::GROUP_PARTICIPANT_REMOVE) => {
            MessageKind::System(match format_stub_names(core, params) {
                Some(names) => format!("{names} removed from the group"),
                None => "Members removed from the group".to_owned(),
            })
        }
        Some(StubType::GROUP_PARTICIPANT_LEAVE) => {
            MessageKind::System(match format_stub_names(core, params) {
                Some(names) => format!("{names} left the group"),
                None => "Left the group".to_owned(),
            })
        }
        Some(StubType::GROUP_PARTICIPANT_PROMOTE) => {
            MessageKind::System(match format_stub_names(core, params) {
                Some(names) => format!("{names} is now an admin"),
                None => "Admin promoted".to_owned(),
            })
        }
        Some(StubType::GROUP_PARTICIPANT_DEMOTE) => {
            MessageKind::System(match format_stub_names(core, params) {
                Some(names) => format!("{names} is no longer an admin"),
                None => "Admin demoted".to_owned(),
            })
        }
        Some(
            StubType::GROUP_PARTICIPANT_INVITE
            | StubType::GROUP_PARTICIPANT_ACCEPT
            | StubType::GROUP_PARTICIPANT_LINKED_GROUP_JOIN
            | StubType::GROUP_PARTICIPANT_ADD_REQUEST_JOIN,
        ) => MessageKind::System(match format_stub_names(core, params) {
            Some(names) => format!("{names} joined the group"),
            None => "Joined the group".to_owned(),
        }),
        Some(StubType::GROUP_PARTICIPANT_CHANGE_NUMBER | StubType::INDIVIDUAL_CHANGE_NUMBER) => {
            MessageKind::System("Phone number changed".to_owned())
        }
        Some(StubType::CHANGE_EPHEMERAL_SETTING) => MessageKind::System(
            match first_lower.as_deref() {
                Some("0" | "off") => "Disappearing messages turned off",
                _ => "Disappearing messages updated",
            }
            .to_owned(),
        ),
        Some(StubType::GROUP_DELETE) => MessageKind::System("Group deleted".to_owned()),
        Some(StubType::COMMUNITY_CREATE) => MessageKind::System("Community created".to_owned()),
        Some(StubType::COMMUNITY_LINK_SUB_GROUP) => {
            MessageKind::System("Group added to community".to_owned())
        }
        Some(StubType::COMMUNITY_UNLINK_SUB_GROUP) => {
            MessageKind::System("Group removed from community".to_owned())
        }
        _ => return Content::Ignore,
    };
    Content::Message {
        kind,
        view_once: false,
    }
}

pub fn build_history_reactions(
    core: &Core,
    reactions: &[wa::Reaction],
    author_of: &impl Fn(bool, Option<&str>) -> Author,
) -> Vec<(Reaction, i64)> {
    let mut out = Vec::new();
    for reaction in reactions {
        let Some(key) = reaction.key.as_option() else {
            continue;
        };
        let who = author_of(key.from_me.unwrap_or(false), key.participant.as_deref());
        let emoji = reaction.text.clone().unwrap_or_default();
        let sender_name =
            (!emoji.is_empty()).then(|| sender_name(core, &who.id, who.from_me, ""));
        let ts = reaction
            .sender_timestamp_ms
            .filter(|&ms| ms > 0)
            .and_then(|ms| normalize_secs(ms as u64))
            .unwrap_or(0);
        out.push((
            Reaction {
                emoji,
                sender_name,
                sender_id: UserId::new(who.id.as_str()),
            },
            ts,
        ));
    }
    out
}

pub fn apply_history_reactions(
    core: &Core,
    item: &mut MessageItem,
    reactions: &[wa::Reaction],
    author_of: &impl Fn(bool, Option<&str>) -> Author,
) {
    let mut built = build_history_reactions(core, reactions, author_of);
    built.sort_by_key(|(_, ts)| *ts);
    for (reaction, _) in built {
        item.reactions.retain(|r| r.sender_id != reaction.sender_id);
        if !reaction.emoji.is_empty() {
            item.reactions.push(reaction);
        }
    }
}

pub const MAX_VALID_SECS: i64 = 4_102_444_800;

pub fn normalize_secs(raw: u64) -> Option<i64> {
    if raw == 0 {
        return None;
    }
    let secs = if raw >= 100_000_000_000 {
        raw / 1_000
    } else {
        raw
    };
    let secs = i64::try_from(secs).ok()?;
    Some(secs.min(MAX_VALID_SECS))
}

pub fn write_history_summary_locked(
    core: &Core,
    chat: &ChatId,
    group: bool,
    conversation: &wa::Conversation,
    is_initial_bootstrap: bool,
    existing: Option<ChatSummary>,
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
        || conversation.ephemeral_expiration.is_some_and(|e| e > 0)
        || conversation.locked == Some(true);
    if existing.is_none() && newest.is_none() && !has_state {
        return None;
    }
    let existing_is_some = existing.is_some();
    let existing_last_ts = existing.as_ref().map_or(0, |c| c.last_message_ts);
    let apply_state = !existing_is_some || (is_initial_bootstrap && existing_last_ts <= timestamp);
    let name = conversation
        .name
        .as_deref()
        .or(conversation.display_name.as_deref())
        .filter(|n| !n.is_empty());
    let has_address_book_name = !group && core.contact(&chat.0).is_some_and(|c| c.name.is_some());
    let deferred_flags = if !existing_is_some {
        core.checked(core.store.get_deferred_chat_flags(chat))
            .flatten()
    } else {
        None
    };
    let mem_deferred = if !existing_is_some {
        core.peek_deferred(chat)
    } else {
        None
    };
    let mut summary = existing.unwrap_or_else(|| core.blank_chat(chat));
    if let Some(name) = name.filter(|_| !has_address_book_name) {
        summary.title = name.to_owned();
        summary.initials = jid::initials(name);
    }
    let mut mark_chat_unread = false;
    if apply_state {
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
            mark_chat_unread = true;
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
        if let Some(locked) = conversation.locked {
            summary.locked = locked;
        }
    } else if existing_is_some && is_initial_bootstrap && existing_last_ts > timestamp {
        if summary.ephemeral_expiration == 0
            && let Some(expiration) = conversation.ephemeral_expiration
            && expiration > 0
        {
            summary.ephemeral_expiration = expiration;
        }
        if let Some(pinned) = conversation.pinned {
            summary.pinned |= pinned > 0;
        }
        if !summary.archived && conversation.archived == Some(true) {
            summary.archived = true;
        }
        if summary.muted_until.is_none() && conversation.mute_end_time.is_some() {
            summary.muted_until = convert::history_muted_until(conversation.mute_end_time);
        }
        if conversation.locked == Some(true) {
            summary.locked = true;
        }
        if conversation.marked_as_unread == Some(true) {
            mark_chat_unread = true;
        }
        let actual_unread = core
            .checked(core.store.count_unread_incoming_after(chat, 0))
            .unwrap_or(summary.unread_count);
        let marked = mark_chat_unread
            || core
                .checked(core.store.is_marked_unread(chat))
                .unwrap_or(false);
        summary.unread_count = if marked {
            actual_unread.max(1)
        } else {
            actual_unread
        };
    }
    if let Some(flags) = deferred_flags {
        if let Some(pinned) = flags.pinned {
            summary.pinned = pinned;
        }
        if let Some(archived) = flags.archived {
            summary.archived = archived;
        }
        if let Some(muted_until) = flags.muted_until {
            summary.muted_until = muted_until;
        }
        if let Some(locked) = flags.locked {
            summary.locked = locked;
        }
        if let Some(favorite) = flags.favorite {
            summary.favorite = favorite;
        }
    }
    if let Some(flags) = mem_deferred {
        flags.apply(&mut summary);
    }
    if let Some(newest) = newest {
        set_last(&mut summary, newest);
    } else if existing_last_ts == 0 {
        summary.last_message_ts = timestamp;
        if timestamp == 0 {
            summary.last_message_preview.clear();
            summary.last_mentions.clear();
            summary.last_sender = None;
            summary.last_media = None;
            summary.last_message_outgoing = false;
            summary.last_receipt = None;
        }
    }
    if !existing_is_some {
        core.checked(core.store.upsert_chat_clearing_deferred(&summary))?;
        core.clear_deferred(chat);
    } else {
        core.checked(core.store.upsert_chat(&summary))?;
    }
    if mark_chat_unread {
        let _ = core.checked(core.store.set_marked_unread(chat, true));
    }
    Some(summary)
}

pub(super) fn history_revoke_targets_other(
    core: &Core,
    author: &Author,
    own: &super::core::Own,
    key: &wa::MessageKey,
) -> bool {
    let participant = key
        .participant
        .as_deref()
        .filter(|p| !p.is_empty())
        .map(|p| core.canonical_str(p));
    if author.from_me {
        key.from_me == Some(false) && participant.as_deref().is_none_or(|p| !own.is(p))
    } else if key.from_me == Some(true) {
        true
    } else {
        participant.is_some_and(|p| p != author.id)
    }
}

pub(super) fn is_group_admin(
    core: &Core,
    group: &crate::domain::GroupInfo,
    author: &Author,
) -> bool {
    let matches_author = |id: &str| {
        let canonical = core.canonical_str(id);
        if author.from_me {
            core.own().is(&canonical)
        } else {
            canonical == author.id
        }
    };
    if group
        .owner
        .as_ref()
        .is_some_and(|owner| matches_author(owner.as_str()))
    {
        return true;
    }
    group
        .participants
        .iter()
        .any(|p| (p.is_admin || p.is_super_admin) && matches_author(p.id.as_str()))
}
