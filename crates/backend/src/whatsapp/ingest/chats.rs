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
                summary.unread_count = summary.unread_count.min(remaining);
            }
            true
        });
    }
}

pub fn remove_chat(core: &Core, chat: &ChatId, at: i64, keep_row: bool, delete_starred: bool) {
    let guard = super::core::lock(&core.writes);
    let chat = core.resolve_merged(chat);
    let chat = &chat;
    let Some(mut summary) = core.get_chat(chat) else {
        return;
    };
    if core
        .checked(core.store.clear_messages_before(chat, at, delete_starred))
        .is_none()
    {
        return;
    }
    let Some(remaining_page) = core.checked(core.store.list_messages(chat, None, 51)) else {
        return;
    };
    if !keep_row && remaining_page.is_empty() {
        let deleted = core.delete_chat_locked(chat);
        drop(guard);
        if deleted {
            core.emit(BackendEvent::ChatRemoved(chat.clone()));
        }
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
    if core.checked(core.store.upsert_group(&group)).is_some() {
        core.emit(BackendEvent::GroupInfoLoaded(group));
    }
    None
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
