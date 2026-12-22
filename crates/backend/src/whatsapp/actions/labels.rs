use super::*;

pub async fn load_labels(core: Arc<Core>, client: Option<Arc<Client>>) {
    core.emit_labels();
    let Some(client) = client else {
        return;
    };
    let view = match client.labels().view().await {
        Ok(view) => view,
        Err(error) => {
            tracing::debug!(%error, "could not read synced labels");
            return;
        }
    };
    if !view.is_synced() {
        return;
    }
    let labels: Vec<ChatLabel> = view
        .labels
        .iter()
        .filter(|label| label.is_custom())
        .enumerate()
        .map(|(index, label)| ChatLabel {
            id: label.id.clone(),
            name: label.name.clone(),
            color: label.color.unwrap_or(0),
            order_index: label.order_index.unwrap_or(index as i32),
        })
        .collect();
    let label_ids: HashSet<&str> = labels.iter().map(|label| label.id.as_str()).collect();
    let mut memberships: Vec<(ChatId, String)> = Vec::new();
    for membership in &view.memberships {
        if !label_ids.contains(membership.label_id.as_str()) {
            continue;
        }
        let chat = ChatId::new(core.canonical(&membership.chat_jid, None));
        let pair = (chat, membership.label_id.clone());
        if !memberships.contains(&pair) {
            memberships.push(pair);
        }
    }
    if core
        .checked(core.store.replace_labels_snapshot(&labels, &memberships))
        .is_some()
    {
        core.emit(BackendEvent::LabelsLoaded(labels));
        core.refresh_all_chats();
    }
}

pub static LABEL_ID_COUNTER: AtomicU64 = AtomicU64::new(0);

pub fn new_label_id(existing: &[ChatLabel]) -> String {
    let base = now().saturating_mul(1000) as u64;
    loop {
        let candidate = base.saturating_add(LABEL_ID_COUNTER.fetch_add(1, Ordering::Relaxed));
        let id = candidate.to_string();
        if !existing.iter().any(|label| label.id == id) {
            return id;
        }
    }
}

pub async fn save_label(
    core: Arc<Core>,
    client: Option<Arc<Client>>,
    id: Option<String>,
    name: String,
    color: i32,
) {
    let name = name.trim().to_owned();
    if name.is_empty() {
        core.error(None, "Enter a label name");
        return;
    }
    let Some(client) = client else {
        core.error(
            None,
            errors::friendly_action_error("Couldn't save the label. Try again.", NOT_CONNECTED),
        );
        return;
    };
    let labels = core.labels();
    let (id, existing) = match id {
        Some(id) => {
            let existing = labels.iter().find(|label| label.id == id).cloned();
            (id, existing)
        }
        None => (new_label_id(&labels), None),
    };
    let created = existing.is_none();
    let order_index = existing.map(|label| label.order_index).unwrap_or_else(|| {
        labels
            .iter()
            .map(|label| label.order_index)
            .max()
            .unwrap_or(-1)
            .saturating_add(1)
    });
    match client.labels().create_label(&id, &name, color).await {
        Ok(()) => {
            let label = ChatLabel {
                id,
                name,
                color,
                order_index,
            };
            if core.checked(core.store.upsert_label(&label)).is_some() {
                core.emit_labels();
                core.emit(BackendEvent::Toast {
                    message: if created {
                        "Label created".to_owned()
                    } else {
                        "Label updated".to_owned()
                    },
                    is_error: false,
                });
            }
        }
        Err(error) => {
            tracing::warn!(error = %error, "could not save label");
            core.error(
                None,
                errors::friendly_action_error(
                    "Couldn't save the label. Try again.",
                    &error.to_string(),
                ),
            );
        }
    }
}

pub async fn delete_label(core: Arc<Core>, client: Option<Arc<Client>>, id: String) {
    let Some(client) = client else {
        core.error(
            None,
            errors::friendly_action_error("Couldn't delete the label. Try again.", NOT_CONNECTED),
        );
        return;
    };
    match client.labels().delete_label(&id).await {
        Ok(()) => {
            if core.checked(core.store.delete_label(&id)).is_some() {
                core.emit_labels();
                core.refresh_all_chats();
                core.emit(BackendEvent::Toast {
                    message: "Label deleted".to_owned(),
                    is_error: false,
                });
            }
        }
        Err(error) => {
            tracing::warn!(error = %error, "could not delete label");
            core.error(
                None,
                errors::friendly_action_error(
                    "Couldn't delete the label. Try again.",
                    &error.to_string(),
                ),
            );
        }
    }
}

pub async fn set_chat_label(
    core: Arc<Core>,
    client: Option<Arc<Client>>,
    chat: ChatId,
    label_id: String,
    labeled: bool,
) {
    let chat = core.resolve_merged(&chat);
    let Some(client) = client else {
        core.error(
            Some(chat),
            errors::friendly_action_error(
                "Couldn't update the label. Try again.",
                NOT_CONNECTED,
            ),
        );
        return;
    };
    let Ok(address) = jid_of(chat.as_str()) else {
        core.error(
            Some(chat),
            "Could not update the label: Invalid chat address",
        );
        return;
    };
    let result = if labeled {
        client.labels().add_chat_label(&label_id, &address).await
    } else {
        client.labels().remove_chat_label(&label_id, &address).await
    };
    match result {
        Ok(()) => {
            if core
                .checked(core.store.set_chat_label(&chat, &label_id, labeled))
                .is_some()
            {
                core.refresh_chat(&chat);
            }
        }
        Err(error) => {
            tracing::warn!(error = %error, "could not update chat label");
            core.error(
                Some(chat),
                errors::friendly_action_error(
                    "Couldn't update the label. Try again.",
                    &error.to_string(),
                ),
            );
        }
    }
}

pub async fn set_message_label(
    core: Arc<Core>,
    client: Option<Arc<Client>>,
    chat: ChatId,
    message_id: MessageId,
    label_id: String,
    labeled: bool,
) {
    let chat = core.resolve_merged(&chat);
    let Some(client) = client else {
        core.error(
            Some(chat),
            errors::friendly_action_error(
                "Couldn't update the label. Try again.",
                NOT_CONNECTED,
            ),
        );
        return;
    };
    let Ok(address) = jid_of(chat.as_str()) else {
        core.error(Some(chat), "Could not update the label: Invalid chat address");
        return;
    };
    let Ok(wire_id) = whatsapp_rust::MessageId::new(message_id.as_str()) else {
        core.error(Some(chat), "Could not update the label: Invalid message");
        return;
    };
    let result = if labeled {
        client
            .labels()
            .add_message_label(&label_id, &address, &wire_id)
            .await
    } else {
        client
            .labels()
            .remove_message_label(&label_id, &address, &wire_id)
            .await
    };
    match result {
        Ok(()) => {
            if core
                .checked(core.store.set_message_label(&chat, &message_id, &label_id, labeled))
                == Some(true)
            {
                core.emit_message(&chat, &message_id);
            }
        }
        Err(error) => {
            tracing::warn!(error = %error, "could not update message label");
            core.error(
                Some(chat),
                errors::friendly_action_error(
                    "Couldn't update the label. Try again.",
                    &error.to_string(),
                ),
            );
        }
    }
}
