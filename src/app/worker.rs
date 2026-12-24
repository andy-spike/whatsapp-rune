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

pub(super) fn init_worker_and_cache(
    wake: &rune::Waker,
) -> (
    Option<AppBridge>,
    PathBuf,
    Option<String>,
    Option<crate::media::CallVideoDisplay>,
) {
    let paths = match AppPaths::resolve().and_then(|p| p.ensure_dirs().map(|()| p)) {
        Ok(paths) => paths,
        Err(error) => {
            tracing::error!(%error, "could not resolve the data directories");
            return (
                None,
                std::env::temp_dir().join(desktop::APP_ID),
                Some(format!("Could not create the data directories: {error}")),
                None,
            );
        }
    };

    let (ui_end, worker_end) = bridge::channel(Some(wake.clone()));
    match SqliteChatStore::open(&paths.app_db) {
        Ok(store) => {
            let store = Arc::new(store);
            let prune_dir = paths.media_cache_dir.clone();
            let prune_store = Arc::clone(&store);
            let _ = std::thread::Builder::new()
                .name("media-cache-prune".into())
                .spawn(move || {
                    use crate::storage::ChatStore;
                    let mut keep: std::collections::HashSet<PathBuf> = match prune_store
                        .irreplaceable_media_paths()
                    {
                        Ok(paths) => paths.into_iter().collect(),
                        Err(error) => {
                            tracing::warn!(%error, "skipping media cache prune: could not read which files are still needed");
                            return;
                        }
                    };
                    for entry in crate::media::StickerCatalog::load(&prune_dir).entries {
                        if !entry.path.as_os_str().is_empty() {
                            keep.insert(entry.path);
                        }
                    }
                    let protected = |path: &std::path::Path| keep.contains(path);
                    match crate::media::prune_cache_paths(
                        &prune_dir,
                        MEDIA_CACHE_MAX_BYTES,
                        &protected,
                    ) {
                        Ok(removed) => {
                            for path in removed {
                                if let Err(error) = prune_store.clear_media_path(&path) {
                                    tracing::warn!(%error, "could not forget a pruned media file");
                                }
                            }
                        }
                        Err(error) => tracing::warn!(%error, "media cache prune failed"),
                    }
                });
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
            (
                Some(ui_end),
                paths.media_cache_dir,
                None,
                Some(video_display),
            )
        }
        Err(error) => {
            tracing::error!(%error, "could not open the app database");
            (
                None,
                paths.media_cache_dir,
                Some(format!("Could not open the message database: {error}")),
                None,
            )
        }
    }
}
