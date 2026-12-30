use super::*;

pub const GROUP_INVITE_TIMEOUT: Duration = Duration::from_secs(20);

pub fn group_invite_preview_from_metadata(
    code: &str,
    meta: &whatsapp_rust::GroupMetadata,
) -> GroupInvitePreview {
    let participant_count = meta
        .participant_count
        .unwrap_or(meta.participants.len().min(u32::MAX as usize) as u32);
    GroupInvitePreview {
        code: code.to_owned(),
        subject: meta
            .subject
            .clone()
            .map(|subject| subject.trim().to_owned())
            .filter(|subject| !subject.is_empty())
            .unwrap_or_else(|| "WhatsApp group".to_owned()),
        description: meta.description.clone(),
        participant_count,
        created_at: meta.creation_time.map(|time| time.min(i64::MAX as u64) as i64),
    }
}

pub async fn preview_group_invite(
    core: Arc<Core>,
    client: Option<Arc<Client>>,
    code_or_url: String,
) {
    let Some(code) = parse_group_invite_code(&code_or_url) else {
        core.error(None, "Enter a valid WhatsApp group invite link or code");
        return;
    };
    let Some(client) = client else {
        core.error(
            None,
            errors::friendly_action_error(
                "Couldn't preview the group invite. Try again.",
                NOT_CONNECTED,
            ),
        );
        return;
    };
    match tokio::time::timeout(
        GROUP_INVITE_TIMEOUT,
        client.groups().get_invite_info(&code),
    )
    .await
    {
        Ok(Ok(meta)) => {
            let preview = group_invite_preview_from_metadata(&code, &meta);
            core.emit(BackendEvent::GroupInvitePreviewLoaded(preview));
        }
        Ok(Err(error)) => {
            tracing::warn!(error = %error, "could not preview group invite");
            core.error(
                None,
                errors::friendly_action_error(
                    "Couldn't open that group invite. It may have expired.",
                    &error.to_string(),
                ),
            );
        }
        Err(_) => {
            tracing::warn!("previewing group invite timed out");
            core.error(
                None,
                errors::friendly_action_error(
                    "Couldn't open that group invite. It may have expired.",
                    "timed out",
                ),
            );
        }
    }
}

pub fn mark_join_request_pending(core: &Core, chat: &ChatId) {
    update_group_cache(core, chat, |group| group.join_request_pending = true);
    core.emit(BackendEvent::GroupJoinRequestPending { chat: chat.clone() });
}

pub async fn cancel_join_request(core: Arc<Core>, client: Option<Arc<Client>>, chat: ChatId) {
    let Some(client) = client else {
        offline(&core, &chat, "cancel the join request");
        return;
    };
    let address = match jid_of(chat.as_str()) {
        Ok(address) => address,
        Err(error) => {
            core.error(Some(chat), error);
            return;
        }
    };
    let own = core.own();
    let Some(own_jid) = own
        .pn
        .as_deref()
        .or(own.lid.as_deref())
        .and_then(jid::parse)
    else {
        core.error(
            Some(chat),
            errors::friendly_action_error(
                "Couldn't cancel the join request. Try again.",
                NOT_CONNECTED,
            ),
        );
        return;
    };
    match client
        .groups()
        .cancel_membership_requests(address, std::slice::from_ref(&own_jid))
        .await
    {
        Ok(responses) => {
            let failures = participant_errors(&responses);
            if failures.is_empty() {
                update_group_cache(&core, &chat, |group| group.join_request_pending = false);
                core.emit(BackendEvent::GroupJoinRequestCancelled { chat });
                core.emit(BackendEvent::Toast {
                    message: "Join request cancelled".to_owned(),
                    is_error: false,
                });
            } else {
                let raw = failures.join(", ");
                tracing::warn!(failures = %raw, "could not cancel join request");
                core.error(
                    Some(chat),
                    errors::friendly_action_error(
                        "Couldn't cancel the join request. Try again.",
                        &raw,
                    ),
                );
            }
        }
        Err(error) => {
            tracing::warn!(error = %error, "could not cancel join request");
            core.error(
                Some(chat),
                errors::friendly_action_error(
                    "Couldn't cancel the join request. Try again.",
                    &error.to_string(),
                ),
            );
        }
    }
}

