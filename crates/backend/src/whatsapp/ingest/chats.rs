use super::*;

pub fn chat_id(core: &Core, jid: &Jid) -> ChatId {
    ChatId::new(core.canonical(jid, None))
}

pub fn remove_message(core: &Core, chat: &ChatId, id: &MessageId) {
    let chat = core.resolve_merged(chat);
    let chat = &chat;
    if core.checked(core.store.delete_message(chat, id)) == Some(true) {
        core.emit(BackendEvent::MessageRemoved {
            chat: chat.clone(),
            message_id: id.clone(),
        });
        core.update_chat(chat, |summary| {
            let Some(newest) = core.checked(core.store.list_messages(chat, None, 1)) else {
                return false;
            };
            match newest.last() {
                Some(message) => set_last(summary, message),
                None => {
                    summary.last_message_ts = 0;
                    summary.last_message_preview.clear();
                    summary.last_mentions.clear();
                    summary.last_sender = None;
                    summary.last_media = None;
                    summary.last_message_outgoing = false;
                    summary.last_receipt = None;
                }
            }
            if let Some(remaining) =
                core.checked(core.store.count_unread_incoming_after(chat, 0))
            {
                let marked = core
                    .checked(core.store.is_marked_unread(chat))
                    .unwrap_or(false);
                summary.unread_count = if marked {
                    summary.unread_count.min(remaining).max(1)
                } else {
                    summary.unread_count.min(remaining)
                };
            }
            true
        });
        actions::retry_pending_file_deletes(core);
    }
}

fn record_history_cutoff(core: &Core, chat: &ChatId, at: i64, keep_row: bool) {
    if at <= 0 {
        return;
    }
    if keep_row {
        let _ = core.checked(core.store.set_chat_cleared_before(chat, at));
    } else {
        let _ = core.checked(core.store.set_chat_deleted_at(chat, at));
    }
}

pub(super) type HistoryEntry<'a> = (&'a wa::HistorySyncMsg, &'a wa::WebMessageInfo);
pub(super) type CutoffHistory<'a> = (i64, Option<Vec<HistoryEntry<'a>>>);

pub(super) fn filter_history_entries_by_cutoff<'a>(
    core: &Core,
    chat: &ChatId,
    existing_chat_existed: bool,
    conversation_timestamp: i64,
    entries: &[HistoryEntry<'a>],
) -> Option<CutoffHistory<'a>> {
    let (cleared_before, deleted_at) = core
        .checked(core.store.get_chat_history_cutoff(chat))
        .flatten()
        .unwrap_or((0, 0));
    let history_cutoff = cleared_before.max(deleted_at);
    let entry_ts =
        |info: &wa::WebMessageInfo| info.message_timestamp.and_then(normalize_secs).unwrap_or(0);
    if deleted_at > 0
        && !existing_chat_existed
        && conversation_timestamp <= deleted_at
        && !entries.iter().any(|(_, info)| entry_ts(info) > deleted_at)
    {
        return None;
    }
    let filtered = (history_cutoff > 0).then(|| {
        entries
            .iter()
            .copied()
            .filter(|(_, info)| entry_ts(info) > history_cutoff)
            .collect()
    });
    Some((history_cutoff, filtered))
}

fn emit_redacted_quotes(
    core: &Core,
    redacted_quotes: Vec<(ChatId, MessageId)>,
    deleted_chat: Option<&ChatId>,
) {
    let mut seen = HashSet::new();
    for (q_chat, q_id) in redacted_quotes {
        if deleted_chat.is_some_and(|deleted| deleted == &q_chat) {
            continue;
        }
        if seen.insert((q_chat.clone(), q_id.clone())) {
            core.emit_message(&q_chat, &q_id);
        }
    }
}

