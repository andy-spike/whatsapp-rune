use super::*;

pub fn own_is(core: &Core, id: &str) -> bool {
    core.own().is(id)
}

pub fn group_info_is_admin(core: &Core, group: &GroupInfo) -> bool {
    if group
        .owner
        .as_ref()
        .is_some_and(|owner| own_is(core, owner.as_str()))
    {
        return true;
    }
    group.participants.iter().any(|participant| {
        own_is(core, participant.id.as_str())
            && (participant.is_admin || participant.is_super_admin)
    })
}

pub fn metadata_is_admin(core: &Core, meta: &whatsapp_rust::GroupMetadata) -> bool {
    if let Some(creator) = &meta.creator {
        let id = core.canonical(creator, meta.creator_pn.as_ref());
        if own_is(core, &id) {
            return true;
        }
    }
    meta.participants.iter().any(|participant| {
        let id = core.canonical(&participant.jid, participant.phone_number.as_ref());
        own_is(core, &id) && (participant.is_admin() || participant.is_super_admin())
    })
}

pub fn local_group_snapshot(
    core: &Core,
) -> (
    HashMap<ChatId, GroupInfo>,
    HashMap<ChatId, ChatSummary>,
    HashMap<ChatId, ChatId>,
) {
    let mut groups = HashMap::new();
    let mut chats = HashMap::new();
    for filter in [ChatFilter::All, ChatFilter::Archived, ChatFilter::Locked] {
        if let Some(list) = core.checked(core.store.list_chats(filter)) {
            for chat in list {
                if let Some(group) = core.get_group(&chat.id) {
                    groups.insert(chat.id.clone(), group);
                }
                chats.insert(chat.id.clone(), chat);
            }
        }
    }
    let links = lock(&core.community_parents)
        .iter()
        .map(|(chat, parent)| (chat.clone(), ChatId::new(core.canonical(parent, None))))
        .collect();
    (groups, chats, links)
}

pub fn push_unique_chat(list: &mut Vec<ChatId>, id: ChatId) {
    if !list.contains(&id) {
        list.push(id);
    }
}

pub fn sort_subgroups(subgroups: &mut [CommunitySubgroup]) {
    subgroups.sort_by(|a, b| {
        b.is_announcement
            .cmp(&a.is_announcement)
            .then_with(|| b.is_general.cmp(&a.is_general))
            .then_with(|| a.subject.to_lowercase().cmp(&b.subject.to_lowercase()))
            .then_with(|| a.id.cmp(&b.id))
    });
}

pub fn cached_subgroup_from_local(
    core: &Core,
    id: &ChatId,
    group: Option<&GroupInfo>,
    chat: Option<&ChatSummary>,
) -> CommunitySubgroup {
    let subject = group
        .map(|group| group.subject.trim().to_owned())
        .filter(|subject| !subject.is_empty())
        .or_else(|| {
            chat.map(|chat| chat.title.trim().to_owned())
                .filter(|title| !title.is_empty())
        })
        .unwrap_or_else(|| "Group".to_owned());
    let is_announcement = group.is_some_and(|group| group.is_announcement_group);
    let is_general = !is_announcement && subject.trim().eq_ignore_ascii_case("general");
    let participant_count = group
        .map(|group| group.participants.len() as u32)
        .filter(|count| *count > 0);
    CommunitySubgroup {
        id: id.clone(),
        subject,
        description: group.and_then(|group| group.description.clone()),
        is_announcement,
        is_general,
        is_member: !core.lacks_chat(id),
        participant_count,
        is_hidden: false,
    }
}

pub fn cached_subgroups(core: &Core, community: &ChatId) -> Vec<CommunitySubgroup> {
    let (groups, chats, links) = local_group_snapshot(core);
    let parent = core.resolve_merged(community);
    let mut ids: Vec<ChatId> = Vec::new();
    for (id, group) in &groups {
        if group.linked_parent_id.as_ref() == Some(&parent) || links.get(id) == Some(&parent) {
            push_unique_chat(&mut ids, id.clone());
        }
    }
    for (chat, link) in &links {
        if link == &parent {
            push_unique_chat(&mut ids, chat.clone());
        }
    }
    let mut subgroups: Vec<CommunitySubgroup> = ids
        .into_iter()
        .filter_map(|id| {
            let group = groups.get(&id).cloned().or_else(|| core.get_group(&id));
            let chat = chats.get(&id);
            if group.is_none() && chat.is_none() {
                return None;
            }
            Some(cached_subgroup_from_local(core, &id, group.as_ref(), chat))
        })
        .collect();
    sort_subgroups(&mut subgroups);
    subgroups
}

