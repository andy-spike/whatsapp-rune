use super::*;

pub async fn joined_group(core: Arc<Core>, client: Arc<Client>, chat: ChatId, joined_at: i64) {
    if !core.lacks_chat(&chat) {
        return;
    }
    group_info(core.clone(), Some(client), chat.clone()).await;
    core.add_joined_group(&chat, None, joined_at);
}

pub(crate) fn merge_contact_info_fields(
    core: &Core,
    user: &UserId,
    fallback: ContactInfo,
    about: Option<String>,
    username: Option<String>,
) {
    let merged = {
        let _guard = lock(&core.writes);
        let mut fresh = core.contact(user.as_str()).unwrap_or(fallback);
        fresh.about = about.or(fresh.about);
        if let Some(username) = username
            && !username.trim().is_empty()
        {
            fresh.username = Some(username);
        }
        core.checked(core.store.upsert_contact(&fresh))
            .map(|()| fresh)
    };
    if let Some(contact) = merged {
        core.emit(BackendEvent::ContactInfoLoaded(contact));
    }
}

pub async fn contact_info(core: Arc<Core>, client: Option<Arc<Client>>, user: UserId) {
    let contact = core.contact(user.as_str()).unwrap_or_else(|| ContactInfo {
        id: user.clone(),
        name: None,
        push_name: None,
        phone: jid::phone_of(user.as_str()),
        about: None,
        avatar_path: None,
        username: None,
    });
    core.emit(BackendEvent::ContactInfoLoaded(contact.clone()));
    let (Some(client), Ok(address)) = (client, jid_of(user.as_str())) else {
        return;
    };
    match client
        .contacts()
        .get_user_info(std::slice::from_ref(&address))
        .await
    {
        Ok(found) => {
            let Some(info) = found.into_values().next() else {
                return;
            };
            merge_contact_info_fields(
                &core,
                &user,
                contact,
                info.status,
                info.username.map(|u| u.to_string()),
            );
        }
        Err(error) => {
            let redacted = crate::diagnostics::redact(&error.to_string());
            tracing::warn!(error = %redacted, "could not load contact info");
            core.error(
                None,
                errors::friendly_action_error(
                    "Couldn't load contact info. Try again.",
                    &error.to_string(),
                ),
            );
        }
    }
}

pub async fn lookup_picture(
    client: &Client,
    chat: &ChatId,
    target: ProfilePictureTarget<'_>,
    full: bool,
) -> Option<ProfilePictureLookup> {
    let kind = if full {
        ProfilePictureType::Full
    } else {
        ProfilePictureType::Preview
    };
    match client
        .pictures()
        .lookup(ProfilePictureRequest::new(target, kind))
        .await
    {
        Ok(outcome) => Some(outcome),
        Err(error) => {
            let redacted = crate::diagnostics::redact(&error.to_string());
            tracing::debug!(error = %redacted, "profile picture lookup failed");
            let _ = chat;
            None
        }
    }
}

pub const GROUP_INFO_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(20);

pub const AVATAR_FETCH_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);

pub const MAX_AVATAR_BYTES: usize = 5 * 1024 * 1024;

pub static AVATAR_PART_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

pub(crate) fn write_file_private_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let parent = path.parent().ok_or_else(|| {
        std::io::Error::new(std::io::ErrorKind::InvalidInput, "target has no parent")
    })?;
    crate::domain::platform_fs::create_private_dir(parent)?;
    let seq = AVATAR_PART_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy())
        .unwrap_or_else(|| std::borrow::Cow::Borrowed("file"));
    let temp = parent.join(format!(".{name}.{}.{seq}.part", std::process::id()));
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let mut file = options.open(&temp)?;
    let written = file.write_all(bytes).and_then(|()| file.sync_all());
    drop(file);
    let result = written.and_then(|()| std::fs::rename(&temp, path));
    if result.is_err() {
        let _ = std::fs::remove_file(&temp);
    }
    result
}