pub fn remove_chat(core: &Core, chat: &ChatId, at: i64, keep_row: bool, delete_starred: bool) {
    let guard = super::core::lock(&core.writes);
    let chat = core.resolve_merged(chat);
    let chat = &chat;
    let cutoff_at = if core.has_server_clock() {
        at.min(core.effective_now())
    } else {
        at
    };
    let Some(mut summary) = core.get_chat(chat) else {
        record_history_cutoff(core, chat, cutoff_at, keep_row);
        return;
    };
    let Some((_cleared, mut redacted_quotes)) = core.checked(
        core.store
            .clear_messages_before_collecting_quotes(chat, at, delete_starred),
    ) else {
        return;
    };
    record_history_cutoff(core, chat, cutoff_at, keep_row);
    let Some(remaining_page) = core.checked(core.store.list_messages(chat, None, 51)) else {
        drop(guard);
        emit_redacted_quotes(core, redacted_quotes, None);
        return;
    };
    if !keep_row && remaining_page.is_empty() {
        let Some((deleted, more_redacted)) =
            core.checked(core.store.delete_chat_collecting_quotes(chat))
        else {
            drop(guard);
            emit_redacted_quotes(core, redacted_quotes, None);
            return;
        };
        redacted_quotes.extend(more_redacted);
        let _ = core.delete_chat_locked(chat);
        drop(guard);
        if deleted {
            core.emit(BackendEvent::CommentCountsUpdated {
                chat: chat.clone(),
                counts: Vec::new(),
            });
            core.emit(BackendEvent::ChatRemoved(chat.clone()));
        }
        emit_redacted_quotes(core, redacted_quotes, deleted.then_some(chat));
        actions::retry_pending_file_deletes(core);
        return;
    }
    if let Some(newest) = remaining_page.last() {
        set_last(&mut summary, newest);
    } else {
        summary.last_message_ts = 0;
        summary.last_message_preview.clear();
        summary.last_mentions.clear();
        summary.last_sender = None;
        summary.last_media = None;
        summary.last_message_outgoing = false;
        summary.last_receipt = None;
    }
    if let Some(remaining) = core.checked(core.store.count_unread_incoming_after(chat, 0)) {
        let marked = core
            .checked(core.store.is_marked_unread(chat))
            .unwrap_or(false);
        summary.unread_count = if marked {
            summary.unread_count.min(remaining.max(1))
        } else {
            summary.unread_count.min(remaining)
        };
    }
    let saved = core.checked(core.store.upsert_chat(&summary)).is_some();
    drop(guard);
    if saved {
        core.emit_chat(summary);
    }
    emit_redacted_quotes(core, redacted_quotes, None);
    actions::retry_pending_file_deletes(core);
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

pub fn group_update(core: &Core, update: &GroupUpdate) -> Option<Signal> {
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
        let updated = {
            let _guard = super::core::lock(&core.writes);
            if let Some(mut group) = core.get_group(&chat)
                && group.ephemeral_expiration != *expiration
            {
                group.ephemeral_expiration = *expiration;
                core.checked(core.store.upsert_group(&group))
                    .map(|()| group)
            } else {
                None
            }
        };
        if let Some(group) = updated {
            core.emit(BackendEvent::GroupInfoLoaded(group));
        }
        return None;
    }
    let updated = {
        let _guard = super::core::lock(&core.writes);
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
                            label: None,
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
        core.checked(core.store.upsert_group(&group))
            .map(|()| group)
    };
    if let Some(group) = updated {
        core.emit(BackendEvent::GroupInfoLoaded(group));
    }
    None
}

fn write_private_atomic(dir: &Path, dest: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT_TEMP: AtomicU64 = AtomicU64::new(0);
    std::fs::create_dir_all(dir)?;
    let name = dest
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("file");
    let seq = NEXT_TEMP.fetch_add(1, Ordering::Relaxed);
    let temp = dir.join(format!("{name}.{}.{seq}.part", std::process::id()));
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let mut file = options.open(&temp)?;
    let written = file.write_all(bytes).and_then(|()| file.sync_all());
    drop(file);
    let result = written.and_then(|()| std::fs::rename(&temp, dest));
    if result.is_err() {
        let _ = std::fs::remove_file(&temp);
    }
    result
}

pub fn status_message(core: &Core, inbound: &InboundMessage) {
    let info = &inbound.info;
    let source = &info.source;
    let (ts, _, _) = resolve_inbound_timestamp(inbound);
    let ts = if ts > 0 { ts } else { now() };
    if let Some(alt) = &source.sender_alt {
        core.learn(&source.sender, alt);
    }
    let from_me = source.is_from_me;
    let author = core.canonical(&source.sender, source.sender_alt.as_ref());
    match convert::classify(&inbound.message) {
        Content::Revoke { target } => {
            if core.checked(core.store.delete_status_for_author(
                &MessageId::new(target),
                &UserId::new(author.as_str()),
                from_me,
            )) == Some(true)
            {
                super::actions::load_statuses(core);
            }
            return;
        }
        Content::Reaction { target, emoji } => {
            if from_me {
                return;
            }
            core.update_contact(&author, None, Some(info.push_name.as_str()));
            let status_id = MessageId::new(target);
            let viewer = UserId::new(author);
            if core.checked(core.store.set_status_reaction(&status_id, &viewer, &emoji, ts))
                == Some(true)
            {
                super::actions::emit_status_viewers(core, &status_id);
            }
            return;
        }
        _ => {}
    }
    let Some(mut content) = convert::status_content(&inbound.message) else {
        return;
    };
    let author_name = sender_name(core, &author, from_me, info.push_name.as_str());
    let id = MessageId::new(info.id.as_str());
    let saved = {
        let _guard = super::core::lock(&core.writes);
        let Some(existing) = core.checked(core.store.get_status(&id)) else {
            return;
        };
        if existing.is_some_and(|s| s.author.0 != author || s.outgoing != from_me) {
            return;
        }
        if let Some(thumbnail) = convert::thumbnail(&inbound.message) {
            let path = core
                .status_media_path(&id, "jpg")
                .with_extension("thumb.jpg");
            if write_private_atomic(&core.media_dir, &path, thumbnail).is_ok()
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
            audience: None,
        };
        core.checked(core.store.upsert_status(&item, Some(&raw_bytes)))
            .is_some()
    };
    if saved {
        super::actions::load_statuses(core);
    }
}

