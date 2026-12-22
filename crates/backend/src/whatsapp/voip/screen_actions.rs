use super::*;
use crate::media::{ScreenShareProvider, VoipVideoError};

fn screen_share_supported(handle: &CallHandle) -> bool {
    handle
        .group_state()
        .and_then(|state| state.snapshot().cloned())
        .is_some_and(|snapshot| snapshot.media == "video")
}

async fn stop_capture_async(io: Arc<dyn VoipVideoIo>) {
    let _ = tokio::task::spawn_blocking(move || io.stop_screen()).await;
}

async fn restart_camera_async(
    io: &Arc<dyn VoipVideoIo>,
    camera: Option<String>,
) -> Result<(), VoipVideoError> {
    let io = io.clone();
    tokio::task::spawn_blocking(move || io.restart_camera(camera))
        .await
        .map_err(|_| VoipVideoError::new("Couldn't turn on the camera."))?
}

async fn restore_after_screen(
    core: &Arc<Core>,
    inner: &Arc<Mutex<VoipInner>>,
    seq: u64,
    handle: &CallHandle,
    io: &Arc<dyn VoipVideoIo>,
    return_to: ScreenReturnRole,
) -> Result<(), String> {
    match return_to {
        ScreenReturnRole::Camera => {
            match restart_camera_async(io, core.settings().video_camera).await {
                Ok(()) => {
                    if let Some(state) = apply_local_video(core, inner, seq, LocalVideoEvent::ScreenStopped) {
                        core.emit(BackendEvent::ActiveCallUpdated(Some(state)));
                    }
                    Ok(())
                }
                Err(error) => {
                    let _ = handle.stop_video().await;
                    if let Some(state) = apply_local_video(core, inner, seq, LocalVideoEvent::ScreenStopped) {
                        core.emit(BackendEvent::ActiveCallUpdated(Some(state)));
                    }
                    if let Some(state) = apply_local_video(core, inner, seq, LocalVideoEvent::CameraStopped) {
                        core.emit(BackendEvent::ActiveCallUpdated(Some(state)));
                    }
                    Err(error.message().to_owned())
                }
            }
        }
        ScreenReturnRole::Off => {
            if let Err(error) = handle.stop_video().await {
                tracing::warn!(%error, "could not stop call video after screen share");
            }
            if let Some(state) = apply_local_video(core, inner, seq, LocalVideoEvent::ScreenStopped) {
                core.emit(BackendEvent::ActiveCallUpdated(Some(state)));
            }
            Ok(())
        }
    }
}

