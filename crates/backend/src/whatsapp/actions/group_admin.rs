use super::*;

pub async fn leave_group(core: Arc<Core>, client: Option<Arc<Client>>, chat: ChatId) {
    let Some(client) = client else {
        offline(&core, &chat, "leave the group");
        return;
    };
    let address = match jid_of(chat.as_str()) {
        Ok(address) => address,
        Err(error) => {
            core.error(Some(chat), error);
            return;
        }
    };
    match client.groups().leave(address).await {
        Ok(()) => {
            core.delete_chat(&chat);
            core.emit(BackendEvent::ChatRemoved(chat));
            core.emit(BackendEvent::Toast {
                message: "You left the group".to_owned(),
                is_error: false,
            });
        }
        Err(error) => {
            tracing::warn!(error = %error, "could not leave group");
            core.error(
                Some(chat),
                errors::friendly_action_error(
                    "Couldn't leave the group. Try again.",
                    &error.to_string(),
                ),
            );
        }
    }
}

pub async fn fetch_group_invite_link(
    core: Arc<Core>,
    client: Option<Arc<Client>>,
    chat: ChatId,
    reset: bool,
) {
    let Some(client) = client else {
        offline(&core, &chat, "get the invite link");
        return;
    };
    let address = match jid_of(chat.as_str()) {
        Ok(address) => address,
        Err(error) => {
            core.error(Some(chat), error);
            return;
        }
    };
    match client.groups().get_invite_link(address, reset).await {
        Ok(link) => {
            update_group_cache(&core, &chat, |group| group.invite_link = Some(link.clone()));
            core.emit(BackendEvent::GroupInviteLinkLoaded { chat, link });
        }
        Err(error) => {
            tracing::warn!(error = %error, "could not get group invite link");
            core.error(
                Some(chat),
                errors::friendly_action_error(
                    "Couldn't get the invite link. Try again.",
                    &error.to_string(),
                ),
            );
        }
    }
}

pub async fn join_group_by_link(core: Arc<Core>, client: Option<Arc<Client>>, code_or_url: String) {
    let Some(code) = parse_group_invite_code(&code_or_url) else {
        core.error(None, "Enter a valid WhatsApp group invite link or code");
        return;
    };
    let Some(client) = client else {
        core.error(
            None,
            errors::friendly_action_error("Couldn't join the group. Try again.", NOT_CONNECTED),
        );
        return;
    };
    match client.groups().join_with_invite_code(&code).await {
        Ok(JoinGroupResult::Joined(jid)) => {
            let group_chat = ChatId::new(jid.to_non_ad_string());
            if core.lacks_chat(&group_chat) {
                core.add_joined_group(&group_chat, None, now());
            }
            core.emit(BackendEvent::ChatStarted(group_chat.clone()));
            group_info(core.clone(), Some(client), group_chat).await;
            core.emit(BackendEvent::Toast {
                message: "Joined the group".to_owned(),
                is_error: false,
            });
        }
        Ok(JoinGroupResult::PendingApproval(jid)) => {
            let pending = ChatId::new(core.canonical(&jid, None));
            mark_join_request_pending(&core, &pending);
            core.emit(BackendEvent::Toast {
                message: "Join request sent".to_owned(),
                is_error: false,
            });
        }
        Err(error) => {
            tracing::warn!(error = %error, "could not join group by link");
            core.error(
                None,
                errors::friendly_action_error(
                    "Couldn't join the group. Try again.",
                    &error.to_string(),
                ),
            );
        }
    }
}

