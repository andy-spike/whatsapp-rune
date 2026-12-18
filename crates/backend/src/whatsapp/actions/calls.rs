use super::*;

pub const CALL_LOG_LIMIT: usize = 500;

pub fn resolved_call_record(core: &Core, mut record: CallRecord) -> CallRecord {
    let original_peer = record.peer_id.as_str().to_owned();
    let original_chat = record
        .chat_id
        .as_ref()
        .map(|chat| chat.as_str().to_owned());
    record.peer_id = UserId::new(core.canonical_str(record.peer_id.as_str()));
    record.chat_id = record
        .chat_id
        .map(|chat| ChatId::new(core.canonical_str(chat.as_str())));
    record.participants = record
        .participants
        .into_iter()
        .map(|participant| UserId::new(core.canonical_str(participant.as_str())))
        .collect();
    let resolved = ingest::call_display_name(
        core,
        record.is_group,
        record.chat_id.as_ref(),
        &record.peer_id,
    );
    if record.is_group {
        let group_name = record.chat_id.as_ref().and_then(|chat_id| {
            core.get_group(chat_id)
                .map(|group| group.subject)
                .filter(|name| !name.trim().is_empty())
                .or_else(|| {
                    core.get_chat(chat_id)
                        .map(|chat| chat.title)
                        .filter(|name| !name.trim().is_empty())
                })
        });
        if let Some(name) = group_name {
            record.peer_name = name;
        } else if raw_call_name(
            &record,
            &original_peer,
            original_chat.as_deref(),
            &record.peer_name,
        ) {
            record.peer_name = resolved;
        }
    } else {
        let contact = core.contact(record.peer_id.as_str()).or_else(|| {
            (original_peer != record.peer_id.as_str())
                .then(|| core.contact(&original_peer))
                .flatten()
        });
        let contact_name = contact
            .map(|contact| match (contact.name, contact.push_name) {
                (Some(name), _) if !name.trim().is_empty() => name,
                (_, Some(push_name)) if !push_name.trim().is_empty() => push_name,
                _ => String::new(),
            })
            .filter(|name| {
                !name.trim().is_empty()
                    && !raw_call_name(
                        &record,
                        &original_peer,
                        original_chat.as_deref(),
                        name,
                    )
            });
        let chat_name = record
            .chat_id
            .as_ref()
            .and_then(|chat_id| core.get_chat(chat_id))
            .map(|chat| chat.title)
            .filter(|title| {
                !title.trim().is_empty()
                    && !raw_call_name(
                        &record,
                        &original_peer,
                        original_chat.as_deref(),
                        title,
                    )
            });
        if let Some(name) = contact_name.as_ref() {
            record.peer_name = name.clone();
        } else if chat_name.is_some()
            || raw_call_name(
                &record,
                &original_peer,
                original_chat.as_deref(),
                &record.peer_name,
            )
        {
            record.peer_name = resolved;
        }
    }
    record
}

fn raw_call_name(
    record: &CallRecord,
    original_peer: &str,
    original_chat: Option<&str>,
    text: &str,
) -> bool {
    let trimmed = text.trim();
    if trimmed.is_empty()
        || (!record.is_group && trimmed.bytes().all(|byte| byte.is_ascii_digit()))
    {
        return true;
    }
    let mut ids = vec![original_peer, record.peer_id.as_str()];
    if let Some(original_chat) = original_chat {
        ids.push(original_chat);
    }
    if let Some(chat_id) = record.chat_id.as_ref() {
        ids.push(chat_id.as_str());
    }
    ids.into_iter()
        .any(|jid| ingest::is_raw_lid_text(jid, trimmed))
}

pub fn load_call_logs(core: &Core) {
    let Some(records) = core.checked(core.store.list_call_logs(CALL_LOG_LIMIT)) else {
        return;
    };
    let records = records
        .into_iter()
        .map(|record| resolved_call_record(core, record))
        .collect();
    core.emit(BackendEvent::CallLogsLoaded(records));
}

pub async fn decline_incoming_call(core: Arc<Core>, client: Option<Arc<Client>>, call_id: String) {
    let incoming = core.take_incoming_call(&call_id);
    if let Some(incoming) = incoming.as_ref()
        && let Some(client) = client.filter(|client| client.is_socket_connected())
        && let Err(error) = client.voip().reject(incoming).await
    {
        tracing::warn!(%error, "could not reject incoming call");
    }
    let existing = core.checked(core.store.get_call_log(&call_id)).flatten();
    if let Some(mut record) = existing
        && (incoming.is_some() || record.outcome == CallOutcome::Ongoing)
    {
        record.outcome = CallOutcome::Declined;
        record.duration_secs = None;
        let record = resolved_call_record(&core, record);
        let _ = core.checked(core.store.upsert_call_log(&record));
        ingest::sync_call_to_chat_message(&core, &record, true);
    }
    core.emit(BackendEvent::IncomingCallEnded {
        call_id: call_id.clone(),
        reason: "declined".to_owned(),
    });
    load_call_logs(&core);
}

pub fn silence_incoming_call(core: &Core, call_id: String) {
    let _ = core.take_incoming_call(&call_id);
    core.emit(BackendEvent::IncomingCallEnded {
        call_id,
        reason: "silenced".to_owned(),
    });
}

pub fn delete_call_log(core: &Core, call_id: String) {
    let _ = core.checked(core.store.delete_call_log(&call_id));
    load_call_logs(core);
}

pub fn clear_call_logs(core: &Core) {
    let _ = core.checked(core.store.clear_call_logs());
    load_call_logs(core);
}
