use super::*;

pub fn newsletter_live_update(
    core: &Core,
    update: &whatsapp_rust::types::events::NewsletterLiveUpdate,
) -> Vec<Signal> {
    let channel = ChatId::new(update.newsletter_jid.to_non_ad_string());
    let mut cached = core.channel_posts(&channel);
    let posts = super::actions::apply_channel_live_update(&mut cached, &update.messages);
    if posts.is_empty() {
        return Vec::new();
    }
    core.set_channel_posts(&channel, cached);
    core.emit(BackendEvent::ChannelLiveUpdated { channel, posts });
    Vec::new()
}

pub fn chat_presence(core: &Core, update: &whatsapp_rust::types::events::ChatPresenceUpdate) {
    let source = &update.source;
    if source.is_from_me {
        return;
    }
    if let Some(alt) = source.sender_alt.as_ref() {
        if !source.is_group {
            core.learn(&source.chat, alt);
        }
        core.learn(&source.sender, alt);
    }
    let chat = if source.is_group {
        source.chat.to_non_ad_string()
    } else {
        core.canonical(&source.chat, source.sender_alt.as_ref())
    };
    let user = core.canonical(&source.sender, source.sender_alt.as_ref());
    let chat = ChatId::new(chat);
    let user = UserId::new(user);
    match update.state {
        ChatActivity::Typing => core.set_presence(&chat, &user, PresenceState::Composing),
        ChatActivity::RecordingAudio => core.set_presence(&chat, &user, PresenceState::Recording),
        _ => core.stopped_typing(&chat, &user),
    }
}

pub fn user_presence(core: &Core, update: &whatsapp_rust::types::events::PresenceUpdate) {
    let user = core.canonical(&update.from, None);
    let presence = match (&update.status, update.last_seen) {
        (PresenceStatus::Available, _) => PresenceState::Available,
        (_, Some(seen)) => PresenceState::LastSeen(seen.as_secs()),
        _ => PresenceState::Unavailable,
    };
    core.set_presence(
        &ChatId::new(user.as_str()),
        &UserId::new(user.as_str()),
        presence,
    );
}

