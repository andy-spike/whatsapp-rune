use super::*;
use std::collections::HashMap;
use whatsapp_rust::privacy_settings::{
    DisallowedListAction, DisallowedListUpdate, DisallowedListUserEntry,
};
use whatsapp_rust::wacore::iq::mex_operations::get_privacy_lists;

pub type PrivacyListsMap = HashMap<PrivacySettingKind, (Vec<UserId>, Option<String>)>;

pub const EXCEPTION_KINDS: [PrivacySettingKind; 4] = [
    PrivacySettingKind::LastSeen,
    PrivacySettingKind::ProfilePhoto,
    PrivacySettingKind::About,
    PrivacySettingKind::GroupAdd,
];

pub fn privacy_list_category(kind: PrivacySettingKind) -> Option<&'static str> {
    match kind {
        PrivacySettingKind::LastSeen => Some("last"),
        PrivacySettingKind::ProfilePhoto => Some("profile"),
        PrivacySettingKind::About => Some("status"),
        PrivacySettingKind::GroupAdd => Some("groupadd"),
        _ => None,
    }
}

pub fn privacy_exception_changes(current: &[UserId], desired: &[UserId]) -> (Vec<UserId>, Vec<UserId>) {
    let current_set: HashSet<&UserId> = current.iter().collect();
    let desired_set: HashSet<&UserId> = desired.iter().collect();
    let added = desired
        .iter()
        .filter(|user| !current_set.contains(*user))
        .cloned()
        .collect();
    let removed = current
        .iter()
        .filter(|user| !desired_set.contains(*user))
        .cloned()
        .collect();
    (added, removed)
}

pub fn parse_privacy_lists(
    data: &serde_json::Value,
    kinds: &[PrivacySettingKind],
) -> PrivacyListsMap {
    let mut out = HashMap::new();
    let Some(entries) = data
        .get("xwa2_fetch_wa_users")
        .and_then(serde_json::Value::as_array)
    else {
        return out;
    };
    for (index, kind) in kinds.iter().copied().enumerate() {
        let entry = entries
            .iter()
            .find(|entry| {
                entry
                    .get("id")
                    .and_then(serde_json::Value::as_str)
                    .is_some_and(|id| {
                        privacy_list_category(kind)
                            .is_some_and(|category| id.eq_ignore_ascii_case(category))
                    })
            })
            .or_else(|| {
                entries.get(index).filter(|entry| {
                    entry
                        .get("id")
                        .and_then(serde_json::Value::as_str)
                        .is_none_or(str::is_empty)
                })
            });
        let Some(list) = entry
            .and_then(|entry| entry.get("privacy_contact_list"))
            .and_then(serde_json::Value::as_object)
        else {
            continue;
        };
        let dhash = list
            .get("dhash")
            .and_then(serde_json::Value::as_str)
            .map(str::to_owned);
        let mut users = Vec::new();
        if let Some(contacts) = list.get("contacts").and_then(serde_json::Value::as_array) {
            for contact in contacts {
                let jid = contact.get("jid").and_then(serde_json::Value::as_str);
                let pn = contact.get("pn_jid").and_then(serde_json::Value::as_str);
                let chosen = pn.or(jid);
                if let Some(chosen) = chosen
                    && let Some(parsed) = jid::parse(chosen)
                {
                    let id = UserId::new(parsed.to_non_ad_string());
                    if !users.contains(&id) {
                        users.push(id);
                    }
                }
            }
        }
        out.insert(kind, (users, dhash));
    }
    out
}

pub fn build_privacy_list_variables(
    kinds: &[PrivacySettingKind],
    own_jid: Option<&str>,
) -> Option<get_privacy_lists::Variables> {
    let mut input = get_privacy_lists::Input::default();
    let mut queries = Vec::new();
    for kind in kinds {
        let category = privacy_list_category(*kind)?;
        let mut list_type = get_privacy_lists::PrivacyContactListType::default();
        list_type.category = Some(category.to_owned());
        let mut query = get_privacy_lists::QueryInput::default();
        query.jid = own_jid.map(str::to_owned);
        query.privacy_contact_list_type = Some(list_type);
        queries.push(query);
    }
    input.query_input = Some(queries);
    let mut variables = get_privacy_lists::Variables::default();
    variables.input = Some(input);
    Some(variables)
}

pub async fn fetch_privacy_lists(
    client: &Client,
    kinds: &[PrivacySettingKind],
    own_jid: Option<&str>,
) -> Result<PrivacyListsMap, String> {
    let Some(variables) = build_privacy_list_variables(kinds, own_jid) else {
        return Ok(HashMap::new());
    };
    let request = whatsapp_rust::mex_operation!(get_privacy_lists).request(variables);
    let response = client
        .mex()
        .execute(request)
        .await
        .map_err(|error| error.to_string())?;
    let data = response
        .data
        .as_ref()
        .ok_or_else(|| "privacy list response missing data".to_owned())?;
    Ok(parse_privacy_lists(data, kinds))
}

