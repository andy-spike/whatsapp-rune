use super::*;

pub fn group_info_from_metadata(
    core: &Core,
    chat: &ChatId,
    meta: &whatsapp_rust::GroupMetadata,
) -> GroupInfo {
    let own = core.own();
    let participants = meta
        .participants
        .iter()
        .map(|p| {
            if let Some(pn) = &p.phone_number {
                core.learn(&p.jid, pn);
            }
            if let Some(lid) = &p.lid {
                core.learn(&p.jid, lid);
            }
            let id = core.canonical(&p.jid, p.phone_number.as_ref());
            GroupParticipant {
                name: Some(if own.is(&id) {
                    "You".to_owned()
                } else {
                    core.name_of(&id)
                }),
                id: UserId::new(id),
                is_admin: p.is_admin(),
                is_super_admin: p.is_super_admin(),
                wire: Some(p.jid.to_non_ad_string()),
                label: p
                    .details
                    .as_ref()
                    .and_then(|details| details.participant_label.as_ref())
                    .map(|label| label.to_string())
                    .filter(|label| !label.trim().is_empty()),
            }
        })
        .collect();
    let cached = core.get_group(chat);
    GroupInfo {
        id: chat.clone(),
        subject: meta.subject.clone().unwrap_or_default(),
        description: meta.description.clone(),
        owner: meta
            .creator
            .as_ref()
            .map(|c| UserId::new(core.canonical(c, meta.creator_pn.as_ref()))),
        created_at: meta.creation_time.map(|t| t as i64),
        participants,
        admins_only: meta.is_announcement,
        ephemeral_expiration: meta
            .ephemeral
            .as_ref()
            .and_then(|ephemeral| ephemeral.expiration)
            .unwrap_or(0),
        locked: meta.is_locked,
        membership_approval: meta.membership_approval,
        member_add_mode_all: matches!(meta.member_add_mode, Some(MemberAddMode::AllMemberAdd)),
        invite_link: cached
            .as_ref()
            .and_then(|group| group.invite_link.clone()),
        is_community: meta.is_parent_group,
        is_announcement_group: meta.is_default_sub_group,
        linked_parent_id: meta
            .parent_group_jid
            .as_ref()
            .map(|parent| ChatId::new(core.canonical(parent, None))),
        member_link_mode_all: matches!(meta.member_link_mode, Some(MemberLinkMode::AllMemberLink)),
        member_share_history_all: matches!(
            meta.member_share_history_mode,
            Some(MemberShareHistoryMode::AllMemberShare)
        ),
        allow_admin_reports: meta.allow_admin_reports,
        limit_sharing: meta.is_limit_sharing_enabled,
        has_group_history: meta.has_group_history,
        participant_label_enabled: meta.participant_label_enabled,
        join_request_pending: cached.is_some_and(|group| group.join_request_pending),
    }
}

pub fn update_group_cache(core: &Core, chat: &ChatId, change: impl FnOnce(&mut GroupInfo)) -> bool {
    let guard = lock(&core.writes);
    let Some(mut group) = core.get_group(chat) else {
        return false;
    };
    change(&mut group);
    let saved = core.checked(core.store.upsert_group(&group)).is_some();
    drop(guard);
    if saved {
        core.emit(BackendEvent::GroupInfoLoaded(group));
        true
    } else {
        false
    }
}

pub fn participant_jids(users: &[UserId]) -> Result<Vec<Jid>, String> {
    let mut jids = Vec::with_capacity(users.len());
    for user in users {
        let parsed = jid::parse(user.as_str())
            .ok_or_else(|| format!("Invalid participant address: {}", user.as_str()))?;
        jids.push(parsed);
    }
    Ok(jids)
}

pub fn participant_errors(responses: &[whatsapp_rust::ParticipantChangeResponse]) -> Vec<String> {
    responses
        .iter()
        .filter_map(|response| {
            response
                .error
                .as_ref()
                .map(|error| format!("{} ({error})", response.jid))
        })
        .collect()
}

pub fn valid_invite_code(code: &str) -> Option<String> {
    let code = code.trim();
    (!code.is_empty() && code.chars().all(|c| c.is_ascii_alphanumeric())).then(|| code.to_owned())
}