pub fn cached_communities(core: &Core) -> Vec<CommunitySummary> {
    let (groups, chats, links) = local_group_snapshot(core);
    let mut parent_ids: Vec<ChatId> = Vec::new();
    for group in groups.values() {
        if group.is_community {
            push_unique_chat(&mut parent_ids, group.id.clone());
        }
        if let Some(parent) = &group.linked_parent_id {
            push_unique_chat(&mut parent_ids, parent.clone());
        }
    }
    for parent in links.values() {
        push_unique_chat(&mut parent_ids, parent.clone());
    }
    let mut communities: Vec<CommunitySummary> = parent_ids
        .into_iter()
        .map(|id| {
            let parent = core.resolve_merged(&id);
            let parent_group = groups
                .get(&parent)
                .cloned()
                .or_else(|| core.get_group(&parent));
            let parent_chat = chats.get(&parent);
            let subject = parent_group
                .as_ref()
                .map(|group| group.subject.trim().to_owned())
                .filter(|subject| !subject.is_empty())
                .or_else(|| {
                    parent_chat
                        .map(|chat| chat.title.trim().to_owned())
                        .filter(|title| !title.is_empty())
                })
                .unwrap_or_else(|| "Community".to_owned());
            let subgroups = cached_subgroups(core, &parent);
            let announcement_chat_id = subgroups
                .iter()
                .find(|subgroup| subgroup.is_announcement)
                .map(|subgroup| subgroup.id.clone());
            CommunitySummary {
                id: parent,
                subject,
                description: parent_group
                    .as_ref()
                    .and_then(|group| group.description.clone()),
                avatar_path: core.current_avatar(&id).or_else(|| {
                    parent_chat
                        .and_then(|chat| chat.avatar_path.clone())
                        .filter(|path| path.is_file())
                }),
                announcement_chat_id,
                is_admin: parent_group
                    .as_ref()
                    .is_some_and(|group| group_info_is_admin(core, group)),
                subgroups,
            }
        })
        .collect();
    communities.sort_by(|a, b| {
        a.subject
            .to_lowercase()
            .cmp(&b.subject.to_lowercase())
            .then_with(|| a.id.cmp(&b.id))
    });
    communities
}

pub fn wire_subgroup_to_domain(
    core: &Core,
    subgroup: &whatsapp_rust::CommunitySubgroup,
    count: Option<u32>,
) -> CommunitySubgroup {
    let id = ChatId::new(core.canonical(&subgroup.id, None));
    let cached = core.get_group(&id);
    let chat = core.get_chat(&id);
    let subject = if !subgroup.subject.trim().is_empty() {
        subgroup.subject.clone()
    } else {
        cached
            .as_ref()
            .map(|group| group.subject.trim().to_owned())
            .filter(|subject| !subject.is_empty())
            .or_else(|| {
                chat.as_ref()
                    .map(|chat| chat.title.trim().to_owned())
                    .filter(|title| !title.is_empty())
            })
            .unwrap_or_else(|| "Group".to_owned())
    };
    CommunitySubgroup {
        id: id.clone(),
        subject,
        description: cached.as_ref().and_then(|group| group.description.clone()),
        is_announcement: subgroup.is_default_sub_group,
        is_general: subgroup.is_general_chat,
        is_member: !core.lacks_chat(&id),
        participant_count: count.or(subgroup.participant_count),
        is_hidden: subgroup.is_hidden_group,
    }
}

