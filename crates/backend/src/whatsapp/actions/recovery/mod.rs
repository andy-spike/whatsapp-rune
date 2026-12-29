use super::*;
use crate::domain::{DatabaseBackupKind, DatabaseHealth};

fn emit_database_health(core: &Core) {
    let backups = core.checked(core.store.list_backups()).unwrap_or_default();
    let (integrity_ok, detail, last_checked_at) = match core.last_integrity_check() {
        Some((ok, detail, at)) => (ok, detail, Some(at)),
        None => (true, None, None),
    };
    core.emit(BackendEvent::DatabaseHealthLoaded(DatabaseHealth {
        integrity_ok,
        detail,
        last_checked_at,
        backups,
    }));
}

pub fn load_database_health(core: &Core) {
    emit_database_health(core);
}

pub fn check_database_integrity(core: &Core) {
    let (integrity_ok, detail) = match core.store.check_integrity() {
        Ok(()) => (true, None),
        Err(error) => {
            tracing::warn!(%error, "database integrity check failed");
            (false, Some(error.to_string()))
        }
    };
    let checked_at = now();
    core.record_integrity_check(integrity_ok, detail.clone(), checked_at);
    let backups = core.checked(core.store.list_backups()).unwrap_or_default();
    core.emit(BackendEvent::DatabaseHealthLoaded(DatabaseHealth {
        integrity_ok,
        detail: detail.clone(),
        last_checked_at: Some(checked_at),
        backups,
    }));
    if integrity_ok {
        core.emit(BackendEvent::Toast {
            message: "Database integrity check passed".to_owned(),
            is_error: false,
        });
    } else {
        core.emit(BackendEvent::Toast {
            message: errors::friendly_action_error(
                "Database integrity check found a problem.",
                detail.as_deref().unwrap_or(""),
            ),
            is_error: true,
        });
    }
}

pub fn create_database_backup(core: &Core) {
    let Some((epoch, _db_guard)) = core.begin_blocking_db_work() else {
        return;
    };
    if core.is_fenced(epoch) {
        return;
    }
    let result = core.store.create_backup(DatabaseBackupKind::Manual, now());
    if core.is_fenced(epoch) {
        return;
    }
    emit_database_health(core);
    match result {
        Ok(Some(_)) => core.emit(BackendEvent::Toast {
            message: "Database backup created".to_owned(),
            is_error: false,
        }),
        Ok(None) => core.emit(BackendEvent::Toast {
            message: "Database backups aren't available for an in-memory database".to_owned(),
            is_error: true,
        }),
        Err(error) => {
            tracing::warn!(%error, "could not create manual database backup");
            core.emit(BackendEvent::Toast {
                message: errors::friendly_action_error(
                    "Couldn't create a database backup. Try again.",
                    &error.to_string(),
                ),
                is_error: true,
            });
        }
    }
}