pub fn invite_code_from_query(input: &str) -> Option<String> {
    let query = input.split('?').nth(1)?;
    for pair in query.split('&') {
        if let Some(value) = pair.strip_prefix("code=") {
            let value = value.split('#').next().unwrap_or(value);
            if let Some(code) = valid_invite_code(value.trim_end_matches('/')) {
                return Some(code);
            }
        }
    }
    None
}

pub fn parse_group_invite_code(input: &str) -> Option<String> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Some(code) = invite_code_from_query(trimmed) {
        return Some(code);
    }
    let lower = trimmed.to_ascii_lowercase();
    const HOST_PREFIXES: [&str; 6] = [
        "https://chat.whatsapp.com/",
        "http://chat.whatsapp.com/",
        "https://www.chat.whatsapp.com/",
        "http://www.chat.whatsapp.com/",
        "chat.whatsapp.com/",
        "www.chat.whatsapp.com/",
    ];
    let path = HOST_PREFIXES
        .iter()
        .find_map(|prefix| lower.starts_with(prefix).then(|| &trimmed[prefix.len()..]));
    if let Some(path) = path {
        let path = if path
            .get(..7)
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case("invite/"))
        {
            &path[7..]
        } else {
            path
        };
        let code = path
            .split(['?', '#'])
            .next()
            .unwrap_or(path)
            .trim_end_matches('/');
        return valid_invite_code(code);
    }
    if trimmed.contains("://") || trimmed.contains('?') || trimmed.contains('#') {
        return None;
    }
    if trimmed.contains('/') {
        let stripped = trimmed.trim_end_matches('/');
        if stripped.contains('/') {
            return None;
        }
        return valid_invite_code(stripped);
    }
    valid_invite_code(trimmed)
}

pub async fn group_info(core: Arc<Core>, client: Option<Arc<Client>>, chat: ChatId) {
    if let Some(cached) = core.get_group(&chat) {
        core.emit(BackendEvent::GroupInfoLoaded(cached));
    }
    let Some(client) = client else {
        return;
    };
    let Ok(address) = jid_of(chat.as_str()) else {
        return;
    };
    let meta =
        match tokio::time::timeout(GROUP_INFO_TIMEOUT, client.groups().fetch_metadata(&address))
            .await
        {
            Ok(Ok(meta)) => meta,
            Ok(Err(error)) => {
                let redacted = crate::diagnostics::redact(&error.to_string());
                tracing::warn!(error = %redacted, "could not load group info");
                return core.error(
                    Some(chat),
                    errors::friendly_action_error(
                        "Couldn't load group info. Try again.",
                        &error.to_string(),
                    ),
                );
            }
            Err(_) => {
                tracing::warn!("loading group info timed out");
                return core.error(
                    Some(chat),
                    errors::friendly_action_error(
                        "Couldn't load group info. Try again.",
                        "timed out",
                    ),
                );
            }
        };
    let mut group = group_info_from_metadata(&core, &chat, &meta);
    {
        let _guard = lock(&core.writes);
        let cached = core.get_group(&chat);
        group.invite_link = cached.as_ref().and_then(|g| g.invite_link.clone());
        group.join_request_pending = cached.is_some_and(|g| g.join_request_pending);
        core.checked(core.store.upsert_group(&group));
    }
    core.rename_chat(&chat, &group.subject);
    core.set_chat_ephemeral(&chat, group.ephemeral_expiration);
    core.emit(BackendEvent::GroupInfoLoaded(group));
    core.evaluate_group_reads(&chat);
}

