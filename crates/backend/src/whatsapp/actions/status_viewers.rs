use super::*;

pub fn enrich_status_viewers(core: &Core, viewers: Vec<StatusViewerEntry>) -> Vec<StatusViewerEntry> {
    viewers
        .into_iter()
        .map(|mut viewer| {
            let contact = core.contact(viewer.user_id.as_str());
            if let Some(contact) = &contact {
                let name = contact.display_name();
                if !name.trim().is_empty() {
                    viewer.name = name;
                }
                viewer.avatar_path = contact.avatar_path.clone();
            }
            if viewer.name.trim().is_empty() {
                viewer.name = core.name_of(viewer.user_id.as_str());
            }
            viewer
        })
        .collect()
}

pub fn emit_status_viewers(core: &Core, status_id: &MessageId) {
    let viewers = core
        .checked(core.store.list_status_viewers(status_id))
        .unwrap_or_default();
    let viewers = enrich_status_viewers(core, viewers);
    core.emit(BackendEvent::StatusViewersLoaded {
        status_id: status_id.clone(),
        viewers,
    });
}

pub fn load_status_viewers(core: &Core, status_id: MessageId) {
    emit_status_viewers(core, &status_id);
}