pub(crate) async fn write_file_private_atomic_async(
    path: PathBuf,
    bytes: Vec<u8>,
) -> std::io::Result<()> {
    tokio::task::spawn_blocking(move || write_file_private_atomic(&path, &bytes))
        .await
        .map_err(std::io::Error::other)?
}

fn parse_avatar_host_port(url: &str) -> Result<(String, u16), String> {
    if url.is_empty() || url.chars().any(|ch| ch.is_ascii_control() || ch.is_whitespace()) {
        return Err("avatar url is empty or contains invalid characters".to_owned());
    }
    let uri: ureq::http::Uri = url
        .parse()
        .map_err(|_| "avatar url could not be parsed".to_owned())?;
    if !uri
        .scheme_str()
        .is_some_and(|scheme| scheme.eq_ignore_ascii_case("https"))
    {
        return Err("avatar url must use https".to_owned());
    }
    let authority = uri
        .authority()
        .ok_or_else(|| "avatar url is missing host".to_owned())?;
    if authority.as_str().contains('@') {
        return Err("avatar url must not contain userinfo".to_owned());
    }
    let raw_host = uri
        .host()
        .ok_or_else(|| "avatar url is missing host".to_owned())?;
    let host = raw_host
        .strip_prefix('[')
        .and_then(|h| h.strip_suffix(']'))
        .unwrap_or(raw_host);
    let lower = host.trim_end_matches('.').to_ascii_lowercase();
    if lower.is_empty()
        || lower.contains('%')
        || lower == "localhost"
        || lower.ends_with(".localhost")
        || lower.ends_with(".local")
        || lower.ends_with(".internal")
    {
        return Err("avatar url host is disallowed".to_owned());
    }
    if let Ok(ip) = host.parse::<std::net::IpAddr>()
        && !outgoing::is_public_ip(ip)
    {
        return Err("avatar url ip is not public".to_owned());
    }
    if !outgoing::is_allowed_avatar_cdn_host(host) {
        return Err("avatar url host is not an allowed cdn host".to_owned());
    }
    let port = uri.port_u16().unwrap_or(443);
    if port != 443 {
        return Err("avatar url must use port 443".to_owned());
    }
    Ok((host.to_owned(), port))
}

#[cfg(test)]
pub(crate) fn validate_avatar_url(url: &str) -> Result<(), String> {
    parse_avatar_host_port(url).map(|_| ())
}

async fn validate_avatar_host_dns(url: &str) -> Result<Vec<std::net::SocketAddr>, String> {
    let (host, port) = parse_avatar_host_port(url)?;
    use std::net::ToSocketAddrs;
    let addrs = tokio::time::timeout(
        outgoing::PREVIEW_DNS_TIMEOUT,
        tokio::task::spawn_blocking(move || {
            (host.as_str(), port)
                .to_socket_addrs()
                .map(|iter| iter.collect::<Vec<_>>())
        }),
    )
    .await
    .map_err(|_| "avatar url dns lookup timed out".to_owned())?
    .map_err(|_| "avatar url dns lookup task failed".to_owned())?
    .map_err(|_| "avatar url dns lookup failed".to_owned())?;
    if addrs.is_empty() || !addrs.iter().all(|addr| outgoing::is_public_ip(addr.ip())) {
        return Err("avatar url resolved to a non-public ip".to_owned());
    }
    Ok(addrs)
}