pub async fn create_group(
    core: Arc<Core>,
    client: Option<Arc<Client>>,
    subject: String,
    participants: Vec<UserId>,
    avatar_path: Option<PathBuf>,
) {
    let subject = subject.trim().to_owned();
    if subject.is_empty() {
        core.error(None, "Enter a group name");
        return;
    }
    let subject = match GroupSubject::new(subject) {
        Ok(subject) => subject.into_string(),
        Err(error) => {
            let redacted = crate::diagnostics::redact(&error.to_string());
            tracing::warn!(error = %redacted, "invalid group subject");
            core.error(
                None,
                errors::friendly_action_error(
                    "Couldn't create the group. Try again.",
                    &error.to_string(),
                ),
            );
            return;
        }
    };
    let Some(client) = client else {
        core.error(
            None,
            errors::friendly_action_error("Couldn't create the group. Try again.", NOT_CONNECTED),
        );
        return;
    };
    let mut options = GroupCreateOptions::new(subject);
    let mut invalid = None;
    for user in &participants {
        let Ok(parsed) = jid_of(user.as_str()) else {
            invalid = Some(user.as_str().to_owned());
            break;
        };
        let mut participant = GroupParticipantOptions::new(parsed.clone());
        if parsed.is_lid()
            && let Some(phone) = core
                .swap_user(user.as_str())
                .and_then(|value| jid::parse(&value))
        {
            participant = participant.with_phone_number(phone);
        }
        options.participants.push(participant);
    }
    if let Some(address) = invalid {
        core.error(None, format!("Invalid participant address: {address}"));
        return;
    }
    let result = match client.groups().create_group(options).await {
        Ok(result) => result,
        Err(error) => {
            let redacted = crate::diagnostics::redact(&error.to_string());
            tracing::warn!(error = %redacted, "could not create group");
            core.error(
                None,
                errors::friendly_action_error(
                    "Couldn't create the group. Try again.",
                    &error.to_string(),
                ),
            );
            return;
        }
    };
    let meta = result.metadata;
    let group_jid = meta.id.clone();
    let chat = ChatId::new(group_jid.to_non_ad_string());
    let group = group_info_from_metadata(&core, &chat, &meta);
    core.checked(core.store.upsert_group(&group));
    if core.lacks_chat(&chat) {
        core.add_joined_group(&chat, Some(group.subject.clone()), now());
    } else {
        core.rename_chat(&chat, &group.subject);
    }
    core.emit(BackendEvent::ChatStarted(chat.clone()));
    core.emit(BackendEvent::GroupInfoLoaded(group));
    if let Some(path) = avatar_path {
        match encode_group_avatar(&path) {
            Some(bytes) => match client.groups().set_profile_picture(group_jid, bytes).await {
                Ok(_) => {
                    fetch_avatar(core.clone(), client.clone(), chat, false).await;
                }
                Err(error) => {
                    let redacted = crate::diagnostics::redact(&error.to_string());
                    tracing::warn!(error = %redacted, "could not set group photo");
                    core.error(
                        Some(chat),
                        errors::friendly_action_error(
                            "Couldn't set the group photo. Try again.",
                            &error.to_string(),
                        ),
                    );
                }
            },
            None => core.error(Some(chat), "Could not read that photo"),
        }
    }
}

pub async fn set_subject(
    core: Arc<Core>,
    client: Option<Arc<Client>>,
    chat: ChatId,
    subject: String,
) {
    let subject = subject.trim().to_owned();
    if subject.is_empty() {
        core.error(Some(chat), "Group name cannot be empty");
        return;
    }
    let subject = match GroupSubject::new(subject) {
        Ok(subject) => subject,
        Err(error) => {
            let redacted = crate::diagnostics::redact(&error.to_string());
            tracing::warn!(error = %redacted, "invalid group subject");
            core.error(
                Some(chat),
                errors::friendly_action_error(
                    "Couldn't change the group name. Try again.",
                    &error.to_string(),
                ),
            );
            return;
        }
    };
    let text = subject.as_str().to_owned();
    let previous_subject = core.get_group(&chat).map(|group| group.subject);
    let previous_title = core.get_chat(&chat).map(|summary| summary.title);
    let updated = update_group_cache(&core, &chat, |group| group.subject = text.clone());
    if updated {
        core.rename_chat(&chat, &text);
    }
    let rollback = |core: &Core| {
        if updated
            && let Some(prev) = &previous_subject
            && update_group_cache(core, &chat, |group| group.subject = prev.clone())
        {
            let title = if prev.is_empty() {
                previous_title.as_deref().unwrap_or("")
            } else {
                prev.as_str()
            };
            core.rename_chat(&chat, title);
        }
    };
    let Some(client) = client else {
        rollback(&core);
        offline(&core, &chat, "change the group name");
        return;
    };
    let address = match jid_of(chat.as_str()) {
        Ok(address) => address,
        Err(error) => {
            rollback(&core);
            core.error(Some(chat), error);
            return;
        }
    };
    if let Err(error) = client.groups().set_subject(address, subject).await {
        rollback(&core);
        let redacted = crate::diagnostics::redact(&error.to_string());
        tracing::warn!(error = %redacted, "could not change group name");
        core.error(
            Some(chat),
            errors::friendly_action_error(
                "Couldn't change the group name. Try again.",
                &error.to_string(),
            ),
        );
    }
}

