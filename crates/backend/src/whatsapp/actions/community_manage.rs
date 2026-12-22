use super::*;

pub async fn create_community(
    core: Arc<Core>,
    client: Option<Arc<Client>>,
    name: String,
    description: Option<String>,
    create_general_chat: bool,
) {
    let name = name.trim().to_owned();
    if name.is_empty() {
        core.error(None, "Enter a community name");
        return;
    }
    let Some(client) = client else {
        core.error(
            None,
            errors::friendly_action_error(
                "Couldn't create the community. Try again.",
                NOT_CONNECTED,
            ),
        );
        return;
    };
    let mut options = match CreateCommunityOptions::new(name) {
        Ok(options) => options,
        Err(error) => {
            tracing::warn!(error = %error, "invalid community name");
            core.error(
                None,
                errors::friendly_action_error(
                    "Couldn't create the community. Try again.",
                    &error.to_string(),
                ),
            );
            return;
        }
    };
    options.create_general_chat = create_general_chat;
    if let Some(description) = trimmed_opt(description) {
        let description = match GroupDescription::new(description) {
            Ok(description) => description,
            Err(error) => {
                tracing::warn!(error = %error, "invalid community description");
                core.error(
                    None,
                    errors::friendly_action_error(
                        "Couldn't create the community. Try again.",
                        &error.to_string(),
                    ),
                );
                return;
            }
        };
        options = options.with_description(description);
    }
    match client.community().create(options).await {
        Ok(result) => {
            let meta = result.metadata;
            let chat = ChatId::new(core.canonical(&meta.id, None));
            let mut group = group_info_from_metadata(&core, &chat, &meta);
            group.is_community = true;
            core.checked(core.store.upsert_group(&group));
            load_communities(core.clone(), Some(client)).await;
            core.emit(BackendEvent::Toast {
                message: "Community created".to_owned(),
                is_error: false,
            });
        }
        Err(error) => {
            let partial = matches!(&error, CommunityError::ConfigurationFailed { .. });
            if partial {
                load_communities(core.clone(), Some(client)).await;
            }
            tracing::warn!(error = %error, "could not create community");
            core.error(
                None,
                errors::friendly_action_error(
                    "Couldn't create the community. Try again.",
                    &error.to_string(),
                ),
            );
        }
    }
}