async fn download_avatar_bytes(client: Arc<Client>, url: String) -> Option<Vec<u8>> {
    let addrs = match validate_avatar_host_dns(&url).await {
        Ok(addrs) => addrs,
        Err(error) => {
            tracing::debug!(error = %error, "ignoring disallowed profile picture url");
            return None;
        }
    };
    let fetch = async move {
        let http = client.http_client().clone();
        let permit = match http.streaming_admission() {
            Some(fut) => Some(fut.await.map_err(|error| error.to_string())?),
            None => None,
        };
        tokio::task::spawn_blocking(move || -> Result<(u16, Vec<u8>), String> {
            let _permit = permit;
            let config = ureq::Agent::config_builder()
                .http_status_as_error(false)
                .https_only(true)
                .max_redirects(0)
                .proxy(None)
                .timeout_connect(Some(AVATAR_FETCH_TIMEOUT))
                .timeout_global(Some(AVATAR_FETCH_TIMEOUT))
                .tls_config(whatsapp_rust::http::UreqHttpClient::tls_config_builder().build())
                .build();
            let agent = ureq::Agent::with_parts(
                config,
                ureq::unversioned::transport::DefaultConnector::default(),
                outgoing::PinnedResolver(addrs),
            );
            let response = agent.get(&url).call().map_err(|error| error.to_string())?;
            let status = response.status().as_u16();
            if !(200..300).contains(&status) {
                return Ok((status, Vec::new()));
            }
            let mut body = Vec::new();
            let mut reader = std::io::Read::take(
                response.into_body().into_reader(),
                (MAX_AVATAR_BYTES as u64) + 1,
            );
            std::io::Read::read_to_end(&mut reader, &mut body)
                .map_err(|error| error.to_string())?;
            Ok((status, body))
        })
        .await
        .map_err(|error| error.to_string())?
    };
    let (status, body) = match tokio::time::timeout(AVATAR_FETCH_TIMEOUT, fetch).await {
        Ok(Ok(pair)) => pair,
        Ok(Err(error)) => {
            let redacted = crate::diagnostics::redact(&error);
            tracing::debug!(error = %redacted, "profile picture download failed");
            return None;
        }
        Err(_) => {
            tracing::debug!("profile picture download timed out");
            return None;
        }
    };
    if !(200..300).contains(&status) || body.is_empty() || body.len() > MAX_AVATAR_BYTES {
        tracing::debug!(
            status,
            bytes = body.len(),
            "ignoring unexpected profile picture response"
        );
        return None;
    }
    Some(body)
}

pub async fn fetch_avatar(core: Arc<Core>, client: Arc<Client>, chat: ChatId, full: bool) -> bool {
    let raw = chat.as_str();
    if raw.is_empty() || raw.ends_with("@broadcast") || raw.ends_with("@newsletter") {
        return true;
    }
    let Ok(address) = jid_of(raw) else {
        return true;
    };
    let target = if address.is_group() {
        ProfilePictureTarget::Group(&address)
    } else {
        ProfilePictureTarget::Contact(&address)
    };
    let Some(mut lookup) = lookup_picture(&client, &chat, target, full).await else {
        return false;
    };
    let parent = lock(&core.community_parents).get(&chat).cloned();
    if let Some(parent) = parent.filter(|_| !matches!(lookup, ProfilePictureLookup::Found(_))) {
        let target = ProfilePictureTarget::Community(&parent);
        let Some(found) = lookup_picture(&client, &chat, target, full).await else {
            return false;
        };
        lookup = found;
    }
    match lookup {
        ProfilePictureLookup::Found(pic) => {
            let preview = core.avatar_path(&chat, &pic.id);
            let path = if full {
                full_avatar_path(&core.current_avatar(&chat).unwrap_or(preview))
            } else {
                preview
            };
            let finish = |path: std::path::PathBuf| {
                if full {
                    core.full_avatar_ready(&chat, path);
                } else {
                    core.set_avatar(&chat, Some(path));
                }
            };
            if path.is_file() {
                finish(path);
                return true;
            }
            let Some(body) = download_avatar_bytes(client.clone(), pic.url).await else {
                return false;
            };
            if let Err(error) = write_file_private_atomic_async(path.clone(), body).await {
                if path.is_file() {
                    finish(path);
                    return true;
                }
                let redacted = crate::diagnostics::redact(&error.to_string());
                tracing::warn!(error = %redacted, "could not write avatar cache file");
                return false;
            }
            finish(path);
            true
        }
        ProfilePictureLookup::NotFound => {
            core.set_avatar(&chat, None);
            true
        }
        ProfilePictureLookup::Unchanged => core
            .current_avatar(&chat)
            .is_some_and(|p| !full || full_avatar_path(&p).is_file()),
        ProfilePictureLookup::NotAuthorized | _ => true,
    }
}