pub async fn set_description(
    core: Arc<Core>,
    client: Option<Arc<Client>>,
    chat: ChatId,
    description: Option<String>,
) {
    let cleaned = trimmed_opt(description);
    let description = match cleaned
        .as_deref()
        .map(|text| GroupDescription::new(text.to_owned()))
        .transpose()
    {
        Ok(description) => description,
        Err(error) => {
            let redacted = crate::diagnostics::redact(&error.to_string());
            tracing::warn!(error = %redacted, "invalid group description");
            core.error(
                Some(chat),
                errors::friendly_action_error(
                    "Couldn't change the group description. Try again.",
                    &error.to_string(),
                ),
            );
            return;
        }
    };
    let previous_description = core.get_group(&chat).map(|group| group.description);
    let updated = update_group_cache(&core, &chat, |group| group.description = cleaned);
    let rollback = |core: &Core| {
        if updated && let Some(prev) = &previous_description {
            update_group_cache(core, &chat, |group| group.description = prev.clone());
        }
    };
    let Some(client) = client else {
        rollback(&core);
        offline(&core, &chat, "change the group description");
        return;
    };
    let address = match jid_of(chat.as_str()) {
        Ok(address) => address,
        Err(error) => {
            rollback(&core);
            core.error(Some(chat), error);
            return;
        }
    };
    if let Err(error) = client
        .groups()
        .set_description(address, description, PreviousDescription::Resolve)
        .await
    {
        rollback(&core);
        let redacted = crate::diagnostics::redact(&error.to_string());
        tracing::warn!(error = %redacted, "could not change group description");
        let message = if matches!(&error, GroupError::DescriptionConflict) {
            "The group description changed on another device. Try again.".to_owned()
        } else {
            errors::friendly_action_error(
                "Couldn't change the group description. Try again.",
                &error.to_string(),
            )
        };
        core.error(Some(chat), message);
    }
}

pub async fn set_group_avatar(
    core: Arc<Core>,
    client: Option<Arc<Client>>,
    chat: ChatId,
    path: Option<PathBuf>,
) {
    let Some(client) = client else {
        offline(&core, &chat, "change the group photo");
        return;
    };
    let address = match jid_of(chat.as_str()) {
        Ok(address) => address,
        Err(error) => {
            core.error(Some(chat), error);
            return;
        }
    };
    match path {
        Some(path) => {
            let Some(bytes) = encode_group_avatar(&path) else {
                core.error(Some(chat), "Could not read that photo");
                return;
            };
            match client.groups().set_profile_picture(address, bytes).await {
                Ok(_) => {
                    core.emit(BackendEvent::Toast {
                        message: "Group photo updated".to_owned(),
                        is_error: false,
                    });
                    fetch_avatar(core.clone(), client.clone(), chat.clone(), false).await;
                }
                Err(error) => {
                    let redacted = crate::diagnostics::redact(&error.to_string());
                    tracing::warn!(error = %redacted, "could not change group photo");
                    core.error(
                        Some(chat),
                        errors::friendly_action_error(
                            "Couldn't change the group photo. Try again.",
                            &error.to_string(),
                        ),
                    );
                }
            }
        }
        None => match client.groups().remove_profile_picture(address).await {
            Ok(_) => {
                core.set_avatar(&chat, None);
                core.emit(BackendEvent::Toast {
                    message: "Group photo removed".to_owned(),
                    is_error: false,
                });
            }
            Err(error) => {
                let redacted = crate::diagnostics::redact(&error.to_string());
                tracing::warn!(error = %redacted, "could not remove group photo");
                core.error(
                    Some(chat),
                    errors::friendly_action_error(
                        "Couldn't remove the group photo. Try again.",
                        &error.to_string(),
                    ),
                );
            }
        },
    }
}

