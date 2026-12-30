use super::*;
use crate::media::{ScreenShareCancellation, ScreenShareProvider, VoipVideoError};

fn screen_share_supported(handle: &CallHandle) -> bool {
    handle
        .group_state()
        .and_then(|state| state.snapshot().cloned())
        .is_some_and(|snapshot| snapshot.media == "video")
}

pub(super) async fn stop_capture_async(io: &Arc<dyn VoipVideoIo>) {
    let io = io.clone();
    let _ = tokio::task::spawn_blocking(move || io.stop_screen()).await;
}

fn effective_screen_return_to(
    inner: &Arc<Mutex<VoipInner>>,
    seq: u64,
    fallback: ScreenReturnRole,
) -> ScreenReturnRole {
    let guard = lock_voip(inner);
    match &guard.slot {
        CallSlot::Active(active) if active.seq == seq => match active.local_video {
            LocalVideoState::Screen { return_to }
            | LocalVideoState::StartingScreen { return_to }
            | LocalVideoState::StoppingScreen { return_to } => return_to,
            LocalVideoState::Off => ScreenReturnRole::Off,
            LocalVideoState::Camera => fallback,
        },
        _ => ScreenReturnRole::Off,
    }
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

pub(super) async fn stop_capture_then_lock(
    io: Arc<dyn VoipVideoIo>,
    video_lock: Arc<tokio::sync::Mutex<()>>,
) -> tokio::sync::OwnedMutexGuard<()> {
    stop_capture_async(&io).await;
    video_lock.lock_owned().await
}

async fn rollback_started_capture(
    core: &Arc<Core>,
    inner: &Arc<Mutex<VoipInner>>,
    seq: u64,
    io: &Arc<dyn VoipVideoIo>,
    return_to: ScreenReturnRole,
) -> Result<(), String> {
    stop_capture_async(io).await;
    match effective_screen_return_to(inner, seq, return_to) {
        ScreenReturnRole::Off => Ok(()),
        ScreenReturnRole::Camera => restart_camera_async(io, core.settings().video_camera)
            .await
            .map_err(|error| error.message().to_owned()),
    }
}

fn fail_screen_start(
    inner: &Arc<Mutex<VoipInner>>,
    seq: u64,
    cancel: &Arc<ScreenShareCancellation>,
) -> Option<ActiveCallState> {
    let mut guard = lock_voip(inner);
    let CallSlot::Active(active) = &mut guard.slot else {
        return None;
    };
    if active.seq != seq || !matches!(active.local_video, LocalVideoState::StartingScreen { .. }) {
        return None;
    }
    if !matches!(
        &active.screen_cancel,
        ScreenStartCancel::Active(current) if Arc::ptr_eq(current, cancel)
    ) {
        return None;
    }
    let (next, effects) = step_local_video(active.local_video, LocalVideoEvent::ScreenStartFailed);
    active.local_video = next;
    active.state.local_video_state = next.to_domain();
    active.screen_cancel = ScreenStartCancel::Idle;
    effects
        .iter()
        .any(|effect| matches!(effect, LocalVideoEffect::Publish))
        .then(|| active.state.clone())
}

pub(super) fn apply_failed_camera_restore_state(
    video: &mut VideoState,
    prompt_seq: &mut u64,
    local_video: &mut LocalVideoState,
    call_state: &mut ActiveCallState,
) -> bool {
    let (next_local, screen_effects) =
        step_local_video(*local_video, LocalVideoEvent::ScreenStopped);
    *local_video = next_local;
    call_state.local_video_state = next_local.to_domain();
    let (next_local, camera_effects) =
        step_local_video(*local_video, LocalVideoEvent::CameraStopped);
    *local_video = next_local;
    call_state.local_video_state = next_local.to_domain();
    let video_outcome = apply_video_event_state(
        video,
        prompt_seq,
        local_video,
        call_state,
        VideoEvent::LocalFailed,
    );
    video_outcome.publish
        || screen_effects
            .iter()
            .chain(camera_effects.iter())
            .any(|effect| matches!(effect, LocalVideoEffect::Publish))
}

async fn restore_after_screen(
    core: &Arc<Core>,
    inner: &Arc<Mutex<VoipInner>>,
    seq: u64,
    handle: &CallHandle,
    io: &Arc<dyn VoipVideoIo>,
    return_to: ScreenReturnRole,
) -> Result<(), String> {
    match effective_screen_return_to(inner, seq, return_to) {
        ScreenReturnRole::Camera => {
            match restart_camera_async(io, core.settings().video_camera).await {
                Ok(()) => {
                    if let Some(state) =
                        apply_local_video(core, inner, seq, LocalVideoEvent::ScreenStopped)
                    {
                        core.emit(BackendEvent::ActiveCallUpdated(Some(state)));
                    }
                    Ok(())
                }
                Err(error) => {
                    let _ = handle.stop_video().await;
                    let snapshot = {
                        let mut guard = lock_voip(inner);
                        match &mut guard.slot {
                            CallSlot::Active(active) if active.seq == seq => {
                                let publish = apply_failed_camera_restore_state(
                                    &mut active.video.state,
                                    &mut active.video.prompt_seq,
                                    &mut active.local_video,
                                    &mut active.state,
                                );
                                publish.then(|| active.state.clone())
                            }
                            _ => None,
                        }
                    };
                    if let Some(state) = snapshot {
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
            if let Some(state) =
                apply_local_video(core, inner, seq, LocalVideoEvent::ScreenStopped)
            {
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
    video_lock: Arc<tokio::sync::Mutex<()>>,
    provider: Arc<dyn ScreenShareProvider>,
) -> tokio::task::JoinHandle<Result<(), String>> {
    tokio::spawn(async move {
        let (return_to, io, cancel) = {
            let _guard = video_lock.lock().await;
            let mut guard = lock_voip(&inner);
            let CallSlot::Active(active) = &mut guard.slot else {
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
                return Err(
                    "Screen sharing is available in group video calls and video call links."
                        .to_owned(),
                );
            }
            let Some(io) = io else {
                return Err("Video calling is unavailable.".to_owned());
            };
            let cancel = Arc::new(
                ScreenShareCancellation::new()
                    .map_err(|_| "Couldn't start screen sharing.".to_owned())?,
            );
            let (next, effects) =
                step_local_video(active.local_video, LocalVideoEvent::StartScreen);
            if !effects
                .iter()
                .any(|effect| matches!(effect, LocalVideoEffect::BeginScreenStart))
            {
                return Ok(());
            }
            active.local_video = next;
            active.state.local_video_state = next.to_domain();
            active.screen_cancel = ScreenStartCancel::Active(cancel.clone());
            let state = active.state.clone();
            drop(guard);
            core.emit(BackendEvent::ActiveCallUpdated(Some(state)));
            (return_to, io, cancel)
        };

        let acquired = {
            let provider = provider.clone();
            let cancel = cancel.clone();
            tokio::task::spawn_blocking(move || provider.acquire(&cancel)).await
        };
        let lease = match acquired {
            Ok(Ok(lease)) => lease,
            Ok(Err(error)) => {
                let cancelled = cancel.is_cancelled();
                let _guard = video_lock.lock().await;
                if let Some(state) = fail_screen_start(&inner, seq, &cancel) {
                    core.emit(BackendEvent::ActiveCallUpdated(Some(state)));
                }
                if cancelled {
                    return Ok(());
                }
                return Err(error.message().to_owned());
            }
            Err(_) => {
                let cancelled = cancel.is_cancelled();
                let _guard = video_lock.lock().await;
                if let Some(state) = fail_screen_start(&inner, seq, &cancel) {
                    core.emit(BackendEvent::ActiveCallUpdated(Some(state)));
                }
                if cancelled {
                    return Ok(());
                }
                return Err("Couldn't start screen sharing.".to_owned());
            }
        };

        let _guard = video_lock.lock().await;
        let still_valid = {
            let guard = lock_voip(&inner);
            matches!(
                &guard.slot,
                CallSlot::Active(active)
                    if active.seq == seq
                        && matches!(active.local_video, LocalVideoState::StartingScreen { .. })
                        && matches!(
                            &active.screen_cancel,
                            ScreenStartCancel::Active(current) if Arc::ptr_eq(current, &cancel)
                        )
                        && !cancel.is_cancelled()
            )
        };
        if !still_valid {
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
            let cancelled = cancel.is_cancelled();
            let restore = rollback_started_capture(&core, &inner, seq, &io, return_to).await;
            if let Some(state) = fail_screen_start(&inner, seq, &cancel) {
                core.emit(BackendEvent::ActiveCallUpdated(Some(state)));
            }
            if cancelled {
                return restore;
            }
            return Err(message);
        }
        if cancel.is_cancelled() {
            let restore = rollback_started_capture(&core, &inner, seq, &io, return_to).await;
            if let Some(state) = fail_screen_start(&inner, seq, &cancel) {
                core.emit(BackendEvent::ActiveCallUpdated(Some(state)));
            }
            return restore;
        }

        let mut enabled_plane = false;
        if matches!(return_to, ScreenReturnRole::Off) {
            if let Err(error) = handle.start_video(io.source(), io.sink()).await {
                tracing::warn!(%error, "could not enable video plane for screen sharing");
                let restore = rollback_started_capture(&core, &inner, seq, &io, return_to).await;
                if let Some(state) = fail_screen_start(&inner, seq, &cancel) {
                    core.emit(BackendEvent::ActiveCallUpdated(Some(state)));
                }
                if cancel.is_cancelled() {
                    return restore;
                }
                return Err("Couldn't start screen sharing. Please try again.".to_owned());
            }
            enabled_plane = true;
        }
        if cancel.is_cancelled() {
            if enabled_plane {
                let _ = handle.stop_video().await;
            }
            let restore = rollback_started_capture(&core, &inner, seq, &io, return_to).await;
            if let Some(state) = fail_screen_start(&inner, seq, &cancel) {
                core.emit(BackendEvent::ActiveCallUpdated(Some(state)));
            }
            return restore;
        }

        match handle.start_screen_share(None).await {
            Ok(()) => {
                if cancel.is_cancelled() {
                    let _ = handle.stop_screen_share().await;
                    if enabled_plane {
                        let _ = handle.stop_video().await;
                    }
                    let restore =
                        rollback_started_capture(&core, &inner, seq, &io, return_to).await;
                    if let Some(state) = fail_screen_start(&inner, seq, &cancel) {
                        core.emit(BackendEvent::ActiveCallUpdated(Some(state)));
                    }
                    return restore;
                }
                let state = {
                    let mut guard = lock_voip(&inner);
                    let CallSlot::Active(active) = &mut guard.slot else {
                        return Ok(());
                    };
                    if active.seq != seq {
                        return Ok(());
                    }
                    let (next, effects) =
                        step_local_video(active.local_video, LocalVideoEvent::ScreenStarted);
                    if !effects
                        .iter()
                        .any(|effect| matches!(effect, LocalVideoEffect::Publish))
                    {
                        return Ok(());
                    }
                    active.local_video = next;
                    active.state.local_video_state = next.to_domain();
                    active.screen_cancel = ScreenStartCancel::Idle;
                    active.state.clone()
                };
                core.emit(BackendEvent::ActiveCallUpdated(Some(state)));
                Ok(())
            }
            Err(error) => {
                tracing::warn!(%error, "could not announce screen share");
                let cancelled = cancel.is_cancelled();
                if enabled_plane {
                    let _ = handle.stop_video().await;
                }
                let restore =
                    rollback_started_capture(&core, &inner, seq, &io, return_to).await;
                if let Some(state) = fail_screen_start(&inner, seq, &cancel) {
                    core.emit(BackendEvent::ActiveCallUpdated(Some(state)));
                }
                if cancelled {
                    return restore;
                }
                Err("Couldn't start screen sharing. Please try again.".to_owned())
            }
        }
    })
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum StopScreenDecision {
    Noop,
    CancelledStart(Option<ActiveCallState>),
    StopActiveScreen {
        return_to: ScreenReturnRole,
        state: Option<ActiveCallState>,
    },
}

pub(super) fn step_stop_screen_state(
    local_video: &mut LocalVideoState,
    call_state: &mut ActiveCallState,
    screen_cancel: &mut ScreenStartCancel,
) -> StopScreenDecision {
    match *local_video {
        LocalVideoState::StartingScreen { .. } => {
            let (next, effects) = step_local_video(*local_video, LocalVideoEvent::StopScreen);
            *local_video = next;
            call_state.local_video_state = next.to_domain();
            *screen_cancel = ScreenStartCancel::Idle;
            let state = effects
                .iter()
                .any(|effect| matches!(effect, LocalVideoEffect::Publish))
                .then(|| call_state.clone());
            StopScreenDecision::CancelledStart(state)
        }
        LocalVideoState::Screen { return_to } => {
            let (next, effects) = step_local_video(*local_video, LocalVideoEvent::StopScreen);
            *local_video = next;
            call_state.local_video_state = next.to_domain();
            *screen_cancel = ScreenStartCancel::Idle;
            let state = effects
                .iter()
                .any(|effect| matches!(effect, LocalVideoEffect::Publish))
                .then(|| call_state.clone());
            StopScreenDecision::StopActiveScreen { return_to, state }
        }
        LocalVideoState::Off | LocalVideoState::Camera | LocalVideoState::StoppingScreen { .. } => {
            StopScreenDecision::Noop
        }
    }
}

fn transition_stop_screen_locked(inner: &Arc<Mutex<VoipInner>>, seq: u64) -> StopScreenDecision {
    let mut guard = lock_voip(inner);
    let CallSlot::Active(active) = &mut guard.slot else {
        return StopScreenDecision::Noop;
    };
    if active.seq != seq {
        return StopScreenDecision::Noop;
    }
    step_stop_screen_state(
        &mut active.local_video,
        &mut active.state,
        &mut active.screen_cancel,
    )
}

pub(super) fn stop_screen_share_task(
    core: Arc<Core>,
    inner: Arc<Mutex<VoipInner>>,
    seq: u64,
    handle: CallHandle,
    io: Option<Arc<dyn VoipVideoIo>>,
    video_lock: Arc<tokio::sync::Mutex<()>>,
) -> tokio::task::JoinHandle<Result<(), String>> {
    tokio::spawn(async move {
        let (io, cancel) = {
            let guard = lock_voip(&inner);
            let CallSlot::Active(active) = &guard.slot else {
                return Ok(());
            };
            if active.seq != seq {
                return Ok(());
            }
            match active.local_video {
                LocalVideoState::Screen { .. } => {
                    let Some(io) = io else {
                        return Err("Video calling is unavailable.".to_owned());
                    };
                    (io, None)
                }
                LocalVideoState::StartingScreen { .. } => {
                    let Some(io) = io else {
                        return Err("Video calling is unavailable.".to_owned());
                    };
                    let cancel = match &active.screen_cancel {
                        ScreenStartCancel::Active(cancel) => Some(cancel.clone()),
                        ScreenStartCancel::Idle => None,
                    };
                    (io, cancel)
                }
                _ => return Ok(()),
            }
        };
        if let Some(cancel) = &cancel {
            cancel.cancel();
        }
        let _guard = stop_capture_then_lock(io.clone(), video_lock).await;
        match transition_stop_screen_locked(&inner, seq) {
            StopScreenDecision::Noop => Ok(()),
            StopScreenDecision::CancelledStart(state) => {
                if let Some(state) = state {
                    core.emit(BackendEvent::ActiveCallUpdated(Some(state)));
                }
                Ok(())
            }
            StopScreenDecision::StopActiveScreen { return_to, state } => {
                if let Some(state) = state {
                    core.emit(BackendEvent::ActiveCallUpdated(Some(state)));
                }
                let signal_error = handle.stop_screen_share().await.err();
                let restore =
                    restore_after_screen(&core, &inner, seq, &handle, &io, return_to).await;
                if let Some(error) = signal_error {
                    tracing::warn!(%error, "could not announce screen share stop");
                    return Err("Couldn't tell others you stopped sharing".to_owned());
                }
                restore
            }
        }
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
    let (return_to, was_screen) = {
        let mut guard = lock_voip(inner);
        let CallSlot::Active(active) = &mut guard.slot else {
            return;
        };
        if active.seq != seq {
            return;
        }
        match active.local_video {
            LocalVideoState::Screen { return_to } => (return_to, true),
            LocalVideoState::StartingScreen { return_to } => {
                active.screen_cancel.cancel();
                (return_to, false)
            }
            _ => return,
        }
    };
    if let Some(state) = apply_local_video(core, inner, seq, LocalVideoEvent::CaptureFailed) {
        core.emit(BackendEvent::ActiveCallUpdated(Some(state)));
    }
    if was_screen {
        stop_capture_async(io).await;
        if let Err(error) = handle.stop_screen_share().await {
            tracing::warn!(%error, "could not tell peer that screen share stopped");
        }
    } else {
        stop_capture_async(io).await;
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