pub fn own_contact(core: &Core, id: &UserId) -> ContactInfo {
    core.contact(id.as_str()).unwrap_or_else(|| ContactInfo {
        id: id.clone(),
        name: None,
        push_name: None,
        phone: jid::phone_of(id.as_str()),
        about: None,
        avatar_path: None,
    username: None,
    })
}

pub fn own_user_id(core: &Core, client: Option<&Client>) -> Option<UserId> {
    let id = core.own().id();
    if !id.is_empty() {
        return Some(UserId::new(id));
    }
    let client = client?;
    client
        .pn()
        .map(|jid| jid.to_non_ad_string())
        .or_else(|| client.lid().map(|jid| jid.to_non_ad_string()))
        .filter(|id| !id.is_empty())
        .map(UserId::new)
}

pub fn own_profile_from_state(core: &Core, client: Option<&Client>) -> OwnProfile {
    let user_id = own_user_id(core, client);
    let id = user_id.as_ref().map(|user| user.as_str().to_owned());
    let contact = id.as_deref().and_then(|id| core.contact(id));
    let meta = core.own_status_meta();
    let expired = meta.expires_at.is_some_and(|expires| expires <= now());
    let about_emoji = if expired { None } else { meta.emoji };
    let about_expires_at = if expired { None } else { meta.expires_at };
    let about = if expired {
        None
    } else {
        contact
            .as_ref()
            .and_then(|contact| contact.about.clone())
            .filter(|text| !text.is_empty())
    };
    let client_name = client
        .map(Client::push_name)
        .filter(|name| !name.trim().is_empty());
    let push_name = client_name
        .or_else(|| {
            contact
                .as_ref()
                .and_then(|contact| contact.push_name.clone())
                .filter(|name| !name.trim().is_empty())
        })
        .or_else(|| {
            contact
                .as_ref()
                .and_then(|contact| contact.name.clone())
                .filter(|name| !name.trim().is_empty())
        })
        .unwrap_or_default();
    let phone = contact
        .as_ref()
        .and_then(|contact| contact.phone.clone())
        .or_else(|| id.as_deref().and_then(jid::phone_of));
    let avatar_path = contact
        .as_ref()
        .and_then(|contact| contact.avatar_path.clone())
        .or_else(|| {
            id.as_ref()
                .and_then(|id| core.current_avatar(&ChatId::new(id.clone())))
        });
    OwnProfile {
        user_id,
        push_name,
        about,
        about_emoji,
        about_expires_at,
        username: core.own_username(),
        phone,
        avatar_path,
    }
}

pub fn emit_own_profile(core: &Core, client: Option<&Client>) {
    core.emit(BackendEvent::OwnProfileLoaded(own_profile_from_state(
        core, client,
    )));
}

pub fn online_client(core: &Core, client: Option<Arc<Client>>, what: &str) -> Option<Arc<Client>> {
    match client {
        Some(client) if client.is_socket_connected() => Some(client),
        _ => {
            core.error(
                None,
                errors::friendly_action_error(&format!("Couldn't {what}. Try again."), NOT_CONNECTED),
            );
            None
        }
    }
}

pub fn apply_own_push_name(core: &Core, id: &UserId, name: &str) {
    let mut contact = own_contact(core, id);
    if contact.push_name.as_deref() == Some(name) && contact.phone.is_some() {
        return;
    }
    contact.push_name = Some(name.to_owned());
    if contact.phone.is_none() {
        contact.phone = jid::phone_of(id.as_str());
    }
    if core.checked(core.store.upsert_contact(&contact)).is_some() {
        core.emit(BackendEvent::ContactInfoLoaded(contact));
    }
}