pub async fn deactivate_community(core: Arc<Core>, client: Option<Arc<Client>>, community: ChatId) {
    let Some(client) = client else {
        offline(&core, &community, "deactivate the community");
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
    match client.community().deactivate(address).await {
        Ok(()) => {
            if let Some(mut group) = core.get_group(&community) {
                group.is_community = false;
                core.checked(core.store.upsert_group(&group));
            }
            load_communities(core.clone(), Some(client)).await;
            core.emit(BackendEvent::Toast {
                message: "Community deactivated".to_owned(),
                is_error: false,
            });
        }
        Err(error) => {
            tracing::warn!(error = %error, "could not deactivate community");
            core.error(
                Some(community),
                errors::friendly_action_error(
                    "Couldn't deactivate the community. Try again.",
                    &error.to_string(),
                ),
            );
        }
    }
}

pub async fn create_community_subgroup(
    core: Arc<Core>,
    client: Option<Arc<Client>>,
    community: ChatId,
    name: String,
    participants: Vec<UserId>,
    hidden: bool,
) {
    let name = name.trim().to_owned();
    if name.is_empty() {
        core.error(Some(community), "Enter a group name");
        return;
    }
    let Some(client) = client else {
        offline(&core, &community, "create the group");
        return;
    };
    let community = ChatId::new(core.canonical_str(community.as_str()));
    let parent_jid = match jid_of(community.as_str()) {
        Ok(jid) => jid,
        Err(error) => {
            core.error(Some(community), error);
            return;
        }
    };
    let participant_jids = match participant_jids(&participants) {
        Ok(jids) => jids,
        Err(error) => {
            core.error(Some(community), error);
            return;
        }
    };
    let visibility = if hidden {
        SubgroupVisibility::Hidden
    } else {
        SubgroupVisibility::Visible
    };
    let options = CreateSubgroupOptions::new(name, &participant_jids, parent_jid)
        .with_visibility(visibility);
    match client
        .community()
        .create_subgroup_with_options(options)
        .await
    {
        Ok(result) => {
            let meta = result.metadata;
            let chat = ChatId::new(core.canonical(&meta.id, None));
            let mut group = group_info_from_metadata(&core, &chat, &meta);
            if group.linked_parent_id.is_none() {
                group.linked_parent_id = Some(community.clone());
            }
            core.checked(core.store.upsert_group(&group));
            if core.lacks_chat(&chat) {
                core.add_joined_group(&chat, Some(group.subject.clone()), now());
            } else {
                core.rename_chat(&chat, &group.subject);
            }
            core.emit(BackendEvent::GroupInfoLoaded(group));
            load_community_subgroups(core.clone(), Some(client.clone()), community.clone()).await;
            load_communities(core.clone(), Some(client)).await;
            core.emit(BackendEvent::Toast {
                message: "Group created".to_owned(),
                is_error: false,
            });
        }
        Err(error) => {
            tracing::warn!(error = %error, "could not create community subgroup");
            core.error(
                Some(community),
                errors::friendly_action_error(
                    "Couldn't create the group. Try again.",
                    &error.to_string(),
                ),
            );
        }
    }
}

pub async fn link_community_subgroup(
    core: Arc<Core>,
    client: Option<Arc<Client>>,
    community: ChatId,
    subgroup: ChatId,
    hidden: bool,
) {
    let Some(client) = client else {
        offline(&core, &community, "link the group");
        return;
    };
    let community = ChatId::new(core.canonical_str(community.as_str()));
    let subgroup = ChatId::new(core.canonical_str(subgroup.as_str()));
    let parent_jid = match jid_of(community.as_str()) {
        Ok(jid) => jid,
        Err(error) => {
            core.error(Some(community), error);
            return;
        }
    };
    let subgroup_jid = match jid_of(subgroup.as_str()) {
        Ok(jid) => jid,
        Err(error) => {
            core.error(Some(community), error);
            return;
        }
    };
    let visibility = if hidden {
        SubgroupVisibility::Hidden
    } else {
        SubgroupVisibility::Visible
    };
    let links = [LinkSubgroupOptions::new(subgroup_jid.clone(), visibility)];
    match client
        .community()
        .link_subgroups_with_options(parent_jid.clone(), &links)
        .await
    {
        Ok(result) => {
            if let Some(failure) = result.failed_groups.first() {
                tracing::warn!(code = %failure.code, "could not link group to community");
                core.error(
                    Some(community),
                    errors::friendly_action_error(
                        "Couldn't link the group. Try again.",
                        &format!("code={}", failure.code),
                    ),
                );
                return;
            }
            if let Some(mut group) = core.get_group(&subgroup) {
                group.linked_parent_id = Some(community.clone());
                core.checked(core.store.upsert_group(&group));
                core.emit(BackendEvent::GroupInfoLoaded(group));
            }
            load_community_subgroups(core.clone(), Some(client.clone()), community.clone()).await;
            load_communities(core.clone(), Some(client)).await;
            core.emit(BackendEvent::Toast {
                message: "Group linked".to_owned(),
                is_error: false,
            });
        }
        Err(error) => {
            tracing::warn!(error = %error, "could not link group to community");
            core.error(
                Some(community),
                errors::friendly_action_error(
                    "Couldn't link the group. Try again.",
                    &error.to_string(),
                ),
            );
        }
    }
}

pub async fn unlink_community_subgroup(
    core: Arc<Core>,
    client: Option<Arc<Client>>,
    community: ChatId,
    subgroup: ChatId,
) {
    let Some(client) = client else {
        offline(&core, &community, "unlink the group");
        return;
    };
    let community = ChatId::new(core.canonical_str(community.as_str()));
    let subgroup = ChatId::new(core.canonical_str(subgroup.as_str()));
    let parent_jid = match jid_of(community.as_str()) {
        Ok(jid) => jid,
        Err(error) => {
            core.error(Some(community), error);
            return;
        }
    };
    let subgroup_jid = match jid_of(subgroup.as_str()) {
        Ok(jid) => jid,
        Err(error) => {
            core.error(Some(community), error);
            return;
        }
    };
    match client
        .community()
        .unlink_subgroups(
            parent_jid.clone(),
            std::slice::from_ref(&subgroup_jid),
            false,
        )
        .await
    {
        Ok(result) => {
            if let Some(failure) = result.failed_groups.first() {
                tracing::warn!(code = %failure.code, "could not unlink group from community");
                core.error(
                    Some(community),
                    errors::friendly_action_error(
                        "Couldn't unlink the group. Try again.",
                        &format!("code={}", failure.code),
                    ),
                );
                return;
            }
            if let Some(mut group) = core.get_group(&subgroup) {
                if group.linked_parent_id.as_ref() == Some(&community) {
                    group.linked_parent_id = None;
                }
                core.checked(core.store.upsert_group(&group));
                core.emit(BackendEvent::GroupInfoLoaded(group));
            }
            load_community_subgroups(core.clone(), Some(client.clone()), community.clone()).await;
            load_communities(core.clone(), Some(client)).await;
            core.emit(BackendEvent::Toast {
                message: "Group unlinked".to_owned(),
                is_error: false,
            });
        }
        Err(error) => {
            tracing::warn!(error = %error, "could not unlink group from community");
            core.error(
                Some(community),
                errors::friendly_action_error(
                    "Couldn't unlink the group. Try again.",
                    &error.to_string(),
                ),
            );
        }
    }
}

pub async fn join_community_subgroup(
    core: Arc<Core>,
    client: Option<Arc<Client>>,
    community: ChatId,
    subgroup: ChatId,
) {
    let Some(client) = client else {
        offline(&core, &community, "join the group");
        return;
    };
    let community = ChatId::new(core.canonical_str(community.as_str()));
    let subgroup = ChatId::new(core.canonical_str(subgroup.as_str()));
    let parent_jid = match jid_of(community.as_str()) {
        Ok(jid) => jid,
        Err(error) => {
            core.error(Some(community), error);
            return;
        }
    };
    let subgroup_jid = match jid_of(subgroup.as_str()) {
        Ok(jid) => jid,
        Err(error) => {
            core.error(Some(community), error);
            return;
        }
    };
    match client
        .community()
        .join_subgroup(parent_jid.clone(), subgroup_jid.clone())
        .await
    {
        Ok(meta) => {
            let chat = ChatId::new(core.canonical(&meta.id, None));
            let mut group = group_info_from_metadata(&core, &chat, &meta);
            if group.linked_parent_id.is_none() {
                group.linked_parent_id = Some(community.clone());
            }
            core.checked(core.store.upsert_group(&group));
            if core.lacks_chat(&chat) {
                core.add_joined_group(&chat, Some(group.subject.clone()), now());
            } else {
                core.rename_chat(&chat, &group.subject);
            }
            core.emit(BackendEvent::GroupInfoLoaded(group));
            load_community_subgroups(core.clone(), Some(client.clone()), community.clone()).await;
            load_communities(core.clone(), Some(client)).await;
            core.emit(BackendEvent::ChatStarted(chat));
            core.emit(BackendEvent::Toast {
                message: "Joined the group".to_owned(),
                is_error: false,
            });
        }
        Err(CommunityError::MembershipApprovalRequired(_)) => core.emit(BackendEvent::Toast {
            message: "Join request sent — waiting for admin approval".to_owned(),
            is_error: false,
        }),
        Err(error) => {
            tracing::warn!(error = %error, "could not join community subgroup");
            core.error(
                Some(community),
                errors::friendly_action_error(
                    "Couldn't join the group. Try again.",
                    &error.to_string(),
                ),
            );
        }
    }
}