pub(super) fn start_screen_share_task(
    core: Arc<Core>,
    inner: Arc<Mutex<VoipInner>>,
    seq: u64,
    handle: CallHandle,
    io: Option<Arc<dyn VoipVideoIo>>,
    action_lock: Arc<tokio::sync::Mutex<()>>,
    provider: Arc<dyn ScreenShareProvider>,
) -> tokio::task::JoinHandle<Result<(), String>> {
    tokio::spawn(async move {
        let _action = action_lock.lock().await;
        let (return_to, io) = {
            let guard = lock_voip(&inner);
            let CallSlot::Active(active) = &guard.slot else {
                return Ok(());
            };
            if active.seq != seq {
                return Ok(());
            }
            let return_to = match active.local_video {
                LocalVideoState::Off => ScreenReturnRole::Off,
                LocalVideoState::Camera => ScreenReturnRole::Camera,
                _ => return Ok(()),
            };
            if !screen_share_supported(&handle) {
                return Err("Screen sharing is available in group video calls and video call links.".to_owned());
            }
            let Some(io) = io else {
                return Err("Video calling is unavailable.".to_owned());
            };
            (return_to, io)
        };
        if let Some(state) = apply_local_video(&core, &inner, seq, LocalVideoEvent::StartScreen) {
            core.emit(BackendEvent::ActiveCallUpdated(Some(state)));
        }
        let acquired = {
            let provider = provider.clone();
            tokio::task::spawn_blocking(move || provider.acquire()).await
        };
        let lease = match acquired {
            Ok(Ok(lease)) => lease,
            Ok(Err(error)) => {
                if let Some(state) =
                    apply_local_video(&core, &inner, seq, LocalVideoEvent::ScreenStartFailed)
                {
                    core.emit(BackendEvent::ActiveCallUpdated(Some(state)));
                }
                return Err(error.message().to_owned());
            }
            Err(_) => {
                if let Some(state) =
                    apply_local_video(&core, &inner, seq, LocalVideoEvent::ScreenStartFailed)
                {
                    core.emit(BackendEvent::ActiveCallUpdated(Some(state)));
                }
                return Err("Couldn't start screen sharing.".to_owned());
            }
        };
        let still_active = {
            let guard = lock_voip(&inner);
            matches!(
                &guard.slot,
                CallSlot::Active(active)
                    if active.seq == seq && matches!(active.local_video, LocalVideoState::StartingScreen { .. })
            )
        };
        if !still_active {
            drop(lease);
            return Ok(());
        }
        let started = {
            let io = io.clone();
            tokio::task::spawn_blocking(move || io.start_screen(lease)).await
        };
        if !matches!(started, Ok(Ok(()))) {
            let message = match started {
                Ok(Err(error)) => error.message().to_owned(),
                _ => "Couldn't start screen sharing.".to_owned(),
            };
            let _ = stop_capture_async(io).await;
            if let Some(state) =
                apply_local_video(&core, &inner, seq, LocalVideoEvent::ScreenStartFailed)
            {
                core.emit(BackendEvent::ActiveCallUpdated(Some(state)));
            }
            return Err(message);
        }
        let mut enabled_plane = false;
        if matches!(return_to, ScreenReturnRole::Off) {
            if let Err(error) = handle.start_video(io.source(), io.sink()).await {
                tracing::warn!(%error, "could not enable video plane for screen sharing");
                let _ = stop_capture_async(io.clone()).await;
                if let Some(state) =
                    apply_local_video(&core, &inner, seq, LocalVideoEvent::ScreenStartFailed)
                {
                    core.emit(BackendEvent::ActiveCallUpdated(Some(state)));
                }
                return Err("Couldn't start screen sharing. Please try again.".to_owned());
            }
            enabled_plane = true;
        }
        if let Err(error) = handle.start_screen_share(None).await {
            tracing::warn!(%error, "could not announce screen share");
            let _ = stop_capture_async(io.clone()).await;
            if enabled_plane {
                let _ = handle.stop_video().await;
            } else if matches!(return_to, ScreenReturnRole::Camera) {
                let _ = restart_camera_async(&io, core.settings().video_camera).await;
            }
            if let Some(state) =
                apply_local_video(&core, &inner, seq, LocalVideoEvent::ScreenStartFailed)
            {
                core.emit(BackendEvent::ActiveCallUpdated(Some(state)));
            }
            return Err("Couldn't start screen sharing. Please try again.".to_owned());
        }
        if let Some(state) = apply_local_video(&core, &inner, seq, LocalVideoEvent::ScreenStarted) {
            core.emit(BackendEvent::ActiveCallUpdated(Some(state)));
        }
        Ok(())
    })
}

