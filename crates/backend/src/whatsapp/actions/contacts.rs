use super::*;

pub fn load_contacts(core: &Core) {
    if let Some(contacts) = core.checked(core.store.list_contacts()) {
        core.emit(BackendEvent::ContactsLoaded(contacts));
    }
}

pub(crate) fn phone_digits(phone: &str) -> String {
    phone.chars().filter(char::is_ascii_digit).collect()
}

pub async fn contact_pn_jid(
    core: &Core,
    client: Option<&Client>,
    user: &UserId,
) -> Result<Jid, String> {
    let raw = jid_of(user.as_str())?;
    if raw.is_lid() {
        if let Some(client) = client
            && let Ok(Some(entry)) = client.get_lid_pn_entry(&raw).await
            && let Some(pn) = jid::parse(&format!("{}@s.whatsapp.net", entry.phone_number))
        {
            core.learn(&raw, &pn);
        }
        let canonical = core.canonical(&raw, None);
        let resolved = jid::parse(&canonical).ok_or("Invalid contact address")?;
        if resolved.is_pn() {
            return Ok(resolved);
        }
        return Err("Can't save a contact without a phone number".to_owned());
    }
    if !raw.is_pn() {
        return Err("Invalid contact address".to_owned());
    }
    let normalized = jid::parse(&raw.to_non_ad_string()).ok_or("Invalid contact address")?;
    if normalized.is_pn() {
        Ok(normalized)
    } else {
        Err("Invalid contact address".to_owned())
    }
}

pub async fn start_chat_by_phone(core: Arc<Core>, client: Option<Arc<Client>>, phone: String) {
    let digits = phone_digits(&phone);
    if !(7..=15).contains(&digits.len()) {
        core.error(None, "Enter the phone number with its country code");
        return;
    }
    let Some(client) = client else {
        core.error(
            None,
            errors::friendly_action_error("Couldn't start chat. Try again.", NOT_CONNECTED),
        );
        return;
    };
    let jid = Jid::pn(digits);
    let found = match client
        .contacts()
        .is_on_whatsapp(std::slice::from_ref(&jid))
        .await
    {
        Ok(results) => results.into_iter().find(|result| result.is_registered),
        Err(error) => {
            tracing::warn!(error = %error, "could not check phone number on WhatsApp");
            core.error(
                None,
                errors::friendly_action_error(
                    "Couldn't check that phone number. Try again.",
                    &error.to_string(),
                ),
            );
            return;
        }
    };
    let Some(found) = found else {
        core.error(None, "This phone number isn't on WhatsApp");
        return;
    };
    if let Some(lid) = &found.lid {
        core.learn(&jid, lid);
    }
    if let Some(pn) = &found.pn_jid {
        core.learn(pn, &found.jid);
    }
    let chat_id = ChatId::new(core.canonical(&found.jid, Some(&jid)));
    let (contact, summary) = {
        let _guard = lock(&core.writes);
        lock(&core.deleted_chats).remove(&chat_id);
        let user_id = UserId::new(chat_id.0.clone());
        let stored = core.checked(core.store.get_contact(&user_id)).flatten();
        let mut contact = stored.clone().unwrap_or_else(|| ContactInfo {
            id: user_id,
            name: None,
            push_name: None,
            phone: jid::phone_of(chat_id.as_str()),
            about: None,
            avatar_path: None,
        username: None,
        });
        if contact.phone.is_none() {
            contact.phone = jid::phone_of(chat_id.as_str());
        }
        let contact_changed = stored.as_ref() != Some(&contact);
        if contact_changed && core.checked(core.store.upsert_contact(&contact)).is_none() {
            return;
        }
        let summary = match core.checked(core.store.get_chat(&chat_id)).flatten() {
            Some(chat) => Some(chat),
            None => {
                let chat = core.blank_chat(&chat_id);
                if core.checked(core.store.upsert_chat(&chat)).is_none() {
                    return;
                }
                Some(chat)
            }
        };
        (contact_changed.then_some(contact), summary)
    };
    if let Some(contact) = contact {
        core.emit(BackendEvent::ContactInfoLoaded(contact));
    }
    if let Some(chat) = summary {
        core.emit_chat(chat);
    }
    core.emit(BackendEvent::ChatStarted(chat_id));
}

