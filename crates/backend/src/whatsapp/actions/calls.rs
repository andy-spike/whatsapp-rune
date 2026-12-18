use super::*;

pub const CALL_LOG_LIMIT: usize = 500;

pub fn resolved_call_record(core: &Core, mut record: CallRecord) -> CallRecord {
    if record.is_group {
        if let Some(chat_id) = record.chat_id.as_ref() {
            let name = core
                .get_group(chat_id)
                .map(|group| group.subject)
                .filter(|name| !name.trim().is_empty())
                .or_else(|| {
                    core.get_chat(chat_id)
                        .map(|chat| chat.title)
                        .filter(|name| !name.trim().is_empty())
                });
            if let Some(name) = name {
                record.peer_name = name;
            }
        }
    } else {
        let name = core
            .contact(record.peer_id.as_str())
            .map(|contact| contact.display_name())
            .filter(|name| !name.trim().is_empty())
            .or_else(|| {
                core.get_chat(&ChatId::new(record.peer_id.as_str()))
                    .map(|chat| chat.title)
                    .filter(|name| !name.trim().is_empty())
            });
        if let Some(name) = name {
            record.peer_name = name;
        } else if record.peer_name.trim().is_empty() {
            record.peer_name = core.name_of(record.peer_id.as_str());
        }
    }
    record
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
    let existing = core
        .checked(core.store.list_call_logs(usize::MAX))
        .and_then(|records| {
            records
                .into_iter()
                .find(|record| record.call_id == call_id)
        });
    if let Some(mut record) = existing
        && (incoming.is_some() || record.outcome == CallOutcome::Ongoing)
    {
        record.outcome = CallOutcome::Declined;
        record.duration_secs = None;
        let record = resolved_call_record(&core, record);
        let _ = core.checked(core.store.upsert_call_log(&record));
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