pub fn apply_fetched_privacy_lists(
    core: &Core,
    settings: &mut PrivacySettings,
    fetched: Result<PrivacyListsMap, String>,
    kinds: &[PrivacySettingKind],
) {
    match fetched {
        Ok(lists) => {
            for kind in kinds.iter().copied() {
                let Some((raw_users, dhash)) = lists.get(&kind) else {
                    settings.set_exception_load(kind, PrivacyListLoadState::Failed);
                    continue;
                };
                let mut users = Vec::new();
                for user in raw_users {
                    let canonical = core.canonical_str(user.as_str());
                    let id = UserId::new(canonical);
                    if !users.contains(&id) {
                        users.push(id);
                    }
                }
                users.sort_by(|a, b| a.as_str().cmp(b.as_str()));
                settings.set_exceptions(kind, users);
                settings.set_exception_hash(kind, dhash.clone());
                settings.set_exception_load(kind, PrivacyListLoadState::Loaded);
            }
        }
        Err(_) => {
            for kind in kinds.iter().copied() {
                settings.set_exception_load(kind, PrivacyListLoadState::Failed);
            }
        }
    }
}

pub async fn refresh_privacy_exceptions(
    core: &Core,
    client: &Client,
    settings: &mut PrivacySettings,
) {
    for kind in EXCEPTION_KINDS {
        settings.set_exception_load(kind, PrivacyListLoadState::Loading);
    }
    let own = core.own();
    let own_jid = own.pn.clone().or_else(|| own.lid.clone());
    let fetched = match tokio::time::timeout(
        Duration::from_secs(15),
        fetch_privacy_lists(client, &EXCEPTION_KINDS, own_jid.as_deref()),
    )
    .await
    {
        Ok(Ok(lists)) => Ok(lists),
        Ok(Err(error)) => {
            tracing::debug!(%error, "could not load privacy exception lists");
            Err(error)
        }
        Err(_) => {
            tracing::debug!("loading privacy exception lists timed out");
            Err("timed out".to_owned())
        }
    };
    apply_fetched_privacy_lists(core, settings, fetched, &EXCEPTION_KINDS);
}

pub async fn load_privacy_exceptions(
    core: Arc<Core>,
    client: Option<Arc<Client>>,
    kind: PrivacySettingKind,
) {
    if !PrivacySettings::supports_exceptions(kind) {
        core.emit(BackendEvent::PrivacySettingsLoaded(core.privacy_settings()));
        return;
    }
    let mut settings = core.privacy_settings();
    settings.set_exception_load(kind, PrivacyListLoadState::Loading);
    core.set_privacy_settings(settings.clone());
    core.emit(BackendEvent::PrivacySettingsLoaded(settings));
    let Some(client) = client else {
        let mut failed = core.privacy_settings();
        failed.set_exception_load(kind, PrivacyListLoadState::Failed);
        core.set_privacy_settings(failed.clone());
        core.emit(BackendEvent::PrivacySettingsLoaded(failed));
        core.error(
            None,
            errors::friendly_action_error("Couldn't load this list. Try again.", NOT_CONNECTED),
        );
        return;
    };
    let own = core.own();
    let own_jid = own.pn.clone().or_else(|| own.lid.clone());
    let fetched = match tokio::time::timeout(
        Duration::from_secs(15),
        fetch_privacy_lists(&client, &[kind], own_jid.as_deref()),
    )
    .await
    {
        Ok(Ok(lists)) => Ok(lists),
        Ok(Err(error)) => {
            tracing::debug!(%error, "could not load privacy exception list");
            Err(error)
        }
        Err(_) => {
            tracing::debug!("loading privacy exception list timed out");
            Err("timed out".to_owned())
        }
    };
    let mut next = core.privacy_settings();
    apply_fetched_privacy_lists(&core, &mut next, fetched, &[kind]);
    let failed = next.exception_load(kind) != PrivacyListLoadState::Loaded;
    core.set_privacy_settings(next.clone());
    core.emit(BackendEvent::PrivacySettingsLoaded(next));
    if failed {
        core.error(
            None,
            errors::friendly_action_error("Couldn't load this list. Try again.", "failed"),
        );
    }
}

pub fn is_privacy_conflict(error: &str) -> bool {
    let lower = error.to_ascii_lowercase();
    lower.contains("code=409")
        || lower.contains("conflict")
        || lower.contains("dhash")
        || lower.contains("item-not-found") && lower.contains("privacy")
}

