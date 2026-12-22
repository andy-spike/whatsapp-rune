use super::*;

pub fn is_own_participant(s: &AppUiState, participant: &GroupParticipant) -> bool {
    s.session
        .own_user_id
        .as_ref()
        .is_some_and(|own| own == &participant.id)
        || participant.name.as_deref() == Some("You")
}

pub fn is_group_admin(s: &AppUiState, group: &GroupInfo) -> bool {
    if s.session
        .own_user_id
        .as_ref()
        .is_some_and(|own| group.owner.as_ref() == Some(own))
    {
        return true;
    }
    group
        .participants
        .iter()
        .find(|participant| is_own_participant(s, participant))
        .is_some_and(|participant| {
            participant.is_admin
                || participant.is_super_admin
                || group.owner.as_ref() == Some(&participant.id)
        })
}

pub fn can_edit_group_info(s: &AppUiState, group: &GroupInfo) -> bool {
    !group.locked || is_group_admin(s, group)
}

pub fn can_add_participants(s: &AppUiState, group: &GroupInfo) -> bool {
    group.member_add_mode_all || is_group_admin(s, group)
}

pub fn contact_is_member(contact: &ContactInfo, group: Option<&GroupInfo>) -> bool {
    let Some(group) = group else {
        return false;
    };
    let phone_id = contact
        .phone
        .as_ref()
        .map(|phone| format!("{phone}@s.whatsapp.net"));
    group.participants.iter().any(|participant| {
        participant.id == contact.id || phone_id.as_deref() == Some(participant.id.as_str())
    })
}

pub fn selectable_contacts<'a>(
    contacts: &'a [ContactInfo],
    query: &str,
    group: Option<&GroupInfo>,
    own: Option<&UserId>,
) -> Vec<&'a ContactInfo> {
    filtered_contacts(contacts, query)
        .into_iter()
        .filter(|contact| own != Some(&contact.id) && !contact_is_member(contact, group))
        .collect()
}

pub(super) fn ordered_selected(
    contacts: &[ContactInfo],
    selected: &HashSet<UserId>,
) -> Vec<UserId> {
    let mut users: Vec<UserId> = contacts
        .iter()
        .filter(|contact| selected.contains(&contact.id))
        .map(|contact| contact.id.clone())
        .collect();
    let mut rest: Vec<UserId> = selected
        .iter()
        .filter(|id| !users.contains(id))
        .cloned()
        .collect();
    rest.sort_by(|a, b| a.as_str().cmp(b.as_str()));
    users.extend(rest);
    users
}

pub(super) fn user_display_name(s: &AppUiState, user: &UserId, fallback: Option<&str>) -> String {
    if let Some(name) = fallback.filter(|name| !name.trim().is_empty()) {
        return phone_display(name);
    }
    if let Some(contact) = s.contacts.items.get(user) {
        return phone_display(&contact.display_name());
    }
    let user_part = user.as_str().split('@').next().unwrap_or_default();
    if !user_part.is_empty() && user_part.bytes().all(|b| b.is_ascii_digit()) {
        phone_display(&format!("+{user_part}"))
    } else {
        user.to_string()
    }
}

pub fn apply_participant_action(
    s: &mut AppUiState,
    chat: &ChatId,
    action: GroupParticipantAction,
    users: &[UserId],
) {
    let names: Vec<(UserId, String)> = match action {
        GroupParticipantAction::Add => users
            .iter()
            .map(|user| (user.clone(), user_display_name(s, user, None)))
            .collect(),
        _ => Vec::new(),
    };
    let Some(group) = s.groups.group_info.get_mut(chat) else {
        return;
    };
    match action {
        GroupParticipantAction::Add => {
            for (user, name) in names {
                if !group.participants.iter().any(|p| p.id == user) {
                    group.participants.push(GroupParticipant {
                        id: user,
                        name: Some(name),
                        is_admin: false,
                        is_super_admin: false,
                        wire: None,
                        label: None,
                    });
                }
            }
        }
        GroupParticipantAction::Remove => {
            group.participants.retain(|p| !users.contains(&p.id));
        }
        GroupParticipantAction::Promote => {
            for participant in &mut group.participants {
                if users.contains(&participant.id) {
                    participant.is_admin = true;
                }
            }
        }
        GroupParticipantAction::Demote => {
            for participant in &mut group.participants {
                if users.contains(&participant.id) {
                    participant.is_admin = false;
                    participant.is_super_admin = false;
                }
            }
        }
    }
}

pub(super) fn update_cached_group(
    s: &mut AppUiState,
    chat: &ChatId,
    change: impl FnOnce(&mut GroupInfo),
) {
    if let Some(group) = s.groups.group_info.get_mut(chat) {
        change(group);
    }
}

#[derive(Clone, Copy)]
pub(super) enum SelectionTarget {
    CreateGroup,
    AddParticipants,
}

pub(super) fn toggle_selection_for(s: &mut AppUiState, target: SelectionTarget, user: &UserId) {
    match target {
        SelectionTarget::CreateGroup => {
            if let Some(dialog) = s.groups.create_group_dialog.as_mut()
                && !dialog.selected.remove(user)
            {
                dialog.selected.insert(user.clone());
            }
        }
        SelectionTarget::AddParticipants => {
            if let Some(dialog) = s.groups.add_participants_dialog.as_mut()
                && !dialog.selected.remove(user)
            {
                dialog.selected.insert(user.clone());
            }
        }
    }
}


pub fn own_member_label(s: &AppUiState, chat: &ChatId) -> Option<String> {
    let own = s.session.own_user_id.as_ref()?;
    s.groups
        .group_info
        .get(chat)?
        .participants
        .iter()
        .find(|participant| &participant.id == own || is_own_participant(s, participant))
        .and_then(|participant| participant.label.clone())
        .filter(|label| !label.trim().is_empty())
}
