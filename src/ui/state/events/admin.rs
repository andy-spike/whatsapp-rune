use super::super::*;

#[allow(clippy::large_enum_variant)]
pub enum AdminEventOutcome {
    Handled(bool),
    Unhandled(BackendEvent),
}

pub fn handle_admin_event(state: &mut AppUiState, event: BackendEvent) -> AdminEventOutcome {
    let changed = match event {
            BackendEvent::GroupInvitePreviewLoaded(preview) => {
                let Some(dialog) = state.groups.join_group_dialog.as_mut() else {
                    return AdminEventOutcome::Handled(false);
                };
                dialog.phase = JoinGroupPhase::Preview { preview };
                true
            }
            BackendEvent::GroupJoinRequestPending { chat } => {
                let Some(dialog) = state.groups.join_group_dialog.as_mut() else {
                    return AdminEventOutcome::Handled(false);
                };
                let name = match &dialog.phase {
                    JoinGroupPhase::Preview { preview } => preview.subject.clone(),
                    _ => "this group".to_owned(),
                };
                dialog.phase = JoinGroupPhase::Pending { chat, name };
                true
            }
            BackendEvent::GroupJoinRequestCancelled { chat } => {
                if matches!(
                    state.groups.join_group_dialog.as_ref(),
                    Some(JoinGroupDialogState {
                        phase: JoinGroupPhase::Pending { chat: pending, .. },
                        ..
                    }) if pending == &chat
                ) {
                    state.groups.join_group_dialog.close();
                    return AdminEventOutcome::Handled(true);
                }
                false
            }
            BackendEvent::GroupReportedMessagesLoaded { chat, reports } => {
                let changed = state.groups.reported_messages.get(&chat) != Some(&reports);
                state.groups.reported_messages_loaded.insert(chat.clone());
                state.groups.reported_messages.insert(chat, reports);
                changed
            }
            BackendEvent::CommunityMembersLoaded { community, members } => {
                let changed =
                    state.communities.community_members.get(&community) != Some(&members);
                state.communities
                    .community_members
                    .insert(community.clone(), members);
                state.communities
                    .community_members_load
                    .insert(community.clone(), LoadState::Loaded);
                changed
                    && state
                        .communities
                        .members_dialog
                        .as_ref()
                        .is_some_and(|dialog| dialog.community == community)
            }
            BackendEvent::UsernameLookupFinished { username, outcome } => {
                match outcome {
                    UsernameLookupOutcome::Found { .. } => {
                        state.contacts.username_lookup = UsernameLookupPhase::Idle;
                    }
                    UsernameLookupOutcome::KeyRequired => {
                        let mut input = TextEdit::default();
                        input.focused = true;
                        state.contacts.username_key_input = input;
                        state.contacts.username_lookup = UsernameLookupPhase::KeyRequired {
                            username,
                            key_input: String::new(),
                        };
                    }
                    UsernameLookupOutcome::NotFound => {
                        state.contacts.username_lookup =
                            UsernameLookupPhase::NotFound { username };
                    }
                    UsernameLookupOutcome::Failed(message) => {
                        state.contacts.username_lookup = UsernameLookupPhase::Failed {
                            username,
                            message,
                        };
                    }
                }
                true
            }
            BackendEvent::AccountNoticesLoaded(notices) => state.apply_account_notices(notices),
            BackendEvent::StatusViewersLoaded { status_id, viewers } => {
                state.apply_status_viewers(status_id, viewers)
            }
            BackendEvent::StatusAudienceLoaded(sync) => state.apply_status_audience_loaded(sync),
            BackendEvent::ChannelInvitePreviewLoaded(preview) => {
                let Some(dialog) = state.channels.channel_join_dialog.as_mut() else {
                    return AdminEventOutcome::Handled(false);
                };
                dialog.phase = ChannelJoinPhase::Preview { preview };
                true
            }
            BackendEvent::ChannelFollowersLoaded { channel, followers } => {
                let changed = state.channels.channel_followers.get(&channel) != Some(&followers);
                state.channels
                    .channel_followers
                    .insert(channel.clone(), followers);
                state.channels
                    .channel_followers_load
                    .insert(channel.clone(), LoadState::Loaded);
                changed
            }
            BackendEvent::ChannelAdminInfoLoaded { channel, info } => {
                let changed = state.channels.channel_admin_info.get(&channel) != Some(&info);
                state.channels.channel_admin_info.insert(channel.clone(), info);
                state.channels
                    .channel_admin_info_load
                    .insert(channel.clone(), LoadState::Loaded);
                changed
            }
        other => return AdminEventOutcome::Unhandled(other),
    };
    AdminEventOutcome::Handled(changed)
}


#[allow(clippy::large_enum_variant)]
pub enum ComposerEventOutcome {
    Handled(bool),
    Unhandled(BackendEvent),
}

pub fn handle_composer_event(state: &mut AppUiState, event: BackendEvent) -> ComposerEventOutcome {
    let changed = match event {
        BackendEvent::LabeledMessagesLoaded {
            label_id,
            messages,
        } => {
            let messages = state.filter_labeled_messages(messages);
            let list_changed = state.label_messages_step(LabelMessagesEvent::Loaded {
                label_id: label_id.clone(),
                messages: messages.clone(),
            });
            let starred_changed = state.starred_step(StarredEvent::LabeledLoaded {
                label_id,
                messages,
            });
            list_changed || starred_changed
        }
        BackendEvent::DraftsLoaded(entries) => state.apply_drafts_loaded(entries),
        BackendEvent::ScheduleSendResult { chat, outcome } => {
            state.apply_schedule_result(chat, outcome)
        }
        BackendEvent::ScheduledMessagesLoaded(items) => {
            let changed = state.scheduled.items != items;
            state.scheduled.items = items;
            changed
        }
        BackendEvent::ChatThemesLoaded(entries) => {
            let next: HashMap<ChatId, ChatTheme> = entries
                .into_iter()
                .map(|entry| (entry.chat_id, entry.theme))
                .collect();
            let changed = state.chat_themes != next;
            state.chat_themes = next;
            changed
        }
        BackendEvent::ChatThemeUpdated { chat, theme } => match theme {
            Some(theme) => {
                if state.chat_themes.get(&chat) == Some(&theme) {
                    false
                } else {
                    state.chat_themes.insert(chat, theme);
                    true
                }
            }
            None => state.chat_themes.remove(&chat).is_some(),
        },
        _ => return ComposerEventOutcome::Unhandled(event),
    };
    ComposerEventOutcome::Handled(changed)
}