pub(super) fn stop_screen_share_task(
    core: Arc<Core>,
    inner: Arc<Mutex<VoipInner>>,
    seq: u64,
    handle: CallHandle,
    io: Option<Arc<dyn VoipVideoIo>>,
    action_lock: Arc<tokio::sync::Mutex<()>>,
) -> tokio::task::JoinHandle<Result<(), String>> {
    tokio::spawn(async move {
        let _action = action_lock.lock().await;
        let (return_to, io) = {
            let guard = lock_voip(&inner);
            let CallSlot::Active(active) = &guard.slot else {
                return Ok(());
            };
            if active.seq != seq {
                return Ok(());
            }
            let LocalVideoState::Screen { return_to } = active.local_video else {
                return Ok(());
            };
            let Some(io) = io else {
                return Err("Video calling is unavailable.".to_owned());
            };
            (return_to, io)
        };
        if let Some(state) = apply_local_video(&core, &inner, seq, LocalVideoEvent::StopScreen) {
            core.emit(BackendEvent::ActiveCallUpdated(Some(state)));
        }
        stop_capture_async(io.clone()).await;
        let signal_error = handle.stop_screen_share().await.err();
        let restore: Result<(), String> = restore_after_screen(
            &core,
            &inner,
            seq,
            &handle,
            &io,
            return_to,
        )
        .await;
        if let Some(error) = signal_error {
            tracing::warn!(%error, "could not announce screen share stop");
            return Err("Couldn't tell others you stopped sharing".to_owned());
        }
        restore
    })
}

pub(super) async fn stop_screen_after_capture_failure(
    core: &Arc<Core>,
    inner: &Arc<Mutex<VoipInner>>,
    seq: u64,
    handle: &CallHandle,
    io: &Arc<dyn VoipVideoIo>,
    action_lock: tokio::sync::OwnedMutexGuard<()>,
    message: String,
) {
    let _action = action_lock;
    let return_to = {
        let guard = lock_voip(inner);
        let CallSlot::Active(active) = &guard.slot else {
            return;
        };
        if active.seq != seq {
            return;
        }
        match active.local_video {
            LocalVideoState::Screen { return_to } => return_to,
            _ => return,
        }
    };
    if let Some(state) = apply_local_video(core, inner, seq, LocalVideoEvent::CaptureFailed) {
        core.emit(BackendEvent::ActiveCallUpdated(Some(state)));
    }
    stop_capture_async(io.clone()).await;
    if let Err(error) = handle.stop_screen_share().await {
        tracing::warn!(%error, "could not tell peer that screen share stopped");
    }
    let restore = restore_after_screen(core, inner, seq, handle, io, return_to).await;
    toast(core, message, true);
    if let Err(message) = restore {
        toast(core, message, true);
    }
}

impl VoipManager {
    pub fn start_call_screen_share(&self, core: &Arc<Core>) {
        let Some((seq, handle, io, lock)) = ({
            let guard = lock_voip(&self.inner);
            match &guard.slot {
                CallSlot::Active(active) => Some((
                    active.seq,
                    active.handle.clone(),
                    active.video.io.clone(),
                    active.video.lock.clone(),
                )),
                _ => None,
            }
        }) else {
            return;
        };
        let core = core.clone();
        let inner = self.inner.clone();
        let provider = self.screen.clone();
        tokio::spawn(async move {
            match start_screen_share_task(
                core.clone(),
                inner,
                seq,
                handle,
                io,
                lock,
                provider,
            )
            .await
            {
                Ok(Ok(())) => {}
                Ok(Err(message)) => toast(&core, message, true),
                Err(_) => toast(&core, "Couldn't start screen sharing.", true),
            }
        });
    }

    pub fn stop_call_screen_share(&self, core: &Arc<Core>) {
        let Some((seq, handle, io, lock)) = ({
            let guard = lock_voip(&self.inner);
            match &guard.slot {
                CallSlot::Active(active) => Some((
                    active.seq,
                    active.handle.clone(),
                    active.video.io.clone(),
                    active.video.lock.clone(),
                )),
                _ => None,
            }
        }) else {
            return;
        };
        let core = core.clone();
        let inner = self.inner.clone();
        tokio::spawn(async move {
            match stop_screen_share_task(core.clone(), inner, seq, handle, io, lock).await {
                Ok(Ok(())) => {}
                Ok(Err(message)) => toast(&core, message, true),
                Err(_) => toast(&core, "Couldn't stop screen sharing.", true),
            }
        });
    }
}