pub async fn set_group_settings(
    core: Arc<Core>,
    client: Option<Arc<Client>>,
    chat: ChatId,
    announce: Option<bool>,
    locked: Option<bool>,
    approval: Option<bool>,
    member_add_all: Option<bool>,
) {
    if announce.is_none() && locked.is_none() && approval.is_none() && member_add_all.is_none() {
        return;
    }
    let Some(client) = client else {
        offline(&core, &chat, "change group settings");
        return;
    };
    let address = match jid_of(chat.as_str()) {
        Ok(address) => address,
        Err(error) => {
            core.error(Some(chat), error);
            return;
        }
    };
    let mut error = None;
    if let Some(announce) = announce {
        match client
            .groups()
            .set_announce(address.clone(), announce)
            .await
        {
            Ok(()) => {
                update_group_cache(&core, &chat, |group| group.admins_only = announce);
            }
            Err(e) => {
                tracing::warn!(error = %e, "could not change group announce setting");
                error.get_or_insert_with(|| {
                    errors::friendly_action_error(
                        "Couldn't change who can send messages. Try again.",
                        &e.to_string(),
                    )
                });
            }
        }
    }
    if let Some(locked) = locked {
        match client.groups().set_locked(address.clone(), locked).await {
            Ok(()) => {
                update_group_cache(&core, &chat, |group| group.locked = locked);
            }
            Err(e) => {
                tracing::warn!(error = %e, "could not change group locked setting");
                error.get_or_insert_with(|| {
                    errors::friendly_action_error(
                        "Couldn't change who can edit group info. Try again.",
                        &e.to_string(),
                    )
                });
            }
        }
    }
    if let Some(approval) = approval {
        let mode = if approval {
            MembershipApprovalMode::On
        } else {
            MembershipApprovalMode::Off
        };
        match client
            .groups()
            .set_membership_approval(address.clone(), mode)
            .await
        {
            Ok(()) => {
                update_group_cache(&core, &chat, |group| group.membership_approval = approval);
            }
            Err(e) => {
                tracing::warn!(error = %e, "could not change group member approval");
                error.get_or_insert_with(|| {
                    errors::friendly_action_error(
                        "Couldn't change member approval. Try again.",
                        &e.to_string(),
                    )
                });
            }
        }
    }
    if let Some(member_add_all) = member_add_all {
        let mode = if member_add_all {
            MemberAddMode::AllMemberAdd
        } else {
            MemberAddMode::AdminAdd
        };
        match client
            .groups()
            .set_member_add_mode(address.clone(), mode)
            .await
        {
            Ok(()) => {
                update_group_cache(&core, &chat, |group| {
                    group.member_add_mode_all = member_add_all;
                });
            }
            Err(e) => {
                tracing::warn!(error = %e, "could not change group member add mode");
                error.get_or_insert_with(|| {
                    errors::friendly_action_error(
                        "Couldn't change who can add members. Try again.",
                        &e.to_string(),
                    )
                });
            }
        }
    }
    if let Some(message) = error {
        core.error(Some(chat), message);
    }
}

pub async fn fetch_group_join_requests(core: Arc<Core>, client: Option<Arc<Client>>, chat: ChatId) {
    let Some(client) = client else {
        offline(&core, &chat, "load join requests");
        return;
    };
    let address = match jid_of(chat.as_str()) {
        Ok(address) => address,
        Err(error) => {
            core.error(Some(chat), error);
            return;
        }
    };
    match client.groups().get_membership_requests(address).await {
        Ok(requests) => {
            let requests = requests
                .into_iter()
                .map(|request| {
                    let id = core.canonical(&request.jid, None);
                    let name = core
                        .contact(&id)
                        .and_then(|contact| contact.name.or(contact.push_name))
                        .or_else(|| jid::phone_of(&id).map(|phone| format!("+{phone}")));
                    GroupJoinRequest {
                        user_id: UserId::new(id),
                        name,
                        requested_at: request.request_time.unwrap_or(0).min(i64::MAX as u64) as i64,
                    }
                })
                .collect();
            core.emit(BackendEvent::GroupJoinRequestsLoaded { chat, requests });
        }
        Err(error) => {
            tracing::warn!(error = %error, "could not load group join requests");
            core.error(
                Some(chat),
                errors::friendly_action_error(
                    "Couldn't load join requests. Try again.",
                    &error.to_string(),
                ),
            );
        }
    }
}