fn exception_jid(core: &Core, user: &UserId) -> Option<Jid> {
    let parsed = jid::parse(user.as_str())?;
    if parsed.is_lid() {
        return Some(parsed.to_non_ad());
    }
    if let Some(lid) = core
        .swap_user(user.as_str())
        .and_then(|value| jid::parse(&value))
        .filter(Jid::is_lid)
    {
        return Some(lid.to_non_ad());
    }
    Some(parsed.to_non_ad())
}

pub fn exception_entry(
    core: &Core,
    action: DisallowedListAction,
    user: &UserId,
) -> Option<DisallowedListUserEntry> {
    let wire = exception_jid(core, user)?;
    let pn_jid = if wire.is_lid() {
        core.swap_user(user.as_str()).and_then(|value| jid::parse(&value))
    } else {
        Some(wire.clone())
    };
    let jid = if wire.is_lid() {
        wire
    } else {
        pn_jid.clone().unwrap_or(wire)
    };
    let pn_jid = pn_jid.filter(|pn| *pn != jid);
    Some(DisallowedListUserEntry { action, jid, pn_jid })
}

pub async fn set_privacy_exceptions(
    core: Arc<Core>,
    client: Option<Arc<Client>>,
    kind: PrivacySettingKind,
    users: Vec<UserId>,
) {
    if !PrivacySettings::supports_exceptions(kind) {
        core.emit(BackendEvent::Toast {
            message: format!("{} can't use contact exceptions", kind.label()),
            is_error: true,
        });
        core.emit(BackendEvent::PrivacySettingsLoaded(core.privacy_settings()));
        return;
    }
    let mut desired: Vec<UserId> = users
        .into_iter()
        .map(|user| UserId::new(core.canonical_str(user.as_str())))
        .collect();
    desired.sort_by(|a, b| a.as_str().cmp(b.as_str()));
    desired.dedup();
    let settings = core.privacy_settings();
    if settings.exception_load(kind) != PrivacyListLoadState::Loaded {
        core.emit(BackendEvent::Toast {
            message: "Couldn't load this list. Retry before saving.".to_owned(),
            is_error: true,
        });
        core.emit(BackendEvent::PrivacySettingsLoaded(settings));
        return;
    }
    let (added, removed) = privacy_exception_changes(settings.exceptions(kind), &desired);
    if added.is_empty() && removed.is_empty() {
        core.emit(BackendEvent::PrivacySettingsLoaded(settings));
        return;
    }
    let Some(client) = client else {
        core.error(
            None,
            errors::friendly_action_error(
                "Couldn't update privacy exceptions. Try again.",
                NOT_CONNECTED,
            ),
        );
        core.emit(BackendEvent::PrivacySettingsLoaded(settings));
        return;
    };
    let mut entries = Vec::new();
    for user in &added {
        if let Some(entry) = exception_entry(&core, DisallowedListAction::Add, user) {
            entries.push(entry);
        }
    }
    for user in &removed {
        if let Some(entry) = exception_entry(&core, DisallowedListAction::Remove, user) {
            entries.push(entry);
        }
    }
    let dhash = settings.exception_hash(kind).unwrap_or_default().to_owned();
    let update = DisallowedListUpdate {
        dhash,
        users: entries,
    };
    match client
        .set_privacy_disallowed_list(privacy_category(kind), update)
        .await
    {
        Ok(response) => {
            let mut next = settings;
            next.loaded = true;
            next.set_exceptions(kind, desired);
            next.set_exception_hash(kind, response.dhash);
            core.set_privacy_settings(next.clone());
            core.emit(BackendEvent::PrivacySettingsLoaded(next));
            core.emit(BackendEvent::Toast {
                message: "Privacy exceptions updated".to_owned(),
                is_error: false,
            });
        }
        Err(error) => {
            let raw = error.to_string();
            if is_privacy_conflict(&raw) {
                tracing::warn!(error = %raw, "privacy exception list changed on another device");
                load_privacy_settings(core.clone(), Some(client)).await;
                core.emit(BackendEvent::Toast {
                    message: "Your privacy settings changed on another device. We reloaded them — try again."
                        .to_owned(),
                    is_error: true,
                });
            } else {
                tracing::warn!(error = %raw, "could not update privacy exceptions");
                core.error(
                    None,
                    errors::friendly_action_error(
                        "Couldn't update privacy exceptions. Try again.",
                        &raw,
                    ),
                );
                core.emit(BackendEvent::PrivacySettingsLoaded(core.privacy_settings()));
            }
        }
    }
}
