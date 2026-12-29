use super::*;

pub fn normalize_username_query(input: &str) -> String {
    input
        .trim()
        .trim_start_matches('@')
        .trim()
        .to_ascii_lowercase()
}

pub fn validate_username_query(username: &str) -> Result<String, String> {
    let username = normalize_username_query(username);
    if username.is_empty() {
        return Err("Enter a username".to_owned());
    }
    let length = username.chars().count();
    let min = whatsapp_rust::wacore::iq::usync::USERNAME_MIN_LENGTH;
    let max = whatsapp_rust::wacore::iq::usync::USERNAME_MAX_LENGTH;
    if !(min..=max).contains(&length) {
        return Err(format!(
            "Usernames must be between {min} and {max} characters"
        ));
    }
    if username.chars().any(char::is_whitespace) {
        return Err("Usernames can't contain spaces".to_owned());
    }
    Ok(username)
}

pub fn friendly_username_error(raw: &str) -> String {
    let lower = raw.to_ascii_lowercase();
    if lower.contains("invalidlength") || lower.contains("length") {
        return "Usernames must be between 3 and 35 characters".to_owned();
    }
    errors::friendly_action_error("Couldn't look up that username. Try again.", raw)
}

pub async fn find_by_username(
    core: Arc<Core>,
    client: Option<Arc<Client>>,
    username: String,
    key: Option<String>,
) {
    let username = match validate_username_query(&username) {
        Ok(username) => username,
        Err(message) => {
            core.emit(BackendEvent::UsernameLookupFinished {
                username: normalize_username_query(&username),
                outcome: UsernameLookupOutcome::Failed(message.clone()),
            });
            core.emit(BackendEvent::Toast {
                message,
                is_error: true,
            });
            return;
        }
    };
    let key = key
        .map(|key| key.trim().to_owned())
        .filter(|key| !key.is_empty());
    let Some(client) = client else {
        core.error(
            None,
            errors::friendly_action_error("Couldn't look up that username. Try again.", NOT_CONNECTED),
        );
        core.emit(BackendEvent::UsernameLookupFinished {
            username,
            outcome: UsernameLookupOutcome::Failed(
                "You're offline. Check your connection and try again.".to_owned(),
            ),
        });
        return;
    };
    let lookup = match client
        .contacts()
        .find_by_username(&username, key.as_deref())
        .await
    {
        Ok(lookup) => lookup,
        Err(error) => {
            let raw = error.to_string();
            let redacted = crate::diagnostics::redact(&raw);
            tracing::warn!(error = %redacted, "username lookup failed");
            let message = friendly_username_error(&raw);
            core.emit(BackendEvent::UsernameLookupFinished {
                username,
                outcome: UsernameLookupOutcome::Failed(message.clone()),
            });
            core.error(None, message);
            return;
        }
    };
    match lookup {
        whatsapp_rust::UsernameLookup::Found(user) => {
            if let Some(pn) = &user.pn_jid {
                core.learn(pn, &user.jid);
            }
            let resolved = user.pn_jid.clone().unwrap_or(user.jid.clone());
            let canonical = core.canonical(&resolved, user.pn_jid.as_ref());
            let chat_id = ChatId::new(canonical.clone());
            let user_id = UserId::new(canonical.clone());
            let display = user
                .verified_name
                .as_ref()
                .and_then(|verified| verified.name.as_deref())
                .map(str::trim)
                .filter(|name| !name.is_empty())
                .map(str::to_owned)
                .or_else(|| {
                    user.username
                        .as_ref()
                        .map(|username| format!("@{username}"))
                })
                .unwrap_or_else(|| format!("@{username}"));
            let stored = core.checked(core.store.get_contact(&user_id)).flatten();
            let mut contact = stored.clone().unwrap_or_else(|| ContactInfo {
                id: user_id.clone(),
                name: None,
                push_name: None,
                phone: jid::phone_of(&canonical),
                about: None,
                avatar_path: None,
                username: None,
            });
            if contact.phone.is_none() {
                contact.phone = jid::phone_of(&canonical);
            }
            contact.username = user
                .username
                .as_ref()
                .map(|name| name.to_string())
                .filter(|name| !name.is_empty())
                .or_else(|| Some(username.clone()));
            if contact.name.is_none() && !display.is_empty() {
                contact.name = Some(display.clone());
            }
            let contact_changed = stored.as_ref() != Some(&contact);
            if contact_changed && core.checked(core.store.upsert_contact(&contact)).is_none() {
                return;
            }
            let summary = match core.checked(core.store.get_chat(&chat_id)).flatten() {
                Some(chat) => Some(chat),
                None => {
                    let chat = core.blank_chat(&chat_id);
                    core.checked(core.store.upsert_chat(&chat)).is_some().then_some(chat)
                }
            };
            if contact_changed {
                core.emit(BackendEvent::ContactInfoLoaded(contact));
            }
            if let Some(chat) = summary {
                core.emit_chat(chat);
            }
            core.emit(BackendEvent::UsernameLookupFinished {
                username: username.clone(),
                outcome: UsernameLookupOutcome::Found {
                    user: user_id,
                    username,
                },
            });
            core.emit(BackendEvent::ChatStarted(chat_id));
        }
        whatsapp_rust::UsernameLookup::KeyRequired { .. } => {
            core.emit(BackendEvent::UsernameLookupFinished {
                username,
                outcome: UsernameLookupOutcome::KeyRequired,
            });
        }
        whatsapp_rust::UsernameLookup::NotFound => {
            core.emit(BackendEvent::UsernameLookupFinished {
                username,
                outcome: UsernameLookupOutcome::NotFound,
            });
        }
        _ => {
            core.emit(BackendEvent::UsernameLookupFinished {
                username,
                outcome: UsernameLookupOutcome::NotFound,
            });
        }
    }
}