pub fn handle_app_state_event(core: &Core, event: &Event) -> Vec<Signal> {
    match event {
        Event::PinUpdate(update) => core.set_flags(
            &chat_id(core, &update.jid),
            ChatFlags::pinned(update.action.pinned.unwrap_or(false)),
        ),
        Event::MuteUpdate(update) => core.set_flags(
            &chat_id(core, &update.jid),
            ChatFlags::muted(convert::muted_until(
                update.action.muted,
                update.action.mute_end_timestamp,
            )),
        ),
        Event::ArchiveUpdate(update) => core.set_flags(
            &chat_id(core, &update.jid),
            ChatFlags::archived(update.action.archived.unwrap_or(false)),
        ),
        Event::LockChatUpdate(update) => core.set_chat_locked(
            &chat_id(core, &update.jid),
            update.action.locked.unwrap_or(false),
        ),
        Event::FavoritesUpdate(update) => {
            let mut ids: Vec<ChatId> = Vec::new();
            for favorite in &update.action.favorites {
                let Some(raw) = favorite.id.as_deref() else {
                    continue;
                };
                if let Some(chat) = jid::canonical_chat(core, raw)
                    && !ids.contains(&chat)
                {
                    ids.push(chat);
                }
            }
            if core
                .checked(core.store.replace_favorite_chats(&ids))
                .is_some()
            {
                core.clear_deferred_favorites();
                core.refresh_all_chats();
            }
        }
        Event::QuickReplyUpdate(update) => {
            let action = &update.action;
            if action.deleted.unwrap_or(false) {
                if core
                    .checked(core.store.delete_quick_reply(&update.id))
                    .is_some()
                {
                    core.emit_quick_replies();
                }
            } else {
                let shortcut = action
                    .shortcut
                    .as_deref()
                    .map(str::trim)
                    .filter(|shortcut| !shortcut.is_empty());
                let message = action
                    .message
                    .as_deref()
                    .map(str::trim)
                    .filter(|message| !message.is_empty());
                if let (Some(shortcut), Some(message)) = (shortcut, message) {
                    let replies = core.quick_replies();
                    let previous = replies.iter().find(|reply| reply.id == update.id);
                    let reply = crate::domain::QuickReply {
                        id: update.id.clone(),
                        shortcut: shortcut.to_owned(),
                        message: message.to_owned(),
                        keywords: action.keywords.clone(),
                        count: action
                            .count
                            .or_else(|| previous.map(|reply| reply.count))
                            .unwrap_or(0),
                    };
                    if core
                        .checked(core.store.upsert_quick_reply(&reply))
                        .is_some()
                    {
                        core.emit_quick_replies();
                    }
                }
            }
        }
        Event::LabelEditUpdate(update) => {
            let action = &update.action;
            let deleted = action.deleted.unwrap_or(false);
            if deleted {
                if core
                    .checked(core.store.delete_label(&update.label_id))
                    .is_some()
                {
                    core.emit_labels();
                    core.refresh_all_chats();
                }
            } else if is_custom_label_action(action) {
                let existing = core
                    .labels()
                    .into_iter()
                    .find(|label| label.id == update.label_id);
                let label = ChatLabel {
                    id: update.label_id.clone(),
                    name: action
                        .name
                        .clone()
                        .filter(|name| !name.trim().is_empty())
                        .or_else(|| existing.as_ref().map(|label| label.name.clone()))
                        .unwrap_or_else(|| "List".to_owned()),
                    color: action
                        .color
                        .or_else(|| existing.as_ref().map(|label| label.color))
                        .unwrap_or(0),
                    order_index: action
                        .order_index
                        .or_else(|| existing.as_ref().map(|label| label.order_index))
                        .unwrap_or_else(|| {
                            core.labels()
                                .iter()
                                .map(|label| label.order_index)
                                .max()
                                .unwrap_or(-1)
                                .saturating_add(1)
                        }),
                };
                if core.checked(core.store.upsert_label(&label)).is_some() {
                    core.emit_labels();
                }
            }
        }
        Event::LabelAssociationUpdate(update) => {
            let chat = chat_id(core, &update.chat_jid);
            if core
                .checked(core.store.set_chat_label(
                    &chat,
                    &update.label_id,
                    update.action.labeled.unwrap_or(false),
                ))
                .is_some()
            {
                core.refresh_chat(&chat);
            }
        }
        Event::MessageLabelAssociationUpdate(update) => {
            let chat = chat_id(core, &update.chat_jid);
            let id = MessageId::new(update.message_id.as_str());
            let labeled = update.action.labeled.unwrap_or(false);
            match core.checked(core.store.get_message(&chat, &id)) {
                Some(Some(_)) => {
                    if core.checked(core.store.set_message_label(
                        &chat,
                        &id,
                        &update.label_id,
                        labeled,
                    )) == Some(true)
                    {
                        core.emit_message(&chat, &id);
                    }
                }
                Some(None) => {
                    let author = app_state_author(core, &chat, true, None);
                    let ts = update
                        .action_timestamp
                        .unwrap_or(update.timestamp)
                        .as_secs();
                    stage_pending_mutation(
                        core,
                        &chat,
                        &id,
                        &author,
                        ts,
                        PendingMutationKind::MessageLabel {
                            label_id: update.label_id.clone(),
                            labeled,
                        },
                    );
                }
                None => {}
            }
        }
        Event::ChatThemeUpdate(update) => {
            let chat = chat_id(core, &update.chat);
            let timestamp_ms = update
                .setting_timestamp_ms
                .unwrap_or_else(|| update.timestamp.as_secs().saturating_mul(1000));
            if update.clear_theme || update.theme.is_none() {
                if update.setting_timestamp_ms.is_none() && !update.clear_theme {
                    return Vec::new();
                }
                if update.clear_theme
                    && core
                        .checked(core.store.clear_chat_theme(&chat, timestamp_ms))
                        .is_some()
                {
                    core.emit(BackendEvent::ChatThemeUpdated { chat, theme: None });
                }
            } else if let Some(theme) = &update.theme {
                let converted = actions::convert_wire_theme(theme, timestamp_ms);
                if core
                    .checked(core.store.set_chat_theme(&chat, &converted))
                    .is_some()
                {
                    core.emit(BackendEvent::ChatThemeUpdated {
                        chat,
                        theme: Some(converted),
                    });
                }
            }
        }
        Event::MarkChatAsReadUpdate(update) => {
            let chat = core.resolve_merged(&chat_id(core, &update.jid));
            let read = update.action.read.unwrap_or(true);
            let range_ts = update
                .action
                .message_range
                .as_option()
                .and_then(|range| range.last_message_timestamp)
                .and_then(|ts| normalize_secs(ts.max(0) as u64))
                .unwrap_or_else(|| {
                    update
                        .action_timestamp
                        .unwrap_or(update.timestamp)
                        .as_secs()
                });
            let updated = {
                let _guard = super::core::lock(&core.writes);
                if read {
                    if range_ts > 0 {
                        core.record_read_inclusive(&chat, range_ts);
                        core.checked(core.store.mark_incoming_read_up_to(&chat, range_ts));
                    } else {
                        core.checked(core.store.mark_incoming_read(&chat));
                    }
                    let remaining = if range_ts > 0 {
                        core.checked(core.store.count_unread_incoming_after(&chat, range_ts))
                    } else {
                        None
                    };
                    if let Some(mut summary) = core.get_chat(&chat) {
                        let clears_all = range_ts == 0 || range_ts >= summary.last_message_ts;
                        let next = if clears_all {
                            0
                        } else {
                            remaining.unwrap_or(summary.unread_count)
                        };
                        if clears_all || next == 0 {
                            let _ = core.checked(core.store.set_marked_unread(&chat, false));
                        }
                        if summary.unread_count != next {
                            summary.unread_count = next;
                            core.checked(core.store.upsert_chat(&summary))
                                .map(|()| summary)
                        } else {
                            None
                        }
                    } else {
                        None
                    }
                } else if let Some(mut summary) = core.get_chat(&chat)
                    && (range_ts == 0 || range_ts >= summary.last_message_ts)
                {
                    let next = summary.unread_count.max(1);
                    let _ = core.checked(core.store.set_marked_unread(&chat, true));
                    if summary.unread_count != next {
                        summary.unread_count = next;
                        core.checked(core.store.upsert_chat(&summary))
                            .map(|()| summary)
                    } else {
                        None
                    }
                } else {
                    None
                }
            };
            if let Some(summary) = updated {
                core.emit_chat(summary);
            }
        }
        Event::StarUpdate(update) => {
            let chat = chat_id(core, &update.chat_jid);
            let id = MessageId::new(update.message_id.as_str());
            let starred = update.action.starred.unwrap_or(false);
            match core.checked(core.store.set_starred(&chat, &id, starred)) {
                Some(true) => core.emit_message(&chat, &id),
                Some(false) => {
                    let author = app_state_author(
                        core,
                        &chat,
                        update.from_me,
                        update.participant_jid.as_ref(),
                    );
                    let ts = update
                        .action_timestamp
                        .unwrap_or(update.timestamp)
                        .as_secs();
                    stage_pending_mutation(
                        core,
                        &chat,
                        &id,
                        &author,
                        ts,
                        PendingMutationKind::Star { starred },
                    );
                }
                None => {}
            }
        }
        Event::DeleteMessageForMeUpdate(update) => {
            let chat = chat_id(core, &update.chat_jid);
            let id = MessageId::new(update.message_id.as_str());
            match core.checked(core.store.get_message(&chat, &id)) {
                Some(Some(_)) => remove_message(core, &chat, &id),
                Some(None) => {
                    let author = app_state_author(
                        core,
                        &chat,
                        update.from_me,
                        update.participant_jid.as_ref(),
                    );
                    let ts = update
                        .action_timestamp
                        .unwrap_or(update.timestamp)
                        .as_secs();
                    stage_pending_mutation(
                        core,
                        &chat,
                        &id,
                        &author,
                        ts,
                        PendingMutationKind::DeleteForMe,
                    );
                }
                None => {}
            }
        }
        Event::DeleteChatUpdate(update) => {
            let at = update
                .action
                .message_range
                .as_option()
                .and_then(|r| r.last_message_timestamp)
                .and_then(|ts| normalize_secs(ts.max(0) as u64))
                .unwrap_or_else(|| {
                    update
                        .action_timestamp
                        .unwrap_or(update.timestamp)
                        .as_secs()
                });
            remove_chat(core, &chat_id(core, &update.jid), at, false, true);
        }
        Event::ClearChatUpdate(update) => {
            let at = update
                .action
                .message_range
                .as_option()
                .and_then(|r| r.last_message_timestamp)
                .and_then(|ts| normalize_secs(ts.max(0) as u64))
                .unwrap_or_else(|| {
                    update
                        .action_timestamp
                        .unwrap_or(update.timestamp)
                        .as_secs()
                });
            remove_chat(
                core,
                &chat_id(core, &update.jid),
                at,
                true,
                update.delete_starred,
            );
        }
        Event::ContactUpdate(update) => {
            let alias = |value: &Option<String>| value.as_deref().and_then(jid::parse);
            for other in [alias(&update.action.lid_jid), alias(&update.action.pn_jid)]
                .into_iter()
                .flatten()
            {
                core.learn(&update.jid, &other);
            }
            let user = core.canonical(&update.jid, alias(&update.action.pn_jid).as_ref());
            let name = update
                .action
                .full_name
                .as_deref()
                .or(update.action.first_name.as_deref());
            core.update_contact(&user, name, None);
        }
        Event::ContactRemoved(update) => {
            core.forget_contact_name(&chat_id(core, &update.jid).0);
        }
        Event::ContactNumberChanged(update) => {
            for (pn, lid) in [
                (&update.old_jid, update.old_lid.as_ref()),
                (&update.new_jid, update.new_lid.as_ref()),
            ] {
                if let Some(lid) = lid {
                    core.learn(pn, lid);
                }
            }
            core.move_number(
                &chat_id(core, &update.old_jid),
                &chat_id(core, &update.new_jid),
            );
        }
        Event::OfflineSyncInterrupted(update) => {
            tracing::warn!(
                total = update.total,
                delivered = update.delivered,
                "the offline message backlog was interrupted; the rest arrives after reconnecting"
            );
        }
        Event::AppStateSyncFailed(update) => {
            tracing::warn!(
                fatal = update.fatal.len(),
                retryable = update.retryable.len(),
                skipped = update.skipped.len(),
                "syncing chat settings with the phone failed"
            );
            if !update.fatal.is_empty() {
                core.error(
                    None,
                    "Some chat settings (pins, mutes, archives, stars) couldn't sync with your phone",
                );
            }
        }
        Event::DisableLinkPreviewsUpdate(update) => {
            core.update_settings(|settings| {
                let changed = settings.disable_link_previews != update.previews_disabled;
                settings.disable_link_previews = update.previews_disabled;
                changed
            });
        }
        Event::UnarchiveChatsSettingUpdate(update) => {
            let keep_archived = !update.unarchive_chats;
            core.update_settings(|settings| {
                let changed = settings.keep_chats_archived != keep_archived;
                settings.keep_chats_archived = keep_archived;
                changed
            });
        }
        Event::FavoriteStickerUpdate(update) => {
            let favorite = update.action.is_favorite.unwrap_or(false);
            let timestamp = update.timestamp.as_secs();
            let filehash = update.filehash.clone();
            let width = update.action.width;
            let height = update.action.height;
            let has_path = core
                .sticker_entries()
                .iter()
                .any(|entry| entry.filehash == filehash && !entry.path.as_os_str().is_empty());
            let path = if favorite && !has_path {
                find_local_sticker(core, &filehash)
            } else {
                None
            };
            core.update_sticker_catalog(|catalog| {
                catalog.set_favorite(&filehash, favorite, timestamp, path, width, height)
            });
        }
        Event::RemoveRecentStickerUpdate(update) => {
            let cutoff = update.action.last_sticker_sent_ts.map(sync_ts_to_secs);
            let filehash = update.filehash.clone();
            core.update_sticker_catalog(|catalog| catalog.remove_recent(&filehash, cutoff));
        }
        Event::ContactUpdated(update) => {
            let user = core.canonical(&update.jid, None);
            let chat = ChatId::new(user.clone());
            core.set_presence(
                &chat,
                &UserId::new(user.clone()),
                PresenceState::Unavailable,
            );
            return vec![Signal::RefreshAvatar { chat, removed: false }];
        }
        Event::UserAboutUpdate(update) => {
            let user = core.canonical(&update.jid, None);
            core.set_contact_about(&user, Some(update.status.as_str()));
        }
        Event::SelfPushNameUpdated(update) => {
            let own = core.own();
            let id = own.id();
            if !id.is_empty() {
                super::actions::apply_own_push_name(core, &UserId::new(id), &update.new_name);
                super::actions::emit_own_profile(core, None);
            }
        }
        Event::IdentityChange(update) if !update.implicit => {
            let user = core.canonical(&update.user, update.lid_user.as_ref());
            return vec![Signal::RefreshAvatar {
                chat: ChatId::new(user),
                removed: false,
            }];
        }
        Event::DisappearingModeChanged(update) => {
            let user = UserId::new(core.canonical(&update.from, None));
            let setting_ts = update.setting_timestamp.as_secs();
            let _ = core.checked(core.store.set_contact_disappearing_default(&user, update.duration, setting_ts));
            if core.own().is(user.as_str())
                && let Some((duration, _)) = core.checked(core.store.get_contact_disappearing_default(&user)).flatten()
            {
                core.set_default_disappearing_secs(duration);
            }
        }
        Event::ClientExpirationChanged(update) => {
            tracing::warn!(expires_at = ?update.expires_at, withdrawn = update.withdrawn, version = ?update.version, "client build expiration changed");
        }
        Event::StreamError(error) => tracing::warn!(code = %error.code, "received a stream error"),
        Event::OfflineSyncPreview(preview) => {
            tracing::debug!(total = preview.total, messages = preview.messages, receipts = preview.receipts, calls = preview.calls, "offline sync preview received");
        }
        Event::FullHistorySyncOnDemandResponse(response) => {
            tracing::debug!(request_id = ?response.request_id, stanza_id = ?response.stanza_id, has_code = response.response_code.is_some(), "history sync on demand response received");
        }
        Event::LabelSublistUpdate(update) => {
            tracing::debug!(predefined_id = update.predefined_id, "label sublist update received");
        }
        Event::CompanionCodeRequest(_) => tracing::debug!("companion code request ignored by this client"),
        Event::NoteEditUpdate(_) | Event::ChatAssignmentUpdate(_) | Event::DeviceAgentUpdate(_) => {
            tracing::debug!("business event ignored by this client");
        }
        Event::UserStatusMuteUpdate(update) => {
            let user = UserId::new(core.canonical(&update.jid, None));
            let muted = update.action.muted.unwrap_or(false);
            if core
                .checked(core.store.set_status_muted(&user, muted))
                .is_some()
            {
                super::actions::load_statuses(core);
            }
        }
        Event::StatusPrivacyUpdate(update) => {
            let sync = status_audience_sync_from_action(core, &update.action);
            core.emit(BackendEvent::StatusAudienceLoaded(sync));
        }
        Event::UsernameSet(update) => {
            let user = core.canonical(&update.lid, None);
            let username = update.username.trim();
            if !username.is_empty()
                && let Some(contact) = update_contact_locked(core, &user, |old| {
                    let mut contact = old.unwrap_or_else(|| blank_contact(&user));
                    contact.username = Some(username.to_owned());
                    Some(contact)
                })
            {
                core.emit(BackendEvent::ContactInfoLoaded(contact));
            }
        }
        Event::UsernameDelete(update) => {
            let user = core.canonical(&update.lid, None);
            let display_name = update.display_name.as_deref().map(str::trim).filter(|name| !name.is_empty()).map(str::to_owned);
            if let Some(contact) = update_contact_locked(core, &user, |old| {
                if old.is_none() && display_name.is_none() {
                    return None;
                }
                let mut contact = old.unwrap_or_else(|| blank_contact(&user));
                contact.username = None;
                if contact.push_name.is_none() {
                    contact.push_name = display_name;
                }
                Some(contact)
            }) {
                let title = contact.display_name();
                core.emit(BackendEvent::ContactInfoLoaded(contact));
                core.rename_chat(&ChatId::new(user), &title);
            }
        }
        Event::OwnUsernameUpdate(update) => handle_own_username_update(core, update),
        Event::ReachoutTimelockUpdate(update) => match update.state.is_active {
            Some(true) => {
                let ends = update.state.time_enforcement_ends.as_deref().map(str::trim).filter(|value| !value.is_empty());
                let detail = match ends {
                    Some(ends) => format!("WhatsApp temporarily restricted messaging new contacts on this account until {ends}."),
                    None => "WhatsApp temporarily restricted messaging new contacts on this account.".to_owned(),
                };
                core.emit(BackendEvent::ReachoutTimelockUpdated { active: true, detail: Some(detail) });
            }
            Some(false) => core.emit(BackendEvent::ReachoutTimelockUpdated { active: false, detail: None }),
            None => tracing::debug!("reachout timelock update carried no active state"),
        },
        Event::EncDecryptFailed(_) => {
            tracing::warn!("failed to decrypt encrypted message payload");
        }
        _ => {}
    }
    Vec::new()
}