pub async fn set_group_member_label(
    core: Arc<Core>,
    client: Option<Arc<Client>>,
    chat: ChatId,
    label: String,
) {
    let label = label.trim().to_owned();
    let Some(client) = client else {
        offline(&core, &chat, "update your group label");
        return;
    };
    let address = match jid_of(chat.as_str()) {
        Ok(address) => address,
        Err(error) => {
            core.error(Some(chat), error);
            return;
        }
    };
    match client.groups().update_member_label(address, label.clone()).await {
        Ok(()) => {
            let stored = (!label.is_empty()).then_some(label);
            let own = core.own();
            update_group_cache(&core, &chat, |group| {
                if let Some(participant) = group
                    .participants
                    .iter_mut()
                    .find(|participant| own.is(participant.id.as_str()))
                {
                    participant.label = stored.clone();
                }
            });
            core.emit(BackendEvent::Toast {
                message: if stored.is_some() {
                    "Group label updated".to_owned()
                } else {
                    "Group label removed".to_owned()
                },
                is_error: false,
            });
        }
        Err(error) => {
            tracing::warn!(error = %error, "could not update group member label");
            core.error(
                Some(chat),
                errors::friendly_action_error(
                    "Couldn't update your group label. Try again.",
                    &error.to_string(),
                ),
            );
        }
    }
}

pub async fn set_group_member_link_mode(
    core: Arc<Core>,
    client: Option<Arc<Client>>,
    chat: ChatId,
    all_members: bool,
) {
    let Some(client) = client else {
        offline(&core, &chat, "change who can share the invite link");
        return;
    };
    let address = match jid_of(chat.as_str()) {
        Ok(address) => address,
        Err(error) => {
            core.error(Some(chat), error);
            return;
        }
    };
    let mode = if all_members {
        MemberLinkMode::AllMemberLink
    } else {
        MemberLinkMode::AdminLink
    };
    match client.groups().set_member_link_mode(&address, mode).await {
        Ok(()) => {
            update_group_cache(&core, &chat, |group| group.member_link_mode_all = all_members);
            core.emit(BackendEvent::Toast {
                message: "Invite link sharing updated".to_owned(),
                is_error: false,
            });
        }
        Err(error) => {
            tracing::warn!(error = %error, "could not change group invite link mode");
            core.error(
                Some(chat),
                errors::friendly_action_error(
                    "Couldn't change who can share the invite link. Try again.",
                    &error.to_string(),
                ),
            );
        }
    }
}

pub async fn set_group_member_share_history_mode(
    core: Arc<Core>,
    client: Option<Arc<Client>>,
    chat: ChatId,
    all_members: bool,
) {
    let Some(client) = client else {
        offline(&core, &chat, "change who can share history");
        return;
    };
    let address = match jid_of(chat.as_str()) {
        Ok(address) => address,
        Err(error) => {
            core.error(Some(chat), error);
            return;
        }
    };
    let mode = if all_members {
        MemberShareHistoryMode::AllMemberShare
    } else {
        MemberShareHistoryMode::AdminShare
    };
    match client
        .groups()
        .set_member_share_history_mode(&address, mode)
        .await
    {
        Ok(()) => {
            update_group_cache(&core, &chat, |group| {
                group.member_share_history_all = all_members;
            });
            core.emit(BackendEvent::Toast {
                message: "History sharing updated".to_owned(),
                is_error: false,
            });
        }
        Err(error) => {
            tracing::warn!(error = %error, "could not change who can share history");
            core.error(
                Some(chat),
                errors::friendly_action_error(
                    "Couldn't change who can share history. Try again.",
                    &error.to_string(),
                ),
            );
        }
    }
}

pub async fn set_group_limit_sharing(
    core: Arc<Core>,
    client: Option<Arc<Client>>,
    chat: ChatId,
    enabled: bool,
) {
    let Some(client) = client else {
        offline(&core, &chat, "change advanced chat privacy");
        return;
    };
    let address = match jid_of(chat.as_str()) {
        Ok(address) => address,
        Err(error) => {
            core.error(Some(chat), error);
            return;
        }
    };
    match client.groups().set_limit_sharing(&address, enabled).await {
        Ok(()) => {
            update_group_cache(&core, &chat, |group| group.limit_sharing = enabled);
            core.emit(BackendEvent::Toast {
                message: if enabled {
                    "Advanced chat privacy turned on".to_owned()
                } else {
                    "Advanced chat privacy turned off".to_owned()
                },
                is_error: false,
            });
        }
        Err(error) => {
            tracing::warn!(error = %error, "could not change group limit sharing");
            core.error(
                Some(chat),
                errors::friendly_action_error(
                    "Couldn't change advanced chat privacy. Try again.",
                    &error.to_string(),
                ),
            );
        }
    }
}