pub fn apply_own_about(core: &Core, id: &UserId, about: Option<&str>) {
    let next = about
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .map(str::to_owned);
    let existing = core.contact(id.as_str());
    if existing.is_none() && next.is_none() {
        return;
    }
    let mut contact = existing.unwrap_or_else(|| own_contact(core, id));
    if contact.about == next {
        return;
    }
    contact.about = next;
    if core.checked(core.store.upsert_contact(&contact)).is_some() {
        core.emit(BackendEvent::ContactInfoLoaded(contact));
    }
}

pub fn save_own_avatar(core: &Core, id: &UserId, bytes: &[u8]) -> Option<PathBuf> {
    let path = core.avatar_path(&ChatId::new(id.0.clone()), "own-profile");
    write_file_private_atomic(&path, bytes).ok()?;
    Some(path)
}

pub async fn load_own_profile(core: Arc<Core>, client: Option<Arc<Client>>) {
    if let Some(client) = client
        .as_ref()
        .filter(|client| client.is_socket_connected())
    {
        match client.mex().get_username().await {
            Ok(found) => core.set_own_username(found.and_then(|username| username.username)),
            Err(error) => {
                let redacted = crate::diagnostics::redact(&error.to_string());
                tracing::debug!(error = %redacted, "could not load own username");
            }
        }
    }
    emit_own_profile(&core, client.as_deref());
}

pub async fn set_own_push_name(core: Arc<Core>, client: Option<Arc<Client>>, name: String) {
    let trimmed = name.trim().to_owned();
    if trimmed.is_empty() {
        core.error(None, "Enter a display name");
        return;
    }
    let Some(client) = online_client(&core, client, "change your display name") else {
        return;
    };
    match client.profile().set_push_name(&trimmed).await {
        Ok(PushNameOutcome::Synced) => core.emit(BackendEvent::Toast {
            message: "Display name updated".to_owned(),
            is_error: false,
        }),
        Ok(PushNameOutcome::SyncPending { .. }) => core.emit(BackendEvent::Toast {
            message: "Display name updated; sync with your other devices is pending".to_owned(),
            is_error: false,
        }),
        Ok(_) => {}
        Err(error) => {
            let redacted = crate::diagnostics::redact(&error.to_string());
            tracing::warn!(error = %redacted, "could not change display name");
            core.error(
                None,
                errors::friendly_action_error(
                    "Couldn't change your display name. Try again.",
                    &error.to_string(),
                ),
            );
            return;
        }
    }
    if let Some(id) = own_user_id(&core, Some(&client)) {
        apply_own_push_name(&core, &id, &trimmed);
    }
    emit_own_profile(&core, Some(&client));
}

pub async fn set_own_text_status(
    core: Arc<Core>,
    client: Option<Arc<Client>>,
    text: String,
    emoji: Option<String>,
    duration_secs: Option<u64>,
) {
    let trimmed = text.trim().to_owned();
    let emoji = emoji
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty());
    if trimmed.is_empty() && emoji.is_none() {
        core.error(None, "Add some text or an emoji for your status");
        return;
    }
    let expiry = match duration_secs {
        None => TextStatusExpiry::Never,
        Some(0) => {
            core.error(None, "Status duration must be at least one second");
            return;
        }
        Some(secs) => TextStatusExpiry::After(Duration::from_secs(secs)),
    };
    let Some(client) = online_client(&core, client, "update your status") else {
        return;
    };
    if let Err(error) = client
        .profile()
        .set_text_status(&trimmed, emoji.as_deref(), expiry)
        .await
    {
        let redacted = crate::diagnostics::redact(&error.to_string());
        tracing::warn!(error = %redacted, "could not update text status");
        core.error(
            None,
            errors::friendly_action_error(
                "Couldn't update your status. Try again.",
                &error.to_string(),
            ),
        );
        return;
    }
    let about = if trimmed.is_empty() {
        emoji.clone().unwrap_or_default()
    } else {
        trimmed
    };
    if let Some(id) = own_user_id(&core, Some(&client)) {
        apply_own_about(&core, &id, Some(&about));
    }
    let expires_at =
        duration_secs.map(|secs| now().saturating_add(i64::try_from(secs).unwrap_or(i64::MAX)));
    core.set_own_status_meta(OwnStatusMeta { emoji, expires_at });
    core.emit(BackendEvent::Toast {
        message: "Status updated".to_owned(),
        is_error: false,
    });
    emit_own_profile(&core, Some(&client));
}