fn handle_own_username_update(
    core: &Core,
    update: &whatsapp_rust::types::events::OwnUsernameUpdate,
) {
    let Some(info) = &update.info else {
        tracing::debug!("own username update carried no settings payload");
        return;
    };
    let next_username = if info.context.as_deref() == Some("REVOKED") {
        None
    } else {
        info.username
            .as_deref()
            .map(str::trim)
            .filter(|name| !name.is_empty())
            .map(str::to_owned)
    };
    let own = core.own();
    let user = if !own.id().is_empty() { own.id() } else { core.canonical(&update.lid, None) };
    if user.is_empty() {
        return;
    }
    core.set_own_username(next_username.clone());
    if let Some(contact) = update_contact_locked(core, &user, |old| {
        let mut contact = old.unwrap_or_else(|| blank_contact(&user));
        contact.username = next_username;
        Some(contact)
    }) {
        core.emit(BackendEvent::ContactInfoLoaded(contact));
    }
    super::actions::emit_own_profile(core, None);
}

fn update_contact_locked(
    core: &Core,
    user: &str,
    change: impl FnOnce(Option<crate::domain::ContactInfo>) -> Option<crate::domain::ContactInfo>,
) -> Option<crate::domain::ContactInfo> {
    let _guard = super::core::lock(&core.writes);
    let contact = change(core.contact(user))?;
    core.checked(core.store.upsert_contact(&contact)).map(|()| contact)
}

