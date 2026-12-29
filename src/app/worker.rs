use super::*;
use whatsapp_rune_backend::updates::UpdatePolicy;

const UPDATE_POLICY: UpdatePolicy = if cfg!(debug_assertions) {
    UpdatePolicy::Never
} else {
    UpdatePolicy::Check {
        repository: desktop::support::REPOSITORY,
        version: desktop::support::VERSION,
    }
};

pub(super) struct StartupInitResult {
    pub bridge: Option<AppBridge>,
    pub media_cache_dir: PathBuf,
    pub startup_error: Option<String>,
    pub available_backup: Option<crate::domain::DatabaseBackupInfo>,
    pub video_display: Option<crate::media::CallVideoDisplay>,
}

pub(super) fn init_worker_and_cache(wake: &rune::Waker) -> StartupInitResult {
    let paths = match AppPaths::resolve().and_then(|p| p.ensure_dirs().map(|()| p)) {
        Ok(paths) => paths,
        Err(error) => {
            tracing::error!(%error, "could not resolve the data directories");
            return StartupInitResult {
                bridge: None,
                media_cache_dir: std::env::temp_dir().join(desktop::APP_ID),
                startup_error: Some(format!("Could not create the data directories: {error}")),
                available_backup: None,
                video_display: None,
            };
        }
    };

    let (ui_end, worker_end) = bridge::channel(Some(wake.clone()));
    match SqliteChatStore::open(&paths.app_db) {
        Ok(store) => {
            let store = Arc::new(store);
            let voip_video = crate::media::FfmpegVoipVideo::new();
            voip_video.set_waker(wake.clone());
            let video_display = crate::media::CallVideoDisplay::new(voip_video.clone());
            let worker = whatsapp::spawn_worker(
                WorkerConfig {
                    session_db_path: paths.session_db,
                    media_cache_dir: paths.media_cache_dir.clone(),
                    voip_audio: Arc::new(crate::media::RuneVoipAudio),
                    voip_video: Arc::new(voip_video),
                    screen_share: Arc::new(desktop::screencast::ScreenCastPortal::new()),
                    updates: UPDATE_POLICY,
                },
                store,
                worker_end,
            );
            *WORKER.lock().unwrap_or_else(|e| e.into_inner()) = Some(worker);
            StartupInitResult {
                bridge: Some(ui_end),
                media_cache_dir: paths.media_cache_dir,
                startup_error: None,
                available_backup: None,
                video_display: Some(video_display),
            }
        }
        Err(error) => {
            tracing::error!(%error, "could not open the app database");
            let available_backup = matches!(error, crate::storage::StorageError::Corrupt(_))
                .then(|| crate::storage::backup::latest_valid_backup(&paths.app_db))
                .flatten();
            let startup_error =
                db_open_error_message(&paths.data_dir, available_backup.as_ref(), &error);
            StartupInitResult {
                bridge: None,
                media_cache_dir: paths.media_cache_dir,
                startup_error: Some(startup_error),
                available_backup,
                video_display: None,
            }
        }
    }
}

fn db_open_error_message(
    data_dir: &std::path::Path,
    available_backup: Option<&crate::domain::DatabaseBackupInfo>,
    error: &crate::storage::StorageError,
) -> String {
    match error {
        crate::storage::StorageError::UnsupportedSchema { found, supported } => format!(
            "Couldn't open the message database because it uses a newer schema version ({found}; this app supports up to {supported}). Update whatsapp-rune and retry."
        ),
        crate::storage::StorageError::Corrupt(_) => {
            if let Some(latest) = available_backup {
                format!(
                    "The message database appears to be corrupt ({error}). A verified backup ({}) is available in {}. You can restore the backup and retry.",
                    latest.file_name,
                    data_dir.display(),
                )
            } else {
                format!(
                    "The message database appears to be corrupt ({error}). No verified backup is available in {}.",
                    data_dir.display(),
                )
            }
        }
        _ => format!(
            "Couldn't open the message database ({error}). Check disk space and file permissions, then retry.",
        ),
    }
}