pub async fn save_contact(
    core: Arc<Core>,
    client: Option<Arc<Client>>,
    user: UserId,
    full_name: String,
    first_name: String,
) {
    let trimmed_full = full_name.trim().to_owned();
    let trimmed_first = first_name.trim().to_owned();
    let name = if trimmed_full.is_empty() {
        trimmed_first.clone()
    } else {
        trimmed_full.clone()
    };
    if name.is_empty() {
        core.error(None, "Enter a contact name");
        return;
    }
    let pn = match contact_pn_jid(&core, client.as_deref(), &user).await {
        Ok(pn) => pn,
        Err(error) => {
            core.error(None, errors::sanitize_user_error(&error));
            return;
        }
    };
    let pn_id = UserId::new(pn.to_non_ad_string());
    let (contact, summary) = {
        let _guard = lock(&core.writes);
        let mut contact = core.contact(pn_id.as_str()).unwrap_or_else(|| ContactInfo {
            id: pn_id.clone(),
            name: None,
            push_name: None,
            phone: jid::phone_of(pn_id.as_str()),
            about: None,
            avatar_path: None,
            username: None,
        });
        contact.name = Some(name);
        if contact.phone.is_none() {
            contact.phone = jid::phone_of(pn_id.as_str());
        }
        if core.checked(core.store.upsert_contact(&contact)).is_none() {
            return;
        }
        let chat_id = ChatId::new(pn_id.0.clone());
        let summary = match core.checked(core.store.get_chat(&chat_id)).flatten() {
            Some(mut chat) => {
                let title = contact.display_name();
                chat.title = title.clone();
                chat.initials = jid::initials(&title);
                if core.checked(core.store.upsert_chat(&chat)).is_none() {
                    return;
                }
                Some(chat)
            }
            None => {
                let chat = core.blank_chat(&chat_id);
                if core.checked(core.store.upsert_chat(&chat)).is_none() {
                    return;
                }
                Some(chat)
            }
        };
        (contact, summary)
    };
    core.emit(BackendEvent::ContactInfoLoaded(contact));
    if let Some(chat) = summary {
        core.emit_chat(chat);
    }
    let chat = ChatId::new(pn_id.0);
    let Some(client) = client else {
        offline(&core, &chat, "sync the contact");
        return;
    };
    let full = (!trimmed_full.is_empty()).then_some(trimmed_full);
    let first = (!trimmed_first.is_empty()).then_some(trimmed_first);
    if let Err(error) = client
        .chat_actions()
        .save_contact(&pn, full, first, true)
        .await
    {
        tracing::warn!(error = %error, "could not save contact");
        core.error(
            Some(chat),
            errors::friendly_action_error(
                "Couldn't save the contact. Try again.",
                &error.to_string(),
            ),
        );
    }
}

pub async fn remove_contact(core: Arc<Core>, client: Option<Arc<Client>>, user: UserId) {
    let pn = match contact_pn_jid(&core, client.as_deref(), &user).await {
        Ok(pn) => pn,
        Err(error) => {
            core.error(None, errors::sanitize_user_error(&error));
            return;
        }
    };
    let pn_id = UserId::new(pn.to_non_ad_string());
    let (contact, summary) = {
        let _guard = lock(&core.writes);
        let chat_id = ChatId::new(pn_id.0.clone());
        let (contact, require_chat_write) = match core.contact(pn_id.as_str()) {
            Some(mut contact) => {
                contact.name = None;
                if core.checked(core.store.upsert_contact(&contact)).is_none() {
                    return;
                }
                (contact, true)
            }
            None => (
                ContactInfo {
                    id: pn_id.clone(),
                    name: None,
                    push_name: None,
                    phone: jid::phone_of(pn_id.as_str()),
                    about: None,
                    avatar_path: None,
                    username: None,
                },
                false,
            ),
        };
        let summary = match core.checked(core.store.get_chat(&chat_id)).flatten() {
            Some(mut chat) => {
                let title = contact.display_name();
                chat.title = title.clone();
                chat.initials = jid::initials(&title);
                if core.checked(core.store.upsert_chat(&chat)).is_none() {
                    if require_chat_write {
                        return;
                    }
                    None
                } else {
                    Some(chat)
                }
            }
            None => None,
        };
        (contact, summary)
    };
    core.emit(BackendEvent::ContactInfoLoaded(contact));
    if let Some(chat) = summary {
        core.emit_chat(chat);
    }
    let chat = ChatId::new(pn_id.0);
    let Some(client) = client else {
        offline(&core, &chat, "sync the contact removal");
        return;
    };
    if let Err(error) = client.chat_actions().remove_contact(&pn).await {
        tracing::warn!(error = %error, "could not remove contact");
        core.error(
            Some(chat),
            errors::friendly_action_error(
                "Couldn't remove the contact. Try again.",
                &error.to_string(),
            ),
        );
    }
}
