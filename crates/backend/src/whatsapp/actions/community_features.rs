use super::*;

pub fn community_member_from_wire(
    core: &Core,
    participant: &whatsapp_rust::GroupParticipant,
) -> (GroupParticipant, Option<(Jid, Jid)>) {
    if let Some(pn) = &participant.phone_number {
        core.learn(&participant.jid, pn);
    }
    if let Some(lid) = &participant.lid {
        core.learn(&participant.jid, lid);
    }
    let id = core.canonical(&participant.jid, participant.phone_number.as_ref());
    let own = core.own();
    let name = if own.is(&id) {
        "You".to_owned()
    } else {
        core.name_of(&id)
    };
    let mapping = participant.phone_number.as_ref().map(|pn| (participant.jid.clone(), pn.clone()));
    (
        GroupParticipant {
            name: Some(name),
            id: UserId::new(id),
            is_admin: participant.is_admin(),
            is_super_admin: participant.is_super_admin(),
            wire: Some(participant.jid.to_non_ad_string()),
            label: participant
                .details
                .as_ref()
                .and_then(|details| details.participant_label.as_ref())
                .map(|label| label.to_string())
                .filter(|label| !label.trim().is_empty()),
        },
        mapping,
    )
}

pub fn dedupe_community_members(members: Vec<GroupParticipant>) -> Vec<GroupParticipant> {
    let mut unique: Vec<GroupParticipant> = Vec::new();
    for member in members {
        if let Some(existing) = unique.iter_mut().find(|existing| existing.id == member.id) {
            existing.is_admin |= member.is_admin;
            existing.is_super_admin |= member.is_super_admin;
            existing.label = existing.label.clone().or(member.label);
        } else {
            unique.push(member);
        }
    }
    unique.sort_by(|a, b| {
        b.is_super_admin
            .cmp(&a.is_super_admin)
            .then_with(|| b.is_admin.cmp(&a.is_admin))
            .then_with(|| {
                a.name
                    .as_deref()
                    .unwrap_or("")
                    .to_lowercase()
                    .cmp(&b.name.as_deref().unwrap_or("").to_lowercase())
            })
            .then_with(|| a.id.cmp(&b.id))
    });
    unique
}

pub async fn load_community_members(
    core: Arc<Core>,
    client: Option<Arc<Client>>,
    community: ChatId,
) {
    let community = ChatId::new(core.canonical_str(community.as_str()));
    let Some(client) = client else {
        core.emit(BackendEvent::CommunityMembersLoaded {
            community,
            members: Vec::new(),
        });
        return;
    };
    let address = match jid_of(community.as_str()) {
        Ok(address) => address,
        Err(error) => {
            core.error(Some(community.clone()), error);
            core.emit(BackendEvent::CommunityMembersLoaded {
                community,
                members: Vec::new(),
            });
            return;
        }
    };
    match client.community().get_linked_groups_participants(address).await {
        Ok(participants) => {
            let members: Vec<GroupParticipant> = participants
                .iter()
                .map(|participant| community_member_from_wire(&core, participant).0)
                .collect();
            let members = dedupe_community_members(members);
            core.emit(BackendEvent::CommunityMembersLoaded { community, members });
        }
        Err(error) => {
            tracing::warn!(error = %error, "could not load community members");
            core.error(
                Some(community.clone()),
                errors::friendly_action_error(
                    "Couldn't load community members. Try again.",
                    &error.to_string(),
                ),
            );
            core.emit(BackendEvent::CommunityMembersLoaded {
                community,
                members: Vec::new(),
            });
        }
    }
}

pub fn remove_member_from_cached_groups(core: &Core, community: &ChatId, user: &UserId) {
    let community = ChatId::new(core.canonical_str(community.as_str()));
    let user_canonical = core.canonical_str(user.as_str());
    let updated: Vec<GroupInfo> = {
        let _guard = lock(&core.writes);
        let mut chats: Vec<ChatId> = Vec::new();
        for filter in [ChatFilter::All, ChatFilter::Archived, ChatFilter::Locked] {
            if let Some(list) = core.checked(core.store.list_chats(filter)) {
                for chat in list {
                    if !chats.contains(&chat.id) {
                        chats.push(chat.id);
                    }
                }
            }
        }
        let mut updated = Vec::new();
        for chat in chats {
            let Some(mut group) = core.get_group(&chat) else {
                continue;
            };
            let matches_community = core.canonical_str(chat.as_str()) == community.0
                || group
                    .linked_parent_id
                    .as_ref()
                    .is_some_and(|parent| core.canonical_str(parent.as_str()) == community.0);
            if !matches_community {
                continue;
            }
            let before = group.participants.len();
            group.participants.retain(|participant| {
                participant.id != *user
                    && core.canonical_str(participant.id.as_str()) != user_canonical
            });
            if group.participants.len() != before
                && core.checked(core.store.upsert_group(&group)).is_some()
            {
                updated.push(group);
            }
        }
        updated
    };
    for group in updated {
        core.emit(BackendEvent::GroupInfoLoaded(group));
    }
}

pub async fn remove_community_member(
    core: Arc<Core>,
    client: Option<Arc<Client>>,
    community: ChatId,
    user: UserId,
) {
    let Some(client) = client else {
        offline(&core, &community, "remove the member from the community");
        return;
    };
    let community = ChatId::new(core.canonical_str(community.as_str()));
    let address = match jid_of(community.as_str()) {
        Ok(address) => address,
        Err(error) => {
            core.error(Some(community), error);
            return;
        }
    };
    let user_jid = match jid_of(user.as_str()) {
        Ok(jid) => jid,
        Err(error) => {
            core.error(Some(community), error);
            return;
        }
    };
    match client
        .groups()
        .remove_participants_including_linked_groups(address, std::slice::from_ref(&user_jid))
        .await
    {
        Ok(responses) => {
            let failures = participant_errors(&responses);
            if failures.is_empty() {
                remove_member_from_cached_groups(&core, &community, &user);
                core.emit(BackendEvent::Toast {
                    message: "Removed from the community".to_owned(),
                    is_error: false,
                });
                load_community_members(core.clone(), Some(client.clone()), community.clone()).await;
                load_communities(core, Some(client)).await;
            } else {
                let raw = failures.join(", ");
                tracing::warn!(failures = %raw, "community member removal reported failures");
                core.error(
                    Some(community),
                    errors::friendly_action_error(
                        "Couldn't remove the member from the community. Try again.",
                        &raw,
                    ),
                );
            }
        }
        Err(error) => {
            tracing::warn!(error = %error, "could not remove community member");
            core.error(
                Some(community),
                errors::friendly_action_error(
                    "Couldn't remove the member from the community. Try again.",
                    &error.to_string(),
                ),
            );
        }
    }
}
