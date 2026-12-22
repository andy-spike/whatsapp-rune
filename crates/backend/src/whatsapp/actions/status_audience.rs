use super::*;

#[cfg(test)]
pub fn status_recipients(
    own_jid: Option<&str>,
    contacts: &[String],
    audience: Option<&wa::sync_action_value::StatusPrivacyAction>,
    canonical: &dyn Fn(&str) -> String,
) -> (StatusPrivacySetting, Vec<String>) {
    use wa::sync_action_value::status_privacy_action::StatusDistributionMode as Mode;
    let normalize = |raw: &str| -> Option<String> {
        let parsed = jid::parse(raw)?;
        if parsed.is_group()
            || parsed.is_status_broadcast()
            || parsed.is_broadcast_list()
            || parsed.is_newsletter()
        {
            return None;
        }
        let bare = parsed.to_non_ad_string();
        Some(canonical(&bare))
    };
    let listed = |action: &wa::sync_action_value::StatusPrivacyAction| -> HashSet<String> {
        let mut set = HashSet::new();
        for raw in &action.user_jid {
            if let Some(value) = normalize(raw) {
                set.insert(value);
            }
        }
        for list in &action.custom_lists {
            if list.is_selected.unwrap_or(false) {
                for raw in &list.user_jid {
                    if let Some(value) = normalize(raw) {
                        set.insert(value);
                    }
                }
            }
        }
        set
    };
    let mut privacy = StatusPrivacySetting::Contacts;
    let mut filter: Option<(bool, HashSet<String>)> = None;
    if let Some(action) = audience {
        let mode = action.mode.and_then(|value| value.as_known());
        match mode {
            Some(Mode::CONTACTS) => privacy = StatusPrivacySetting::Contacts,
            Some(Mode::ALLOW_LIST) => {
                privacy = StatusPrivacySetting::AllowList;
                filter = Some((true, listed(action)));
            }
            Some(Mode::DENY_LIST) => {
                privacy = StatusPrivacySetting::DenyList;
                filter = Some((false, listed(action)));
            }
            Some(Mode::CLOSE_FRIENDS) | Some(Mode::CUSTOM_LIST) | Some(_) => {
                privacy = StatusPrivacySetting::AllowList;
                filter = Some((true, listed(action)));
            }
            None => {
                if action.mode.is_some() {
                    privacy = StatusPrivacySetting::AllowList;
                    filter = Some((true, listed(action)));
                }
            }
        }
    }
    let mut recipients = Vec::new();
    let mut seen = HashSet::new();
    if let Some(own) = own_jid.and_then(normalize) {
        seen.insert(own.clone());
        recipients.push(own);
    }
    for raw in contacts {
        let Some(value) = normalize(raw) else {
            continue;
        };
        let allowed = match &filter {
            Some((allow, set)) => {
                if *allow {
                    set.contains(&value)
                } else {
                    !set.contains(&value)
                }
            }
            None => true,
        };
        if allowed && seen.insert(value.clone()) {
            recipients.push(value);
        }
    }
    (privacy, recipients)
}

pub fn status_audience_recipients(
    own_jid: Option<&str>,
    contacts: &[String],
    audience: &StatusAudience,
    canonical: &dyn Fn(&str) -> String,
) -> (StatusPrivacySetting, Vec<String>) {
    let normalize = |raw: &str| -> Option<String> {
        let parsed = jid::parse(raw)?;
        if parsed.is_group()
            || parsed.is_status_broadcast()
            || parsed.is_broadcast_list()
            || parsed.is_newsletter()
        {
            return None;
        }
        Some(canonical(&parsed.to_non_ad_string()))
    };
    let selected: HashSet<String> = audience
        .users
        .iter()
        .filter_map(|user| normalize(user.as_str()))
        .collect();
    let privacy = match audience.mode {
        StatusAudienceMode::Contacts => StatusPrivacySetting::Contacts,
        StatusAudienceMode::ContactsExcept => StatusPrivacySetting::DenyList,
        StatusAudienceMode::OnlyWith => StatusPrivacySetting::AllowList,
    };
    let mut recipients = Vec::new();
    let mut seen = HashSet::new();
    if let Some(own) = own_jid.and_then(normalize) {
        seen.insert(own.clone());
        recipients.push(own);
    }
    for raw in contacts {
        let Some(value) = normalize(raw) else {
            continue;
        };
        let allowed = match audience.mode {
            StatusAudienceMode::Contacts => true,
            StatusAudienceMode::ContactsExcept => !selected.contains(&value),
            StatusAudienceMode::OnlyWith => selected.contains(&value),
        };
        if allowed && seen.insert(value.clone()) {
            recipients.push(value);
        }
    }
    if audience.mode == StatusAudienceMode::OnlyWith {
        for value in &selected {
            if seen.insert(value.clone()) {
                recipients.push(value.clone());
            }
        }
    }
    (privacy, recipients)
}

