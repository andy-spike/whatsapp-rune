use super::*;

pub async fn load_blocklist(core: Arc<Core>, client: Option<Arc<Client>>) {
    let Some(client) = client else {
        core.emit(BackendEvent::BlocklistLoaded(Vec::new()));
        return;
    };
    match client.blocking().get_blocklist().await {
        Ok(entries) => {
            let mut users: Vec<UserId> = Vec::new();
            for entry in entries {
                let canonical = core.canonical(&entry.jid, None);
                let user = UserId::new(canonical);
                if !users.contains(&user) {
                    users.push(user);
                }
            }
            core.emit(BackendEvent::BlocklistLoaded(users));
        }
        Err(error) => {
            tracing::warn!(error = %error, "could not load blocked contacts");
            core.error(
                None,
                errors::friendly_action_error(
                    "Couldn't load blocked contacts. Try again.",
                    &error.to_string(),
                ),
            );
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BlockIdentities {
    pub lid: Option<String>,
    pub pn: Option<String>,
}

pub fn known_block_identities(core: &Core, user: &UserId) -> Result<BlockIdentities, String> {
    let raw = jid_of(user.as_str())?;
    let bare = raw.to_non_ad();
    if !(bare.is_lid() || bare.is_pn()) {
        return Err("This contact can't be blocked".to_owned());
    }
    let bare_str = bare.to_non_ad_string();
    let canonical = core.canonical(&bare, None);
    let mut lid = None;
    let mut pn = None;
    for candidate in [bare_str.clone(), canonical] {
        let Ok(parsed) = jid_of(&candidate) else {
            continue;
        };
        if parsed.is_lid() {
            lid = Some(parsed.to_non_ad_string());
        } else if parsed.is_pn() {
            pn = Some(parsed.to_non_ad_string());
        }
    }
    if (lid.is_none() || pn.is_none())
        && let Some(swapped) = core.swap_user(&bare_str)
        && let Ok(parsed) = jid_of(&swapped)
    {
        if parsed.is_lid() {
            lid = Some(parsed.to_non_ad_string());
        } else if parsed.is_pn() {
            pn = Some(parsed.to_non_ad_string());
        }
    }
    Ok(BlockIdentities { lid, pn })
}

pub fn missing_block_mapping(ids: &BlockIdentities, bare: &Jid, blocked: bool) -> bool {
    if !blocked && bare.is_lid() {
        return false;
    }
    ids.lid.is_none() || ids.pn.is_none()
}

pub async fn resolve_block_jid(
    core: &Core,
    client: &Client,
    user: &UserId,
    blocked: bool,
) -> Result<Jid, String> {
    let raw = jid_of(user.as_str())?;
    let bare = raw.to_non_ad();
    let mut ids = known_block_identities(core, user)?;
    if let Ok(Some(entry)) = client.get_lid_pn_entry(&bare).await {
        let lid = format!("{}@lid", entry.lid);
        let pn = format!("{}@s.whatsapp.net", entry.phone_number);
        if let (Some(lid_jid), Some(pn_jid)) = (jid::parse(&lid), jid::parse(&pn)) {
            core.learn(&lid_jid, &pn_jid);
            ids.lid = Some(lid_jid.to_non_ad_string());
            ids.pn = Some(pn_jid.to_non_ad_string());
        }
    }
    if missing_block_mapping(&ids, &bare, blocked) {
        return Err(
            "WhatsApp hasn't shared a phone-number mapping for this contact yet. \
             Try again after exchanging a message."
                .to_owned(),
        );
    }
    let target = bare.clone();
    if let (Some(lid), Some(pn)) = (&ids.lid, &ids.pn)
        && client
            .get_lid_pn_entry(&bare)
            .await
            .ok()
            .flatten()
            .is_none()
    {
        let lid_user = lid.split('@').next().unwrap_or(lid.as_str());
        let pn_user = pn.split('@').next().unwrap_or(pn.as_str());
        let _ = client
            .add_lid_pn_mapping(
                lid_user,
                pn_user,
                whatsapp_rust::lid_pn_cache::LearningSource::Other,
            )
            .await;
    }
    Ok(target)
}

pub async fn set_blocked(
    core: Arc<Core>,
    client: Option<Arc<Client>>,
    user: UserId,
    blocked: bool,
) {
    let action = if blocked { "block" } else { "unblock" };
    let Some(client) = client else {
        core.error(
            Some(ChatId::new(user.0.clone())),
            errors::friendly_action_error(
                &format!("Couldn't {action} this contact. Try again."),
                NOT_CONNECTED,
            ),
        );
        return;
    };
    let target = match resolve_block_jid(&core, &client, &user, blocked).await {
        Ok(jid) => jid,
        Err(error) => {
            tracing::warn!(error = %error, action, "could not resolve contact for block action");
            core.error(
                Some(ChatId::new(user.0.clone())),
                errors::friendly_action_error(
                    &format!("Couldn't {action} this contact. Try again."),
                    &error,
                ),
            );
            return;
        }
    };
    let result = if blocked {
        client.blocking().block(&target).await
    } else {
        client.blocking().unblock(&target).await
    };
    match result {
        Ok(()) => {
            core.emit(BackendEvent::Toast {
                message: if blocked {
                    "Contact blocked".to_owned()
                } else {
                    "Contact unblocked".to_owned()
                },
                is_error: false,
            });
            load_blocklist(core, Some(client)).await;
        }
        Err(error) => {
            let detail = match error {
                BlockingError::InvalidJid(reason) => reason,
                other => other.to_string(),
            };
            tracing::warn!(error = %detail, action, "could not update contact block state");
            core.error(
                Some(ChatId::new(user.0.clone())),
                errors::friendly_action_error(
                    &format!("Couldn't {action} this contact. Try again."),
                    &detail,
                ),
            );
        }
    }
}

pub fn spam_media_type(kind: &MessageKind) -> Option<&'static str> {
    match kind {
        MessageKind::Image { .. } => Some("image"),
        MessageKind::Video { .. } => Some("video"),
        MessageKind::Audio { .. } => Some("audio"),
        MessageKind::Document { .. } => Some("document"),
        MessageKind::Sticker { .. } => Some("sticker"),
        _ => None,
    }
}

pub fn spam_local_type(kind: &MessageKind) -> &'static str {
    match kind {
        MessageKind::Text(_) => "text",
        MessageKind::Image { .. } => "image",
        MessageKind::Video { .. } => "video",
        MessageKind::Audio { .. } => "audio",
        MessageKind::Document { .. } => "document",
        MessageKind::Sticker { .. } => "sticker",
        MessageKind::Poll { .. } => "poll",
        MessageKind::Event { .. } => "event",
        MessageKind::Location { .. } => "location",
        MessageKind::ContactCard { .. } => "contact",
        MessageKind::GroupInvite { .. } => "group_invite",
        MessageKind::System(_) => "system",
        MessageKind::Unavailable => "unavailable",
        MessageKind::Unsupported => "unsupported",
        MessageKind::Call { .. } => "call",
        MessageKind::Interactive { .. } => "interactive",
        MessageKind::Product(_) => "product",
        MessageKind::Order(_) => "order",
    }
}

pub fn build_spam_report(
    core: &Core,
    chat: &ChatId,
    message_id: Option<&MessageId>,
) -> Result<SpamReportRequest, String> {
    let chat = core.resolve_merged(chat);
    let chat_jid = jid_of(chat.as_str())?;
    let is_group = chat.as_str().ends_with("@g.us");
    let mut request = SpamReportRequest {
        spam_flow: if message_id.is_some() {
            SpamFlow::MessageMenu
        } else if is_group {
            SpamFlow::GroupInfoReport
        } else {
            SpamFlow::ContactInfo
        },
        ..SpamReportRequest::default()
    };
    if is_group {
        request.group_jid = Some(chat_jid.clone());
        request.group_subject = core
            .get_chat(&chat)
            .map(|summary| summary.title)
            .filter(|subject| !subject.trim().is_empty());
    }
    match message_id {
        Some(id) => {
            let message = core
                .get_message(&chat, id)
                .filter(|message| !message.deleted)
                .ok_or_else(|| "That message is no longer available".to_owned())?;
            request.message_id = id.0.clone();
            request.message_timestamp = u64::try_from(message.timestamp.max(0)).unwrap_or(0);
            if is_group {
                let wire = core.wire_sender(&message);
                request.participant_jid = jid::parse(&wire)
                    .or_else(|| jid::parse(message.sender_id.as_str()))
                    .or_else(|| Some(chat_jid.clone()))
                    .map(|jid| jid.to_non_ad());
            } else {
                request.from_jid = Some(chat_jid.to_non_ad());
            }
            request.raw_message = core
                .checked(core.store.get_raw_message(&chat, id))
                .flatten();
            request.media_type = spam_media_type(&message.kind).map(str::to_owned);
            request.local_message_type = Some(spam_local_type(&message.kind).to_owned());
        }
        None => {
            request.message_timestamp = u64::try_from(now()).unwrap_or(0);
            if !is_group {
                request.from_jid = Some(chat_jid.to_non_ad());
            }
        }
    }
    Ok(request)
}

pub async fn report_spam(
    core: Arc<Core>,
    client: Option<Arc<Client>>,
    chat: ChatId,
    message_id: Option<MessageId>,
    block_after: bool,
) {
    let chat = core.resolve_merged(&chat);
    let Some(client) = client else {
        offline(&core, &chat, "report to WhatsApp");
        return;
    };
    let request = match build_spam_report(&core, &chat, message_id.as_ref()) {
        Ok(request) => request,
        Err(error) => {
            tracing::warn!(error = %error, "could not build spam report");
            core.error(
                Some(chat),
                errors::friendly_action_error(
                    "Couldn't report to WhatsApp. Try again.",
                    &error,
                ),
            );
            return;
        }
    };
    match client.send_spam_report(request).await {
        Ok(_) => {
            core.emit(BackendEvent::Toast {
                message: "Thanks for reporting".to_owned(),
                is_error: false,
            });
            if block_after && !chat.as_str().ends_with("@g.us") {
                set_blocked(
                    core.clone(),
                    Some(client),
                    UserId::new(chat.0.clone()),
                    true,
                )
                .await;
            }
        }
        Err(error) => {
            tracing::warn!(error = %error, "could not report to WhatsApp");
            core.error(
                Some(chat),
                errors::friendly_action_error(
                    "Couldn't report to WhatsApp. Try again.",
                    &error.to_string(),
                ),
            );
        }
    }
}

pub async fn fetch_security_code(core: Arc<Core>, client: Option<Arc<Client>>, user: UserId) {
    let fail = |core: &Core, message: String| {
        tracing::warn!(error = %message, "could not load security code");
        core.error(
            Some(ChatId::new(user.0.clone())),
            errors::friendly_action_error(
                "Couldn't load security code. Try again.",
                &message,
            ),
        );
        core.emit(BackendEvent::SecurityCodeLoaded {
            user: user.clone(),
            digits: String::new(),
            qr_data: None,
        });
    };
    let Some(client) = client else {
        fail(&core, NOT_CONNECTED.to_owned());
        return;
    };
    let raw = match jid_of(user.as_str()) {
        Ok(jid) => jid,
        Err(error) => {
            fail(&core, error);
            return;
        }
    };
    let bare = raw.to_non_ad();
    let (peer, version) = if bare.is_lid() {
        let mut resolved_pn = None;
        if let Ok(Some(entry)) = client.get_lid_pn_entry(&bare).await {
            let lid = format!("{}@lid", entry.lid);
            let pn = format!("{}@s.whatsapp.net", entry.phone_number);
            if let (Some(lid_jid), Some(pn_jid)) = (jid::parse(&lid), jid::parse(&pn)) {
                core.learn(&lid_jid, &pn_jid);
                resolved_pn = Some(pn_jid.to_non_ad());
            }
        }
        if resolved_pn.is_none()
            && let Some(swapped) = core.swap_user(user.as_str())
            && let Some(pn_jid) = jid::parse(&swapped)
            && pn_jid.is_pn()
        {
            resolved_pn = Some(pn_jid.to_non_ad());
        }
        match resolved_pn {
            Some(pn) => (pn, SecurityCodeVersion::V3),
            None => (bare.clone(), SecurityCodeVersion::V4),
        }
    } else if bare.is_pn() {
        (bare.clone(), SecurityCodeVersion::V3)
    } else {
        fail(&core, "This contact can't be verified".to_owned());
        return;
    };
    match client.signal().security_code(&peer, version).await {
        Ok(raw_digits) => {
            let digits: String = raw_digits.chars().filter(char::is_ascii_digit).collect();
            if digits.len() != 60 {
                fail(
                    &core,
                    "WhatsApp returned an unexpected security code".to_owned(),
                );
                return;
            }
            core.emit(BackendEvent::SecurityCodeLoaded {
                user,
                digits,
                qr_data: None,
            });
        }
        Err(error) => fail(&core, error.to_string()),
    }
}

pub const NOTICE_TIMEOUT: Duration = Duration::from_secs(20);

pub fn parse_reachout_end(raw: Option<&str>) -> Option<i64> {
    let raw = raw?.trim();
    if raw.is_empty() {
        return None;
    }
    raw.parse::<i64>()
        .ok()
        .or_else(|| raw.parse::<u64>().ok().and_then(|value| i64::try_from(value).ok()))
}

pub fn apply_reachout_fields(
    notices: &mut AccountNotices,
    enforcement_type: Option<String>,
    is_active: Option<bool>,
    ends: Option<&str>,
) {
    notices.reachout_active = is_active.unwrap_or(false);
    notices.reachout_enforcement_type = enforcement_type;
    notices.reachout_ends_at = parse_reachout_end(ends);
    notices.reachout_error = None;
}

pub fn map_reachout_notice(
    notices: &mut AccountNotices,
    result: OkOrErr<whatsapp_rust::ReachoutTimelock>,
) {
    match result {
        Ok(timelock) => {
            apply_reachout_fields(
                notices,
                timelock.enforcement_type.clone(),
                timelock.is_active,
                timelock.time_enforcement_ends.as_deref(),
            );
        }
        Err(error) => {
            notices.reachout_error = Some(error);
        }
    }
}

pub type OkOrErr<T> = Result<T, String>;

#[allow(clippy::too_many_arguments)]
pub fn apply_capping_fields(
    notices: &mut AccountNotices,
    status: Option<String>,
    total_quota: Option<u64>,
    used_quota: Option<u64>,
    cycle_end: Option<i64>,
    ote_status: Option<String>,
    mv_status: Option<String>,
) {
    notices.capping_status = status;
    notices.total_quota = total_quota;
    notices.used_quota = used_quota;
    notices.remaining_quota = total_quota.zip(used_quota).map(|(total, used)| total.saturating_sub(used));
    notices.cycle_end_timestamp = cycle_end;
    notices.ote_status = ote_status;
    notices.mv_status = mv_status;
    notices.capping_error = None;
}

pub fn map_capping_notice(
    notices: &mut AccountNotices,
    result: OkOrErr<whatsapp_rust::NewChatMessageCapping>,
) {
    match result {
        Ok(capping) => {
            apply_capping_fields(
                notices,
                capping.capping_status.as_ref().map(|status| status.as_str().to_owned()),
                capping.total_quota,
                capping.used_quota,
                capping.cycle_end_timestamp,
                capping.ote_status.as_ref().map(|status| status.as_str().to_owned()),
                capping.mv_status.as_ref().map(|status| status.as_str().to_owned()),
            );
        }
        Err(error) => {
            notices.capping_error = Some(error);
        }
    }
}

pub async fn load_account_notices(core: Arc<Core>, client: Option<Arc<Client>>) {
    let Some(client) = client else {
        let mut notices = AccountNotices {
            loaded: true,
            ..AccountNotices::default()
        };
        notices.reachout_error = Some("offline".to_owned());
        notices.capping_error = Some("offline".to_owned());
        core.emit(BackendEvent::AccountNoticesLoaded(notices));
        return;
    };
    let reachout = match tokio::time::timeout(NOTICE_TIMEOUT, client.mex().fetch_reachout_timelock())
        .await
    {
        Ok(Ok(timelock)) => Ok(timelock),
        Ok(Err(error)) => Err(error.to_string()),
        Err(_) => Err("timed out".to_owned()),
    };
    let capping = match tokio::time::timeout(
        NOTICE_TIMEOUT,
        client.mex().fetch_new_chat_message_capping_info(),
    )
    .await
    {
        Ok(Ok(capping)) => Ok(capping),
        Ok(Err(error)) => Err(error.to_string()),
        Err(_) => Err("timed out".to_owned()),
    };
    if let Err(error) = &reachout {
        tracing::debug!(%error, "could not load reachout timelock");
    }
    if let Err(error) = &capping {
        tracing::debug!(%error, "could not load new chat message capping");
    }
    let mut notices = AccountNotices {
        loaded: true,
        ..AccountNotices::default()
    };
    map_reachout_notice(&mut notices, reachout);
    map_capping_notice(&mut notices, capping);
    core.emit(BackendEvent::AccountNoticesLoaded(notices));
}