pub async fn load_communities(core: Arc<Core>, client: Option<Arc<Client>>) {
    let Some(client) = client else {
        core.emit(BackendEvent::CommunitiesLoaded(cached_communities(&core)));
        return;
    };
    let overviews = match client.community().list_participating().await {
        Ok(overviews) => overviews,
        Err(error) => {
            tracing::warn!(%error, "could not list communities");
            let cached = cached_communities(&core);
            if cached.is_empty() {
                core.error(
                    None,
                    errors::friendly_action_error(
                        "Couldn't load communities. Try again.",
                        &error.to_string(),
                    ),
                );
            }
            core.emit(BackendEvent::CommunitiesLoaded(cached));
            return;
        }
    };
    let metadata = client
        .community()
        .fetch_participating_metadata()
        .await
        .unwrap_or_default();
    for (jid, meta) in &metadata {
        let chat = ChatId::new(core.canonical(jid, None));
        let group = group_info_from_metadata(&core, &chat, meta);
        core.checked(core.store.upsert_group(&group));
    }
    let mut parent_overviews = Vec::new();
    let mut subgroup_overviews: HashMap<ChatId, Vec<&whatsapp_rust::GroupOverview>> =
        HashMap::new();
    for overview in &overviews {
        match &overview.hierarchy {
            GroupHierarchy::Community => parent_overviews.push(overview),
            GroupHierarchy::Subgroup { parent, .. } => {
                let parent_id = ChatId::new(core.canonical(parent, None));
                subgroup_overviews
                    .entry(parent_id)
                    .or_default()
                    .push(overview);
            }
            _ => {}
        }
    }
    let mut communities: Vec<CommunitySummary> = parent_overviews
        .into_iter()
        .map(|overview| {
            let id = ChatId::new(core.canonical(&overview.id, None));
            let local = core.get_group(&id);
            let meta = metadata.get(&overview.id);
            let subject = overview
                .subject
                .clone()
                .map(|subject| subject.trim().to_owned())
                .filter(|subject| !subject.is_empty())
                .or_else(|| {
                    local
                        .as_ref()
                        .map(|group| group.subject.trim().to_owned())
                        .filter(|subject| !subject.is_empty())
                })
                .or_else(|| core.get_chat(&id).map(|chat| chat.title))
                .unwrap_or_else(|| "Community".to_owned());
            let mut subgroups: Vec<CommunitySubgroup> = subgroup_overviews
                .get(&id)
                .map(|list| {
                    list.iter()
                        .filter_map(|overview| match &overview.hierarchy {
                            GroupHierarchy::Subgroup { kind, .. } => {
                                let sub_id = ChatId::new(core.canonical(&overview.id, None));
                                let cached = core.get_group(&sub_id);
                                let chat = core.get_chat(&sub_id);
                                let sub_subject = overview
                                    .subject
                                    .clone()
                                    .map(|subject| subject.trim().to_owned())
                                    .filter(|subject| !subject.is_empty())
                                    .or_else(|| {
                                        cached
                                            .as_ref()
                                            .map(|group| group.subject.trim().to_owned())
                                            .filter(|subject| !subject.is_empty())
                                    })
                                    .or_else(|| chat.as_ref().map(|chat| chat.title.clone()))
                                    .unwrap_or_else(|| "Group".to_owned());
                                Some(CommunitySubgroup {
                                    id: sub_id,
                                    subject: sub_subject,
                                    description: cached
                                        .as_ref()
                                        .and_then(|group| group.description.clone()),
                                    is_announcement: matches!(kind, SubgroupKind::Announcement),
                                    is_general: matches!(kind, SubgroupKind::General),
                                    is_member: true,
                                    participant_count: overview.participant_count,
                                    is_hidden: false,
                                })
                            }
                            _ => None,
                        })
                        .collect()
                })
                .unwrap_or_default();
            for cached in cached_subgroups(&core, &id) {
                if !subgroups.iter().any(|subgroup| subgroup.id == cached.id) {
                    subgroups.push(cached);
                }
            }
            sort_subgroups(&mut subgroups);
            let announcement_chat_id = subgroups
                .iter()
                .find(|subgroup| subgroup.is_announcement)
                .map(|subgroup| subgroup.id.clone());
            let is_admin = meta.is_some_and(|meta| metadata_is_admin(&core, meta))
                || local
                    .as_ref()
                    .is_some_and(|group| group_info_is_admin(&core, group));
            CommunitySummary {
                id: id.clone(),
                subject,
                description: meta
                    .and_then(|meta| meta.description.clone())
                    .or_else(|| local.and_then(|group| group.description)),
                avatar_path: core.current_avatar(&id),
                announcement_chat_id,
                is_admin,
                subgroups,
            }
        })
        .collect();
    communities.sort_by(|a, b| {
        a.subject
            .to_lowercase()
            .cmp(&b.subject.to_lowercase())
            .then_with(|| a.id.cmp(&b.id))
    });
    core.emit(BackendEvent::CommunitiesLoaded(communities));
}

pub async fn load_community_subgroups(
    core: Arc<Core>,
    client: Option<Arc<Client>>,
    community: ChatId,
) {
    let community = ChatId::new(core.canonical_str(community.as_str()));
    let Some(client) = client else {
        let subgroups = cached_subgroups(&core, &community);
        core.emit(BackendEvent::CommunitySubgroupsLoaded {
            community,
            subgroups,
        });
        return;
    };
    let parent_jid = match jid_of(community.as_str()) {
        Ok(jid) => jid,
        Err(error) => {
            core.error(Some(community.clone()), errors::sanitize_user_error(&error));
            let subgroups = cached_subgroups(&core, &community);
            core.emit(BackendEvent::CommunitySubgroupsLoaded {
                community,
                subgroups,
            });
            return;
        }
    };
    let community_api = client.community();
    let (subgroups_result, counts_result) = tokio::join!(
        community_api.get_subgroups(&parent_jid),
        community_api.get_subgroup_participant_counts(&parent_jid)
    );
    let counts: HashMap<String, u32> = counts_result
        .unwrap_or_default()
        .into_iter()
        .map(|(jid, count)| (jid.to_non_ad_string(), count))
        .collect();
    match subgroups_result {
        Ok(wire) => {
            let mut subgroups: Vec<CommunitySubgroup> = wire
                .iter()
                .map(|subgroup| {
                    let count = counts.get(&subgroup.id.to_non_ad_string()).copied();
                    wire_subgroup_to_domain(&core, subgroup, count)
                })
                .collect();
            for cached in cached_subgroups(&core, &community) {
                if !subgroups.iter().any(|subgroup| subgroup.id == cached.id) {
                    subgroups.push(cached);
                }
            }
            sort_subgroups(&mut subgroups);
            core.emit(BackendEvent::CommunitySubgroupsLoaded {
                community,
                subgroups,
            });
        }
        Err(error) => {
            tracing::warn!(error = %error, "could not load community subgroups");
            let cached = cached_subgroups(&core, &community);
            if cached.is_empty() {
                core.error(
                    Some(community.clone()),
                    errors::friendly_action_error(
                        "Couldn't load groups. Try again.",
                        &error.to_string(),
                    ),
                );
            }
            core.emit(BackendEvent::CommunitySubgroupsLoaded {
                community,
                subgroups: cached,
            });
        }
    }
}