pub async fn set_group_allow_admin_reports(
    core: Arc<Core>,
    client: Option<Arc<Client>>,
    chat: ChatId,
    allow: bool,
) {
    let Some(client) = client else {
        offline(&core, &chat, "change admin reports");
        return;
    };
    let address = match jid_of(chat.as_str()) {
        Ok(address) => address,
        Err(error) => {
            core.error(Some(chat), error);
            return;
        }
    };
    match client.groups().set_allow_admin_reports(address, allow).await {
        Ok(()) => {
            update_group_cache(&core, &chat, |group| group.allow_admin_reports = allow);
            core.emit(BackendEvent::Toast {
                message: if allow {
                    "Members can report messages to admins".to_owned()
                } else {
                    "Admin reports turned off".to_owned()
                },
                is_error: false,
            });
        }
        Err(error) => {
            tracing::warn!(error = %error, "could not change group admin reports");
            core.error(
                Some(chat),
                errors::friendly_action_error(
                    "Couldn't change admin reports. Try again.",
                    &error.to_string(),
                ),
            );
        }
    }
}

pub async fn add_group_participants_with_history(
    core: Arc<Core>,
    client: Option<Arc<Client>>,
    chat: ChatId,
    users: Vec<UserId>,
) {
    if users.is_empty() {
        return;
    }
    let Some(client) = client else {
        offline(&core, &chat, "add participants");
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
    let history = group_history_messages(&core, &chat);
    match client
        .groups()
        .add_participants_with_history(address, &jids, &jids, &history)
        .await
    {
        Ok(GroupHistoryAddResult {
            participants,
            history_share,
            ..
        }) => {
            let failures = participant_errors(&participants);
            let added: Vec<UserId> = users
                .into_iter()
                .filter(|user| !failures.iter().any(|failure| failure.starts_with(user.as_str())))
                .collect();
            update_group_cache(&core, &chat, |group| {
                for user in &added {
                    if !group.participants.iter().any(|p| &p.id == user) {
                        group.participants.push(GroupParticipant {
                            id: user.clone(),
                            name: Some(core.name_of(user.as_str())),
                            is_admin: false,
                            is_super_admin: false,
                            wire: None,
                            label: None,
                        });
                    }
                }
            });
            if !failures.is_empty() {
                let raw = failures.join(", ");
                tracing::warn!(failures = %raw, "adding participants with history reported failures");
                core.error(
                    Some(chat),
                    errors::friendly_action_error(
                        "Couldn't add all participants. Try again.",
                        &raw,
                    ),
                );
            }
            let message = history_share_label(&history_share);
            core.emit(BackendEvent::Toast {
                message,
                is_error: false,
            });
        }
        Err(error) => {
            tracing::warn!(error = %error, "could not add participants with history");
            core.error(
                Some(chat),
                errors::friendly_action_error(
                    "Couldn't add participants. Try again.",
                    &error.to_string(),
                ),
            );
        }
    }
}

pub async fn report_message_to_admins(
    core: Arc<Core>,
    client: Option<Arc<Client>>,
    chat: ChatId,
    message_id: MessageId,
) {
    let Some(client) = client else {
        offline(&core, &chat, "report the message to admins");
        return;
    };
    let address = match jid_of(chat.as_str()) {
        Ok(address) => address,
        Err(error) => {
            core.error(Some(chat), error);
            return;
        }
    };
    match client
        .groups()
        .report_messages_to_admins(address, std::slice::from_ref(&message_id.0))
        .await
    {
        Ok(()) => core.emit(BackendEvent::Toast {
            message: "Reported to group admins".to_owned(),
            is_error: false,
        }),
        Err(error) => {
            tracing::warn!(error = %error, "could not report message to group admins");
            core.error(
                Some(chat),
                errors::friendly_action_error(
                    "Couldn't report the message. Try again.",
                    &error.to_string(),
                ),
            );
        }
    }
}

pub fn reported_messages_from_wire(
    core: &Core,
    chat: &ChatId,
    reports: &whatsapp_rust::ReportedGroupMessages,
) -> Vec<ReportedGroupMessageEntry> {
    reports
        .reports
        .iter()
        .map(|report| {
            let id = MessageId::new(report.message_id.clone());
            let message = core.get_message(chat, &id);
            let reporters = report
                .reporters
                .iter()
                .map(|reporter| {
                    let id = core.canonical(&reporter.jid, reporter.phone_number.as_ref());
                    core.name_of(&id)
                })
                .collect();
            ReportedGroupMessageEntry {
                preview: message.as_ref().map(|message| message.preview()),
                timestamp: message.map(|message| message.timestamp),
                message_id: report.message_id.clone(),
                reporters,
            }
        })
        .collect()
}

pub async fn fetch_reported_messages(core: Arc<Core>, client: Option<Arc<Client>>, chat: ChatId) {
    let Some(client) = client else {
        offline(&core, &chat, "load reported messages");
        return;
    };
    let address = match jid_of(chat.as_str()) {
        Ok(address) => address,
        Err(error) => {
            core.error(Some(chat), error);
            return;
        }
    };
    match client.groups().get_reported_messages(address).await {
        Ok(reports) => {
            let entries = reported_messages_from_wire(&core, &chat, &reports);
            core.emit(BackendEvent::GroupReportedMessagesLoaded {
                chat,
                reports: entries,
            });
        }
        Err(error) => {
            tracing::warn!(error = %error, "could not load reported messages");
            core.error(
                Some(chat),
                errors::friendly_action_error(
                    "Couldn't load reported messages. Try again.",
                    &error.to_string(),
                ),
            );
        }
    }
}

pub const GROUP_HISTORY_MESSAGE_LIMIT: usize = 100;

pub fn history_message_info(
    chat: &ChatId,
    message: &MessageItem,
    participant_wire: Option<&str>,
) -> Option<wa::WebMessageInfo> {
    if message.deleted || message.view_once || message.ephemeral_expiration > 0 {
        return None;
    }
    if message.outgoing
        && !matches!(
            message.receipt,
            ReceiptState::Sent | ReceiptState::Delivered | ReceiptState::Read
        )
    {
        return None;
    }
    let MessageKind::Text(text) = &message.kind else {
        return None;
    };
    if text.trim().is_empty() || message.timestamp <= 0 {
        return None;
    }
    let remote = jid_of(chat.as_str()).ok()?;
    let mut key = wa::MessageKey::default();
    key.remote_jid = Some(remote.to_string());
    key.id = Some(message.id.0.clone());
    key.from_me = Some(message.outgoing);
    if !message.outgoing {
        let participant = participant_wire
            .filter(|wire| !wire.trim().is_empty())
            .unwrap_or(message.sender_id.0.as_str());
        key.participant = Some(participant.to_owned());
    }
    let mut body = wa::Message::default();
    body.conversation = Some(text.clone());
    let mut info = wa::WebMessageInfo::default();
    info.key = MessageField::some(key);
    info.message = MessageField::some(body);
    info.message_timestamp = u64::try_from(message.timestamp).ok();
    info.status = Some(wa::web_message_info::Status::SERVER_ACK);
    Some(info)
}

pub fn build_group_history_messages_with(
    chat: &ChatId,
    items: &[MessageItem],
    resolve_participant: impl Fn(&MessageItem) -> String,
) -> Vec<wa::WebMessageInfo> {
    let mut sorted: Vec<&MessageItem> = items.iter().collect();
    sorted.sort_by_key(|m| m.cursor());
    let mut messages: Vec<wa::WebMessageInfo> = sorted
        .into_iter()
        .filter_map(|message| {
            let participant = (!message.outgoing).then(|| resolve_participant(message));
            history_message_info(chat, message, participant.as_deref())
        })
        .collect();
    let excess = messages.len().saturating_sub(GROUP_HISTORY_MESSAGE_LIMIT);
    if excess > 0 {
        messages.drain(..excess);
    }
    messages
}

#[cfg(test)]
pub fn build_group_history_messages(
    chat: &ChatId,
    items: &[MessageItem],
) -> Vec<wa::WebMessageInfo> {
    build_group_history_messages_with(chat, items, |message| message.sender_id.0.clone())
}

pub fn group_history_messages(core: &Core, chat: &ChatId) -> Vec<wa::WebMessageInfo> {
    let items = core
        .checked(core.store.list_messages(chat, None, 200))
        .unwrap_or_default();
    build_group_history_messages_with(chat, &items, |message| core.wire_sender(message))
}

pub fn history_share_label(outcome: &GroupHistoryShareOutcome) -> String {
    match outcome {
        GroupHistoryShareOutcome::Shared { .. } => {
            "Participants added and history shared".to_owned()
        }
        GroupHistoryShareOutcome::NotRequested => "Participants added".to_owned(),
        GroupHistoryShareOutcome::Skipped(_) => {
            "Participants added, but history couldn't be shared".to_owned()
        }
        GroupHistoryShareOutcome::PreparationFailed { .. }
        | GroupHistoryShareOutcome::UploadFailed { .. }
        | GroupHistoryShareOutcome::BundleNotSent { .. }
        | GroupHistoryShareOutcome::BundleRejected { .. }
        | GroupHistoryShareOutcome::BundleRetryableRejection { .. }
        | GroupHistoryShareOutcome::BundleIndeterminate { .. }
        | GroupHistoryShareOutcome::BundlePartialFanout { .. } => {
            "Participants added, but history sharing didn't finish".to_owned()
        }
        _ => "Participants added".to_owned(),
    }
}