pub async fn clear_own_text_status(core: Arc<Core>, client: Option<Arc<Client>>) {
    let Some(client) = online_client(&core, client, "clear your status") else {
        return;
    };
    if let Err(error) = client.profile().clear_text_status().await {
        let redacted = crate::diagnostics::redact(&error.to_string());
        tracing::warn!(error = %redacted, "could not clear text status");
        core.error(
            None,
            errors::friendly_action_error(
                "Couldn't clear your status. Try again.",
                &error.to_string(),
            ),
        );
        return;
    }
    if let Some(id) = own_user_id(&core, Some(&client)) {
        apply_own_about(&core, &id, None);
    }
    core.set_own_status_meta(OwnStatusMeta::default());
    core.emit(BackendEvent::Toast {
        message: "Status cleared".to_owned(),
        is_error: false,
    });
    emit_own_profile(&core, Some(&client));
}

pub async fn set_own_profile_picture(core: Arc<Core>, client: Option<Arc<Client>>, path: PathBuf) {
    let Some(client) = online_client(&core, client, "change your profile photo") else {
        return;
    };
    let Some(bytes) = encode_group_avatar(&path) else {
        core.error(None, "Could not read that photo");
        return;
    };
    if let Err(error) = client.profile().set_profile_picture(bytes.clone()).await {
        let redacted = crate::diagnostics::redact(&error.to_string());
        tracing::warn!(error = %redacted, "could not change profile photo");
        core.error(
            None,
            errors::friendly_action_error(
                "Couldn't change your profile photo. Try again.",
                &error.to_string(),
            ),
        );
        return;
    }
    if let Some(id) = own_user_id(&core, Some(&client)) {
        match save_own_avatar(&core, &id, &bytes) {
            Some(saved) => core.set_avatar(&ChatId::new(id.0), Some(saved)),
            None => core.error(None, "Could not save the profile photo locally"),
        }
    }
    core.emit(BackendEvent::Toast {
        message: "Profile photo updated".to_owned(),
        is_error: false,
    });
    emit_own_profile(&core, Some(&client));
}

pub async fn remove_own_profile_picture(core: Arc<Core>, client: Option<Arc<Client>>) {
    let Some(client) = online_client(&core, client, "remove your profile photo") else {
        return;
    };
    if let Err(error) = client.profile().remove_profile_picture().await {
        let redacted = crate::diagnostics::redact(&error.to_string());
        tracing::warn!(error = %redacted, "could not remove profile photo");
        core.error(
            None,
            errors::friendly_action_error(
                "Couldn't remove your profile photo. Try again.",
                &error.to_string(),
            ),
        );
        return;
    }
    if let Some(id) = own_user_id(&core, Some(&client)) {
        if let Some(old) = core
            .contact(id.as_str())
            .and_then(|contact| contact.avatar_path)
            && old.starts_with(core.media_dir.join("avatars"))
        {
            let _ = std::fs::remove_file(old);
        }
        core.set_avatar(&ChatId::new(id.0), None);
    }
    core.emit(BackendEvent::Toast {
        message: "Profile photo removed".to_owned(),
        is_error: false,
    });
    emit_own_profile(&core, Some(&client));
}

#[cfg(test)]
mod tests;