fn blank_contact(user: &str) -> crate::domain::ContactInfo {
    crate::domain::ContactInfo {
        id: UserId::new(user),
        name: None,
        push_name: None,
        phone: jid::phone_of(user),
        about: None,
        avatar_path: None,
        username: None,
    }
}

pub fn status_audience_sync_from_action(
    core: &Core,
    action: &wa::sync_action_value::StatusPrivacyAction,
) -> crate::domain::StatusAudienceSync {
    use crate::domain::{StatusAudience, StatusAudienceMode, StatusAudienceSync};
    use wa::sync_action_value::status_privacy_action::StatusDistributionMode as Mode;

    let mode = match action.mode.and_then(|value| value.as_known()) {
        Some(Mode::CONTACTS) => StatusAudienceMode::Contacts,
        Some(Mode::DENY_LIST) => StatusAudienceMode::ContactsExcept,
        Some(Mode::ALLOW_LIST | Mode::CLOSE_FRIENDS | Mode::CUSTOM_LIST) => {
            StatusAudienceMode::OnlyWith
        }
        Some(_) | None => return StatusAudienceSync::Unknown,
    };
    let mut users: Vec<UserId> = Vec::new();
    let custom_jids = action
        .custom_lists
        .iter()
        .filter(|list| list.is_selected.unwrap_or(false))
        .flat_map(|list| list.user_jid.iter());
    for raw in action.user_jid.iter().chain(custom_jids) {
        let Some(parsed) = jid::parse(raw).filter(|parsed| {
            !parsed.is_group()
                && !parsed.is_status_broadcast()
                && !parsed.is_broadcast_list()
                && !parsed.is_newsletter()
        }) else {
            continue;
        };
        let user = UserId::new(core.canonical_str(&parsed.to_non_ad_string()));
        if !users.contains(&user) {
            users.push(user);
        }
    }
    StatusAudienceSync::Known(StatusAudience { mode, users })
}