pub fn status_audience_from_action(
    action: &wa::sync_action_value::StatusPrivacyAction,
    canonical: &dyn Fn(&str) -> String,
) -> StatusAudience {
    use wa::sync_action_value::status_privacy_action::StatusDistributionMode as Mode;
    let normalize = |raw: &str| -> Option<UserId> {
        let parsed = jid::parse(raw)?;
        if parsed.is_group()
            || parsed.is_status_broadcast()
            || parsed.is_broadcast_list()
            || parsed.is_newsletter()
        {
            return None;
        }
        Some(UserId::new(canonical(&parsed.to_non_ad_string())))
    };
    let mut users: Vec<UserId> = Vec::new();
    for raw in &action.user_jid {
        if let Some(user) = normalize(raw)
            && !users.contains(&user)
        {
            users.push(user);
        }
    }
    for list in &action.custom_lists {
        if list.is_selected.unwrap_or(false) {
            for raw in &list.user_jid {
                if let Some(user) = normalize(raw)
                    && !users.contains(&user)
                {
                    users.push(user);
                }
            }
        }
    }
    let mode = match action.mode.and_then(|value| value.as_known()) {
        Some(Mode::CONTACTS) => StatusAudienceMode::Contacts,
        Some(Mode::DENY_LIST) => StatusAudienceMode::ContactsExcept,
        Some(Mode::ALLOW_LIST)
        | Some(Mode::CLOSE_FRIENDS)
        | Some(Mode::CUSTOM_LIST)
        | Some(_) => StatusAudienceMode::OnlyWith,
        None if action.mode.is_some() => StatusAudienceMode::OnlyWith,
        None => StatusAudienceMode::Contacts,
    };
    StatusAudience { mode, users }
}

pub fn resolve_status_audience(
    choice: &StatusAudienceChoice,
    phone_action: Option<&wa::sync_action_value::StatusPrivacyAction>,
    canonical: &dyn Fn(&str) -> String,
) -> Result<StatusAudience, String> {
    match choice {
        StatusAudienceChoice::PhoneSetting => phone_action
            .map(|action| status_audience_from_action(action, canonical))
            .ok_or_else(|| {
                "Your status audience from your phone hasn't synced yet. Choose who can see this status."
                    .to_owned()
            }),
        StatusAudienceChoice::Custom(audience) => {
            if audience.mode != StatusAudienceMode::Contacts && audience.users.is_empty() {
                return Err("Choose at least one contact for this status".to_owned());
            }
            Ok(audience.clone())
        }
    }
}

pub fn resolve_status_choice(
    core: &Core,
    client: &Client,
    choice: &StatusAudienceChoice,
) -> Result<StatusAudience, String> {
    let phone = client.status().audience();
    let canonical = |raw: &str| core.canonical_str(raw);
    resolve_status_audience(choice, phone.as_deref(), &canonical)
}

pub fn resolve_revoke_audience(
    stored: Option<&StatusAudience>,
    phone_action: Option<&wa::sync_action_value::StatusPrivacyAction>,
    canonical: &dyn Fn(&str) -> String,
) -> Result<StatusAudience, String> {
    match stored {
        Some(audience) => Ok(audience.clone()),
        None => resolve_status_audience(
            &StatusAudienceChoice::PhoneSetting,
            phone_action,
            canonical,
        ),
    }
}

pub fn revoke_status_audience(
    core: &Core,
    client: &Client,
    stored: Option<&StatusAudience>,
) -> Result<StatusAudience, String> {
    let phone = client.status().audience();
    let canonical = |raw: &str| core.canonical_str(raw);
    resolve_revoke_audience(stored, phone.as_deref(), &canonical)
}

pub fn status_send_audience(core: &Core, audience: &StatusAudience) -> (StatusPrivacySetting, Vec<Jid>) {
    let contacts: Vec<String> = core
        .checked(core.store.list_contacts())
        .unwrap_or_default()
        .into_iter()
        .map(|contact| contact.id.0)
        .collect();
    let own = core.own();
    let own_jid = own.pn.clone().or_else(|| {
        let id = own.id();
        (!id.is_empty()).then_some(id)
    });
    let canonical = |raw: &str| core.canonical_str(raw);
    let (privacy, strings) =
        status_audience_recipients(own_jid.as_deref(), &contacts, audience, &canonical);
    let mut recipients = Vec::new();
    for raw in strings {
        if let Some(parsed) = jid::parse(&raw)
            && !recipients.contains(&parsed)
        {
            recipients.push(parsed);
        }
    }
    (privacy, recipients)
}

pub async fn load_status_audience(core: Arc<Core>, client: Option<Arc<Client>>) {
    let sync = match client {
        Some(client) => match client.status().audience() {
            Some(action) => {
                let canonical = |raw: &str| core.canonical_str(raw);
                StatusAudienceSync::Known(status_audience_from_action(&action, &canonical))
            }
            None => StatusAudienceSync::Unknown,
        },
        None => StatusAudienceSync::Unknown,
    };
    core.emit(BackendEvent::StatusAudienceLoaded(sync));
}

