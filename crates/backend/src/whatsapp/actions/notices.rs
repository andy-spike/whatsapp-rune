use super::*;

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