fn app_state_author(core: &Core, chat: &ChatId, from_me: bool, participant: Option<&Jid>) -> Author {
    let id = if from_me {
        core.own().id()
    } else {
        participant
            .map(|jid| core.canonical(jid, None))
            .unwrap_or_else(|| chat.0.clone())
    };
    Author { id, from_me }
}

pub fn is_custom_label_action(
    action: &whatsapp_rust::prelude::wa::sync_action_value::LabelEditAction,
) -> bool {
    match action.r#type {
        Some(
            whatsapp_rust::prelude::wa::sync_action_value::label_edit_action::ListType::CUSTOM,
        ) => true,
        Some(whatsapp_rust::prelude::wa::sync_action_value::label_edit_action::ListType::NONE) => {
            action.predefined_id.is_none()
        }
        Some(_) => false,
        None => action.predefined_id.is_none(),
    }
}

pub fn sync_ts_to_secs(raw: i64) -> i64 {
    if raw >= 100_000_000_000 {
        raw / 1000
    } else {
        raw
    }
}

pub fn find_local_sticker(core: &Core, filehash: &str) -> Option<PathBuf> {
    pub fn scan(dir: &Path, filehash: &str) -> Option<PathBuf> {
        let entries = std::fs::read_dir(dir).ok()?;
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                if let Some(found) = scan(&path, filehash) {
                    return Some(found);
                }
            } else if path
                .extension()
                .and_then(|extension| extension.to_str())
                .is_some_and(|extension| extension.eq_ignore_ascii_case("webp"))
                && crate::media::sticker_filehash_of_path(&path).as_deref() == Some(filehash)
            {
                return Some(path);
            }
        }
        None
    }
    scan(&core.media_dir, filehash).or_else(|| {
        scan(
            &core.cache_dir.join(crate::media::stickers::STICKERS_DIR),
            filehash,
        )
    })
}