pub async fn update_group_participants(
    core: Arc<Core>,
    client: Option<Arc<Client>>,
    chat: ChatId,
    action: GroupParticipantAction,
    users: Vec<UserId>,
) {
    if users.is_empty() {
        return;
    }
    let what = match action {
        GroupParticipantAction::Add => "add participants",
        GroupParticipantAction::Remove => "remove participants",
        GroupParticipantAction::Promote => "promote participants",
        GroupParticipantAction::Demote => "demote participants",
    };
    let Some(client) = client else {
        offline(&core, &chat, what);
        return;
    };
    let address = match jid_of(chat.as_str()) {
        Ok(address) => address,
        Err(error) => {
            core.error(Some(chat), error);
            return;
        }
    };
    let jids = match participant_jids(&users) {
        Ok(jids) => jids,
        Err(error) => {
            core.error(Some(chat), error);
            return;
        }
    };
    let result = match action {
        GroupParticipantAction::Add => client.groups().add_participants(address, &jids).await,
        GroupParticipantAction::Remove => client.groups().remove_participants(address, &jids).await,
        GroupParticipantAction::Promote => {
            client.groups().promote_participants(address, &jids).await
        }
        GroupParticipantAction::Demote => client.groups().demote_participants(address, &jids).await,
    };
    match result {
        Ok(responses) => {
            let failures =
                apply_participant_change_responses(&core, &chat, action, &users, &responses);
            if !failures.is_empty() {
                let raw = failures.join(", ");
                tracing::warn!(failure_count = failures.len(), what, "group participant action reported failures");
                core.error(
                    Some(chat),
                    errors::friendly_action_error(
                        &format!("Couldn't {what}. Try again."),
                        &raw,
                    ),
                );
            }
        }
        Err(error) => {
            let redacted = crate::diagnostics::redact(&error.to_string());
            tracing::warn!(error = %redacted, what, "group participant action failed");
            core.error(
                Some(chat),
                errors::friendly_action_error(
                    &format!("Couldn't {what}. Try again."),
                    &error.to_string(),
                ),
            );
        }
    }
}

pub(crate) fn apply_participant_change_responses(
    core: &Core,
    chat: &ChatId,
    action: GroupParticipantAction,
    users: &[UserId],
    responses: &[whatsapp_rust::ParticipantChangeResponse],
) -> Vec<String> {
    let mut failed = HashSet::new();
    for response in responses {
        if let Some(pn) = &response.phone_number {
            core.learn(&response.jid, pn);
        }
        if response.error.is_some() {
            let wire = response.jid.to_non_ad_string();
            let canonical = core.canonical(&response.jid, response.phone_number.as_ref());
            if let Some(pn) = &response.phone_number {
                failed.insert(pn.to_non_ad_string());
            }
            if let Some(alt) = core.swap_user(&wire) {
                failed.insert(alt);
            }
            if let Some(alt) = core.swap_user(&canonical) {
                failed.insert(alt);
            }
            failed.insert(wire);
            failed.insert(canonical);
        }
    }
    let succeeded_users: Vec<UserId> = users
        .iter()
        .filter(|user| {
            let raw = user.as_str();
            let canonical = core.canonical_str(raw);
            let swapped = core.swap_user(raw);
            !failed.contains(raw)
                && !failed.contains(&canonical)
                && swapped.as_deref().is_none_or(|alt| !failed.contains(alt))
        })
        .cloned()
        .collect();
    if !succeeded_users.is_empty() {
        update_group_cache(core, chat, |group| match action {
            GroupParticipantAction::Add => {
                for user in &succeeded_users {
                    if !group.participants.iter().any(|p| &p.id == user) {
                        group.participants.push(GroupParticipant {
                            name: Some(core.name_of(user.as_str())),
                            id: user.clone(),
                            is_admin: false,
                            is_super_admin: false,
                            wire: None,
                            label: None,
                        });
                    }
                }
            }
            GroupParticipantAction::Remove => {
                group
                    .participants
                    .retain(|p| !succeeded_users.contains(&p.id));
            }
            GroupParticipantAction::Promote => {
                for participant in &mut group.participants {
                    if succeeded_users.contains(&participant.id) {
                        participant.is_admin = true;
                    }
                }
            }
            GroupParticipantAction::Demote => {
                for participant in &mut group.participants {
                    if succeeded_users.contains(&participant.id) {
                        participant.is_admin = false;
                        participant.is_super_admin = false;
                    }
                }
            }
        });
    }
    participant_errors(responses)
}