pub async fn handle_group_join_request(
    core: Arc<Core>,
    client: Option<Arc<Client>>,
    chat: ChatId,
    user: UserId,
    approve: bool,
) {
    let action = if approve { "approve" } else { "reject" };
    let Some(client) = client else {
        offline(
            &core,
            &chat,
            if approve {
                "approve the join request"
            } else {
                "reject the join request"
            },
        );
        return;
    };
    let address = match jid_of(chat.as_str()) {
        Ok(address) => address,
        Err(error) => {
            core.error(Some(chat), error);
            return;
        }
    };
    let user_jid = match jid_of(user.as_str()) {
        Ok(jid) => jid,
        Err(error) => {
            core.error(Some(chat), error);
            return;
        }
    };
    let participants = [user_jid];
    let result = if approve {
        client
            .groups()
            .approve_membership_requests(address, &participants)
            .await
    } else {
        client
            .groups()
            .reject_membership_requests(address, &participants)
            .await
    };
    match result {
        Ok(responses) => {
            let failures = participant_errors(&responses);
            if failures.is_empty() {
                if approve {
                    update_group_cache(&core, &chat, |group| {
                        if !group.participants.iter().any(|p| p.id == user) {
                            group.participants.push(GroupParticipant {
                                name: Some(core.name_of(user.as_str())),
                                id: user.clone(),
                                is_admin: false,
                                is_super_admin: false,
                                wire: None,
                                label: None,
                            });
                        }
                    });
                }
                fetch_group_join_requests(core.clone(), Some(client), chat.clone()).await;
                core.emit(BackendEvent::Toast {
                    message: if approve {
                        "Join request approved".to_owned()
                    } else {
                        "Join request rejected".to_owned()
                    },
                    is_error: false,
                });
            } else {
                let raw = failures.join(", ");
                tracing::warn!(failures = %raw, action, "group join request action reported failures");
                core.error(
                    Some(chat),
                    errors::friendly_action_error(
                        &format!("Couldn't {action} the join request. Try again."),
                        &raw,
                    ),
                );
            }
        }
        Err(error) => {
            tracing::warn!(error = %error, action, "group join request action failed");
            core.error(
                Some(chat),
                errors::friendly_action_error(
                    &format!("Couldn't {action} the join request. Try again."),
                    &error.to_string(),
                ),
            );
        }
    }
}

pub async fn resolve_group_lids(core: Arc<Core>, client: Arc<Client>, chat: ChatId) -> bool {
    let unresolved: Vec<_> = {
        let Some(group) = core.get_group(&chat) else {
            return false;
        };
        group
            .participants
            .iter()
            .map(|p| &p.id)
            .chain(group.owner.iter())
            .filter_map(|id| jid::parse(id.as_str()))
            .filter(|jid| jid.is_lid() && !core.knows_lid(&jid.to_non_ad_string()))
            .collect()
    };
    let mut learned = false;
    for jid in &unresolved {
        crate::whatsapp::worker::learn_lid(&core, &client, jid).await;
        learned |= core.knows_lid(&jid.to_non_ad_string());
    }
    if !learned {
        return false;
    }
    let needs_update = core.get_group(&chat).is_some_and(|group| {
        group
            .participants
            .iter()
            .any(|p| core.canonical_str(p.id.as_str()) != p.id.as_str())
            || group
                .owner
                .as_ref()
                .is_some_and(|owner| core.canonical_str(owner.as_str()) != owner.as_str())
    });
    if !needs_update {
        return false;
    }
    let mut changed = false;
    super::groups::update_group_cache(&core, &chat, |group| {
        let own = core.own();
        for p in &mut group.participants {
            let id = core.canonical_str(p.id.as_str());
            if id != p.id.as_str() {
                p.name = Some(if own.is(&id) {
                    "You".to_owned()
                } else {
                    core.name_of(&id)
                });
                p.id = UserId::new(id);
                changed = true;
            }
        }
        if let Some(owner) = &mut group.owner {
            let id = core.canonical_str(owner.as_str());
            if id != owner.as_str() {
                *owner = UserId::new(id);
                changed = true;
            }
        }
    });
    changed
}

pub async fn sync_groups(core: Arc<Core>, client: Arc<Client>) {
    let groups = match client.groups().list_participating().await {
        Ok(groups) => groups,
        Err(error) => {
            tracing::warn!(%error, "could not list joined groups");
            return;
        }
    };
    let mut chats = Vec::new();
    let mut announcements = Vec::new();
    for group in groups {
        let GroupHierarchy::Subgroup { parent, kind } = group.hierarchy else {
            continue;
        };
        let chat = ChatId::new(group.id.to_non_ad_string());
        if matches!(kind, SubgroupKind::Announcement) {
            announcements.push(chat.clone());
        }
        lock(&core.community_parents).insert(chat.clone(), parent);
        chats.push((chat, group.subject));
    }
    let added = core.add_joined_groups(chats);
    if added > 0 {
        tracing::info!(added, "added community chats without messages");
    }
    for chat in announcements {
        if core.current_avatar(&chat).is_none() {
            fetch_avatar(core.clone(), client.clone(), chat, false).await;
        }
    }
}
