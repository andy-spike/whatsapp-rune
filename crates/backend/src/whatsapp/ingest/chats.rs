use super::*;

pub fn chat_id(core: &Core, jid: &Jid) -> ChatId {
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

pub fn remove_chat(core: &Core, chat: &ChatId, at: i64, keep_row: bool, delete_starred: bool) {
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
        summary.last_mentions.clear();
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