pub fn live_location_update(
    core: &Core,
    chat: &ChatId,
    id: &MessageId,
    author: &Author,
    latitude: f64,
    longitude: f64,
    ts: i64,
) {
    if crate::domain::Coordinates::new(latitude, longitude).is_none() {
        return;
    }
    let (chat, updated) = {
        let _guard = super::core::lock(&core.writes);
        let chat = core.resolve_merged(chat);
        let Some(existing) = core.get_message(&chat, id) else { return };
        if !author.wrote(core, &existing) {
            return;
        }
        let mut kind = existing.kind;
        let MessageKind::Location {
            live: true,
            latitude: lat,
            longitude: lng,
            live_ended,
            live_updated_at,
            ..
        } = &mut kind
        else {
            return;
        };
        if live_updated_at.is_some_and(|prev| ts < prev)
            || (*live_ended && (ts <= 0 || live_updated_at.is_some_and(|prev| ts <= prev)))
        {
            return;
        }
        *lat = latitude;
        *lng = longitude;
        *live_ended = false;
        *live_updated_at = Some(ts);
        let updated = core.checked(core.store.update_message_kind(&chat, id, &kind)) == Some(true);
        (chat, updated)
    };
    if updated {
        core.emit_message(&chat, id);
    }
}

#[cfg(test)]
pub fn live_location_ended(core: &Core, chat: &ChatId, id: &MessageId, author: &Author) {
    live_location_ended_at(core, chat, id, author, core.effective_now());
}

pub(super) fn live_location_ended_at(
    core: &Core,
    chat: &ChatId,
    id: &MessageId,
    author: &Author,
    ts: i64,
) {
    let (chat, updated) = {
        let _guard = super::core::lock(&core.writes);
        let chat = core.resolve_merged(chat);
        let Some(existing) = core.get_message(&chat, id) else { return };
        if !author.wrote(core, &existing) {
            return;
        }
        let mut kind = existing.kind;
        let MessageKind::Location {
            live: true,
            live_ended,
            live_updated_at,
            ..
        } = &mut kind
        else {
            return;
        };
        if *live_ended && (ts <= 0 || live_updated_at.is_some_and(|prev| ts <= prev)) {
            return;
        }
        *live_ended = true;
        if ts > 0 {
            *live_updated_at = Some(live_updated_at.unwrap_or(0).max(ts));
        }
        let updated = core.checked(core.store.update_message_kind(&chat, id, &kind)) == Some(true);
        (chat, updated)
    };
    if updated {
        core.emit_message(&chat, id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bridge;
    use crate::domain::{ChatKind, MessageKind};
    use crate::storage::{ChatStore, SqliteChatStore};
    use std::sync::Arc;

    #[test]
    fn remove_message_recomputes_unread_count() {
        let store = Arc::new(SqliteChatStore::open_in_memory().unwrap());
        let (_app, worker) = bridge::channel(None);
        let dir = std::env::temp_dir().join(format!("wr-rm-unread-{}", std::process::id()));
        let core = Core::new(store.clone(), worker.sink(), dir);
        let chat = ChatId::new("15550001111@s.whatsapp.net");
        store
            .upsert_chat(&ChatSummary {
                id: chat.clone(),
                kind: ChatKind::Direct,
                title: "Ana".into(),
                avatar_path: None,
                initials: "A".into(),
                last_message_preview: "two".into(),
                last_mentions: Vec::new(),
                last_sender: None,
                last_media: None,
                last_message_ts: 200,
                last_message_outgoing: false,
                last_receipt: None,
                unread_count: 2,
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
                notify_for: Default::default(),
                pinned_messages: Vec::new(),
            })
            .unwrap();
        let make = |id: &str, timestamp: i64| MessageItem {
            id: MessageId::new(id),
            chat_id: chat.clone(),
            sender_id: UserId::new("15550001111@s.whatsapp.net"),
            sender_name: "Ana".into(),
            outgoing: false,
            timestamp,
            seq: 0,
            kind: MessageKind::Text(id.into()),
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
            ephemeral_start: 0,
            link_preview: None,
            label_ids: Vec::new(),
        };
        store.upsert_message(&make("ONE", 100)).unwrap();
        store.upsert_message(&make("TWO", 200)).unwrap();
        remove_message(&core, &chat, &MessageId::new("TWO"));
        let after_one = store.get_chat(&chat).unwrap().unwrap();
        assert_eq!(after_one.unread_count, 1);
        assert_eq!(after_one.last_message_preview, "ONE");
        remove_message(&core, &chat, &MessageId::new("ONE"));
        let after_all = store.get_chat(&chat).unwrap().unwrap();
        assert_eq!(after_all.unread_count, 0);
        assert_eq!(after_all.last_message_preview, "");
    }
}
