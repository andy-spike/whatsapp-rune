use super::super::*;

pub fn route_media_event(
    state: &mut AppUiState,
    event: BackendEvent,
) -> Result<BackendEvent, bool> {
    let changed = match event {
        BackendEvent::GlobalMediaLoaded {
            filter,
            sort,
            before,
            messages,
            has_more,
        } => state.media_view_step(GlobalMediaEvent::Loaded {
            filter,
            sort,
            before,
            messages,
            has_more,
        }),
        BackendEvent::ExportProgress {
            export_id,
            chat: _,
            done,
            total,
        } => state.export_step(ExportEvent::Progress {
            export_id,
            done,
            total,
        }),
        BackendEvent::ExportFinished {
            export_id,
            chat: _,
            outcome,
        } => state.export_step(ExportEvent::Finished {
            export_id,
            outcome,
            locked: state.is_app_lock_locked(),
        }),
        BackendEvent::StorageOverviewLoaded(overview) => {
            state.storage_step(StorageEvent::OverviewLoaded(overview))
        }
        BackendEvent::StorageChatFilesLoaded(files) => {
            state.storage_step(StorageEvent::ChatLoaded(files))
        }
        BackendEvent::StorageMediaDeleted {
            chat,
            deleted,
            freed_bytes,
            skipped,
        } => state.storage_step(StorageEvent::Deleted {
            chat,
            deleted,
            freed_bytes,
            skipped,
        }),
        other => return Ok(other),
    };
    Err(changed)
}
