use std::sync::Arc;

use whatsapp_rust::voip::{
    CallHandle, KeyframeUrgency, VideoState as PeerSignalState, VideoUpgradeToken,
};

use super::video_state::{peer_state_event, step_video, VideoEffect, VideoEvent, VideoState};
use super::*;
use crate::media::voip_video::{VoipVideoError, VoipVideoIo, VoipVideoOpener, VoipVideoRequest};
use whatsapp_rust::async_channel::Sender;

pub(super) fn attach_keyframe_requester(handle: &CallHandle, io: &dyn VoipVideoIo) {
    let handle = handle.clone();
    io.set_keyframe_requester(Arc::new(move || {
        handle.request_peer_keyframe(KeyframeUrgency::Immediate);
    }));
}

pub(super) fn open_call_video(
    core: &Core,
    opener: &Arc<dyn VoipVideoOpener>,
    failures: Option<Sender<VoipVideoError>>,
) -> Result<Box<dyn VoipVideoIo>, String> {
    open_call_video_with(core, opener, failures, false)
}

fn open_call_video_with(
    core: &Core,
    opener: &Arc<dyn VoipVideoOpener>,
    failures: Option<Sender<VoipVideoError>>,
    defer_camera: bool,
) -> Result<Box<dyn VoipVideoIo>, String> {
    let request = VoipVideoRequest {
        camera: core.settings().video_camera,
        failures,
        defer_camera,
    };
    opener.open(request).map_err(|error| {
        tracing::warn!(%error, "could not start call video");
        error.message().to_owned()
    })
}

pub(super) async fn open_call_video_async(
    core: &Arc<Core>,
    opener: &Arc<dyn VoipVideoOpener>,
    failures: Option<Sender<VoipVideoError>>,
) -> Result<Box<dyn VoipVideoIo>, String> {
    let core = core.clone();
    let opener = opener.clone();
    tokio::task::spawn_blocking(move || open_call_video(&core, &opener, failures))
        .await
        .map_err(|_| "Couldn't start video capture.".to_owned())?
}

pub(super) async fn open_call_video_deferred_async(
    core: &Arc<Core>,
    opener: &Arc<dyn VoipVideoOpener>,
    failures: Option<Sender<VoipVideoError>>,
) -> Result<Box<dyn VoipVideoIo>, String> {
    let core = core.clone();
    let opener = opener.clone();
    tokio::task::spawn_blocking(move || open_call_video_with(&core, &opener, failures, true))
        .await
        .map_err(|_| "Couldn't start video capture.".to_owned())?
}

async fn restart_camera_async(
    io: &Arc<dyn VoipVideoIo>,
    camera: Option<String>,
) -> Result<(), String> {
    let io = io.clone();
    tokio::task::spawn_blocking(move || io.restart_camera(camera))
        .await
        .map_err(|_| "Couldn't turn on video. Please try again.".to_owned())?
        .map_err(|error| error.message().to_owned())
}

async fn stop_camera_async(io: Arc<dyn VoipVideoIo>) {
    let _ = tokio::task::spawn_blocking(move || io.stop_camera()).await;
}

pub(super) async fn cleanup_uncommitted_video_io(io: Arc<dyn VoipVideoIo>, newly_opened: bool) {
    if newly_opened {
        stop_io_async(io).await;
    } else {
        stop_camera_async(io).await;
    }
}

pub(super) async fn finish_start_video_attempt(
    core: &Arc<Core>,
    inner: &Arc<Mutex<VoipInner>>,
    seq: u64,
    io: Arc<dyn VoipVideoIo>,
    newly_opened: bool,
    event: VideoEvent,
) -> Result<(), String> {
    let applied = {
        let mut guard = lock_voip(inner);
        match &mut guard.slot {
            CallSlot::Active(active) if active.seq == seq => {
                if active.video.io.is_none() || newly_opened {
                    active.video.io = Some(io.clone());
                }
                Some(apply_video_event(active, event))
            }
            _ => None,
        }
    };
    let Some((snapshot, stop_io)) = applied else {
        cleanup_uncommitted_video_io(io, newly_opened).await;
        return Ok(());
    };
    if let Some(stop_io) = stop_io {
        stop_camera_async(stop_io).await;
    }
    if let Some(state) = snapshot {
        core.emit(BackendEvent::ActiveCallUpdated(Some(state)));
    }
    Ok(())
}

pub(super) async fn stop_io_async(io: Arc<dyn VoipVideoIo>) {
    let _ = tokio::task::spawn_blocking(move || io.stop()).await;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum LocalFailureRoute {
    ScreenRecovery,
    IgnoreTransition,
    CameraFailure,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct VideoEventOutcome {
    pub(super) publish: bool,
    pub(super) stop_camera: bool,
}

pub(super) fn is_screen_share_state(state: super::screen_share::LocalVideoState) -> bool {
    matches!(
        state,
        super::screen_share::LocalVideoState::Screen { .. }
            | super::screen_share::LocalVideoState::StartingScreen { .. }
            | super::screen_share::LocalVideoState::StoppingScreen { .. }
    )
}

fn downgrade_screen_return_to_off(
    state: super::screen_share::LocalVideoState,
) -> super::screen_share::LocalVideoState {
    match state {
        super::screen_share::LocalVideoState::Screen { .. } => {
            super::screen_share::LocalVideoState::Screen {
                return_to: super::screen_share::ScreenReturnRole::Off,
            }
        }
        super::screen_share::LocalVideoState::StartingScreen { .. } => {
            super::screen_share::LocalVideoState::StartingScreen {
                return_to: super::screen_share::ScreenReturnRole::Off,
            }
        }
        other => other,
    }
}

pub(super) fn classify_local_failure(
    local_video: super::screen_share::LocalVideoState,
) -> LocalFailureRoute {
    match local_video {
        super::screen_share::LocalVideoState::Screen { .. }
        | super::screen_share::LocalVideoState::StartingScreen { .. } => {
            LocalFailureRoute::ScreenRecovery
        }
        super::screen_share::LocalVideoState::StoppingScreen { .. } => {
            LocalFailureRoute::IgnoreTransition
        }
        super::screen_share::LocalVideoState::Off
        | super::screen_share::LocalVideoState::Camera => LocalFailureRoute::CameraFailure,
    }
}

pub(super) fn can_start_camera(
    video: VideoState,
    local_video: super::screen_share::LocalVideoState,
) -> bool {
    !video.local_camera_on() && !is_screen_share_state(local_video)
}

pub(super) fn can_stop_camera(
    video: VideoState,
    local_video: super::screen_share::LocalVideoState,
) -> bool {
    video.local_camera_on() && !is_screen_share_state(local_video)
}

pub(super) fn apply_video_event_state(
    video: &mut VideoState,
    prompt_seq: &mut u64,
    local_video: &mut super::screen_share::LocalVideoState,
    call_state: &mut ActiveCallState,
    event: VideoEvent,
) -> VideoEventOutcome {
    let previous_token = video.peer_request_token();
    let (next, effects) = step_video(*video, event);
    *video = next;
    let next_token = next.peer_request_token();
    if next_token.is_some() && next_token != previous_token {
        *prompt_seq = prompt_seq.wrapping_add(1).max(1);
        call_state.video_prompt = *prompt_seq;
    }
    call_state.video = next.to_domain();
    if matches!(next, VideoState::On(_) | VideoState::PeerOnly) {
        call_state.is_video = true;
    }
    if matches!(
        *local_video,
        super::screen_share::LocalVideoState::Off | super::screen_share::LocalVideoState::Camera
    ) {
        let local_event = if next.local_camera_on() {
            super::screen_share::LocalVideoEvent::CameraStarted
        } else {
            super::screen_share::LocalVideoEvent::CameraStopped
        };
        let (next_local, _) = super::screen_share::step_local_video(*local_video, local_event);
        *local_video = next_local;
        call_state.local_video_state = next_local.to_domain();
    }
    let mut publish = effects.contains(&VideoEffect::Publish);
    let stop_camera = if effects.contains(&VideoEffect::StopLocalCamera) {
        if is_screen_share_state(*local_video) {
            let next_local = downgrade_screen_return_to_off(*local_video);
            if next_local != *local_video {
                *local_video = next_local;
                call_state.local_video_state = next_local.to_domain();
                publish = true;
            }
            false
        } else {
            true
        }
    } else {
        false
    };
    VideoEventOutcome {
        publish,
        stop_camera,
    }
}

pub(super) fn apply_video_event(
    active: &mut ActiveCall,
    event: VideoEvent,
) -> (Option<ActiveCallState>, Option<Arc<dyn VoipVideoIo>>) {
    let outcome = apply_video_event_state(
        &mut active.video.state,
        &mut active.video.prompt_seq,
        &mut active.local_video,
        &mut active.state,
        event,
    );
    let stop_camera = outcome
        .stop_camera
        .then(|| active.video.io.clone())
        .flatten();
    (outcome.publish.then(|| active.state.clone()), stop_camera)
}

async fn update_video_event(
    core: &Arc<Core>,
    inner: &Arc<Mutex<VoipInner>>,
    seq: u64,
    event: VideoEvent,
) -> Option<ActiveCallState> {
    let (snapshot, io) = {
        let mut guard = lock_voip(inner);
        let CallSlot::Active(active) = &mut guard.slot else {
            return None;
        };
        if active.seq != seq {
            return None;
        }
        apply_video_event(active, event)
    };
    if let Some(io) = io {
        stop_camera_async(io).await;
    }
    if let Some(state) = snapshot {
        core.emit(BackendEvent::ActiveCallUpdated(Some(state.clone())));
        Some(state)
    } else {
        None
    }
}

pub(super) struct PeerVideoDecision {
    pub(super) snapshot: Option<ActiveCallState>,
    pub(super) stop_camera: bool,
    pub(super) notice: Option<&'static str>,
}

pub(super) fn apply_peer_video_event(
    video: &mut VideoState,
    prompt_seq: &mut u64,
    local_video: &mut super::screen_share::LocalVideoState,
    call_state: &mut ActiveCallState,
    event: VideoEvent,
) -> Option<PeerVideoDecision> {
    if call_state.is_group {
        return None;
    }
    let previous = *video;
    let outcome = apply_video_event_state(video, prompt_seq, local_video, call_state, event);
    let notice = if previous.local_camera_requesting() && event == VideoEvent::PeerRejected {
        Some("Video request was declined")
    } else if previous.local_camera_requesting() && event == VideoEvent::PeerWithdrew {
        Some("Video request was cancelled")
    } else {
        None
    };
    Some(PeerVideoDecision {
        snapshot: outcome.publish.then(|| call_state.clone()),
        stop_camera: outcome.stop_camera,
        notice,
    })
}

pub(super) async fn handle_peer_video_state(
    core: &Arc<Core>,
    inner: &Arc<Mutex<VoipInner>>,
    seq: u64,
    state: PeerSignalState,
    token: Option<VideoUpgradeToken>,
) {
    let Some(event) = peer_state_event(state, token) else {
        return;
    };
    let (snapshot, io, notice) = {
        let mut guard = lock_voip(inner);
        let CallSlot::Active(active) = &mut guard.slot else {
            return;
        };
        if active.seq != seq || active.state.is_group {
            return;
        }
        let Some(decision) = apply_peer_video_event(
            &mut active.video.state,
            &mut active.video.prompt_seq,
            &mut active.local_video,
            &mut active.state,
            event,
        ) else {
            return;
        };
        let io = decision
            .stop_camera
            .then(|| active.video.io.clone())
            .flatten();
        (decision.snapshot, io, decision.notice)
    };
    if let Some(io) = io {
        stop_camera_async(io).await;
    }
    if let Some(state) = snapshot {
        core.emit(BackendEvent::ActiveCallUpdated(Some(state)));
    }
    if let Some(message) = notice {
        toast(core, message, false);
    }
}

pub(super) async fn handle_local_video_failure(
    core: &Arc<Core>,
    inner: &Arc<Mutex<VoipInner>>,
    seq: u64,
    handle: CallHandle,
    message: String,
) {
    let Some(action_lock) = ({
        let guard = lock_voip(inner);
        match &guard.slot {
            CallSlot::Active(active) if active.seq == seq => Some(active.video.lock.clone()),
            _ => None,
        }
    }) else {
        return;
    };
    let action_guard = action_lock.lock_owned().await;
    let failure_route = {
        let guard = lock_voip(inner);
        match &guard.slot {
            CallSlot::Active(active) if active.seq == seq => Some((
                classify_local_failure(active.local_video),
                active.video.io.clone(),
            )),
            _ => None,
        }
    };
    match failure_route {
        Some((LocalFailureRoute::ScreenRecovery, Some(io))) => {
            stop_screen_after_capture_failure(
                core,
                inner,
                seq,
                &handle,
                &io,
                action_guard,
                message,
            )
            .await;
            return;
        }
        Some((LocalFailureRoute::ScreenRecovery, None))
        | Some((LocalFailureRoute::IgnoreTransition, _))
        | None => return,
        Some((LocalFailureRoute::CameraFailure, _)) => {}
    }
    let _action_guard = action_guard;
    let (snapshot, io) = {
        let mut guard = lock_voip(inner);
        let CallSlot::Active(active) = &mut guard.slot else {
            return;
        };
        if active.seq != seq || !active.video.state.local_camera_on() {
            return;
        }
        apply_video_event(active, VideoEvent::LocalFailed)
    };
    if let Some(io) = io {
        stop_camera_async(io).await;
    }
    if let Some(state) = snapshot {
        core.emit(BackendEvent::ActiveCallUpdated(Some(state)));
    }
    toast(core, message, true);
    if let Err(error) = handle.stop_video().await {
        tracing::warn!(%error, "could not stop call video after camera failure");
    }
}

fn camera_setting(core: &Core) -> Option<String> {
    core.settings().video_camera
}

#[allow(clippy::too_many_arguments)]
async fn accept_call_video_locked(
    core: &Arc<Core>,
    inner: &Arc<Mutex<VoipInner>>,
    opener: &Arc<dyn VoipVideoOpener>,
    seq: u64,
    handle: CallHandle,
    existing_io: Option<Arc<dyn VoipVideoIo>>,
    token: VideoUpgradeToken,
    failures: Sender<VoipVideoError>,
) -> Result<(), String> {
    {
        let guard = lock_voip(inner);
        let CallSlot::Active(active) = &guard.slot else {
            return Ok(());
        };
        if active.seq != seq || active.video.state.peer_request_token() != Some(token) {
            return Err("That video request is no longer available".to_owned());
        }
    }
    let (io, newly_opened) = match existing_io {
        Some(io) => match restart_camera_async(&io, camera_setting(core)).await {
            Ok(()) => (io, false),
            Err(message) => return Err(message),
        },
        None => {
            let boxed = open_call_video_async(core, opener, Some(failures)).await?;
            (Arc::from(boxed), true)
        }
    };
    attach_keyframe_requester(&handle, io.as_ref());
    match handle.accept_video(token, io.source(), io.sink()).await {
        Ok(()) => {
            let applied = {
                let mut guard = lock_voip(inner);
                match &mut guard.slot {
                    CallSlot::Active(active) if active.seq == seq => {
                        if newly_opened || active.video.io.is_none() {
                            active.video.io = Some(io.clone());
                        }
                        Some(apply_video_event(active, VideoEvent::LocalAcceptCompleted))
                    }
                    _ => None,
                }
            };
            let Some((snapshot, stop_io)) = applied else {
                stop_io_async(io).await;
                return Ok(());
            };
            if let Some(stop_io) = stop_io {
                stop_camera_async(stop_io).await;
            }
            if let Some(state) = snapshot {
                core.emit(BackendEvent::ActiveCallUpdated(Some(state)));
            }
            Ok(())
        }
        Err(error) => {
            tracing::warn!(%error, "could not accept video upgrade");
            let states = handle.video_states();
            let stale = states.is_none_or(|(_, peer)| !peer.is_upgrade_request());
            if newly_opened {
                stop_io_async(io).await;
            } else {
                stop_camera_async(io).await;
            }
            if stale {
                let (snapshot, stop_io) = {
                    let mut guard = lock_voip(inner);
                    let CallSlot::Active(active) = &mut guard.slot else {
                        return Err("That video request is no longer available".to_owned());
                    };
                    if active.seq != seq {
                        return Err("That video request is no longer available".to_owned());
                    }
                    apply_video_event(active, VideoEvent::LocalAcceptExpired)
                };
                if let Some(stop_io) = stop_io {
                    stop_camera_async(stop_io).await;
                }
                if let Some(state) = snapshot {
                    core.emit(BackendEvent::ActiveCallUpdated(Some(state)));
                }
                return Err("That video request is no longer available".to_owned());
            }
            Err("Couldn't turn on video. Please try again.".to_owned())
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum StartVideoKind {
    AlreadyUpgrading,
    StartCall,
    ResumeCall,
    AlreadyActive,
}

pub(super) fn start_video_completion_event(is_group: bool, kind: StartVideoKind) -> VideoEvent {
    match kind {
        StartVideoKind::AlreadyUpgrading => VideoEvent::LocalStartRequested,
        StartVideoKind::StartCall if is_group => VideoEvent::LocalStarted,
        StartVideoKind::StartCall => VideoEvent::LocalStartRequested,
        StartVideoKind::ResumeCall => VideoEvent::LocalResumed,
        StartVideoKind::AlreadyActive => VideoEvent::LocalStarted,
    }
}

async fn start_call_video_task(
    core: &Arc<Core>,
    inner: &Arc<Mutex<VoipInner>>,
    opener: Arc<dyn VoipVideoOpener>,
) -> Result<(), String> {
    let (seq, action_lock) = {
        let guard = lock_voip(inner);
        let CallSlot::Active(active) = &guard.slot else {
            return Ok(());
        };
        if !can_start_camera(active.video.state, active.local_video) {
            return Ok(());
        }
        (active.seq, active.video.lock.clone())
    };
    let _action_guard = action_lock.lock().await;
    let (handle, existing_io, state, failures, is_group) = {
        let guard = lock_voip(inner);
        let CallSlot::Active(active) = &guard.slot else {
            return Ok(());
        };
        if active.seq != seq || is_screen_share_state(active.local_video) {
            return Ok(());
        }
        (
            active.handle.clone(),
            active.video.io.clone(),
            active.video.state,
            active.video.failures.clone(),
            active.state.is_group,
        )
    };
    if let Some(token) = state.peer_request_token() {
        return accept_call_video_locked(
            core,
            inner,
            &opener,
            seq,
            handle,
            existing_io,
            token,
            failures,
        )
        .await;
    }
    if state.local_camera_on() {
        return Ok(());
    }
    let (io, newly_opened) = if let Some(io) = existing_io {
        if let Err(message) = restart_camera_async(&io, camera_setting(core)).await {
            update_video_event(core, inner, seq, VideoEvent::LocalFailed).await;
            return Err(message);
        }
        (io, false)
    } else {
        match open_call_video_async(core, &opener, Some(failures)).await {
            Ok(boxed) => (Arc::from(boxed), true),
            Err(message) => {
                update_video_event(core, inner, seq, VideoEvent::LocalFailed).await;
                return Err(message);
            }
        }
    };
    attach_keyframe_requester(&handle, io.as_ref());
    let Some((self_state, peer_state)) = handle.video_states() else {
        cleanup_uncommitted_video_io(io, newly_opened).await;
        return Ok(());
    };
    if peer_state.is_upgrade_request() {
        cleanup_uncommitted_video_io(io, newly_opened).await;
        return Err("That video request is no longer available".to_owned());
    }
    let result = if self_state.is_upgrade_request() {
        Ok(start_video_completion_event(is_group, StartVideoKind::AlreadyUpgrading))
    } else if self_state.is_inactive_for_call_mode() && peer_state.is_inactive_for_call_mode() {
        handle
            .start_video(io.source(), io.sink())
            .await
            .map(|()| start_video_completion_event(is_group, StartVideoKind::StartCall))
    } else if self_state.is_inactive_for_call_mode() {
        handle
            .resume_video(io.source(), io.sink())
            .await
            .map(|()| start_video_completion_event(is_group, StartVideoKind::ResumeCall))
    } else {
        Ok(start_video_completion_event(is_group, StartVideoKind::AlreadyActive))
    };
    match result {
        Ok(event) => finish_start_video_attempt(core, inner, seq, io, newly_opened, event).await,
        Err(error) => {
            tracing::warn!(%error, "could not start call video");
            cleanup_uncommitted_video_io(io, newly_opened).await;
            update_video_event(core, inner, seq, VideoEvent::LocalFailed).await;
            Err("Couldn't turn on video. Please try again.".to_owned())
        }
    }
}

async fn stop_call_video_task(core: &Arc<Core>, inner: &Arc<Mutex<VoipInner>>) {
    let (seq, handle, action_lock, io) = {
        let guard = lock_voip(inner);
        let CallSlot::Active(active) = &guard.slot else {
            return;
        };
        if !can_stop_camera(active.video.state, active.local_video) {
            return;
        }
        (
            active.seq,
            active.handle.clone(),
            active.video.lock.clone(),
            active.video.io.clone(),
        )
    };
    let _action_guard = action_lock.lock().await;
    {
        let guard = lock_voip(inner);
        let CallSlot::Active(active) = &guard.slot else {
            return;
        };
        if active.seq != seq || !can_stop_camera(active.video.state, active.local_video) {
            return;
        }
    }
    if let Some(io) = io {
        stop_camera_async(io).await;
    }
    if let Err(error) = handle.stop_video().await {
        tracing::warn!(%error, "could not stop call video");
    }
    update_video_event(core, inner, seq, VideoEvent::LocalStopped).await;
}

impl VoipManager {
    pub fn start_call_video(&self, core: &Arc<Core>) {
        let core = core.clone();
        let inner = self.inner.clone();
        let opener = self.video.clone();
        tokio::spawn(async move {
            if let Err(message) = start_call_video_task(&core, &inner, opener).await {
                toast(&core, message, true);
            }
        });
    }

    pub fn accept_call_video(&self, core: &Arc<Core>) {
        let core = core.clone();
        let inner = self.inner.clone();
        let opener = self.video.clone();
        tokio::spawn(async move {
            let Some((seq, handle, action_lock, token)) = ({
                let guard = lock_voip(&inner);
                match &guard.slot {
                    CallSlot::Active(active) => {
                        active.video.state.peer_request_token().map(|token| {
                            (
                                active.seq,
                                active.handle.clone(),
                                active.video.lock.clone(),
                                token,
                            )
                        })
                    }
                    _ => None,
                }
            }) else {
                toast(&core, "That video request is no longer available", true);
                return;
            };
            let _action_guard = action_lock.lock().await;
            let existing_io = {
                let guard = lock_voip(&inner);
                match &guard.slot {
                    CallSlot::Active(active)
                        if active.seq == seq
                            && active.video.state.peer_request_token() == Some(token) =>
                    {
                        active.video.io.clone()
                    }
                    _ => {
                        toast(&core, "That video request is no longer available", true);
                        return;
                    }
                }
            };
            let failures = {
                let guard = lock_voip(&inner);
                match &guard.slot {
                    CallSlot::Active(active) if active.seq == seq => {
                        Some(active.video.failures.clone())
                    }
                    _ => None,
                }
            };
            let Some(failures) = failures else {
                toast(&core, "That video request is no longer available", true);
                return;
            };
            if let Err(message) = accept_call_video_locked(
                &core,
                &inner,
                &opener,
                seq,
                handle,
                existing_io,
                token,
                failures,
            )
            .await
            {
                toast(&core, message, true);
            }
        });
    }

    pub fn stop_call_video(&self, core: &Arc<Core>) {
        let core = core.clone();
        let inner = self.inner.clone();
        tokio::spawn(async move {
            stop_call_video_task(&core, &inner).await;
        });
    }

    pub fn load_call_cameras(&self, core: &Arc<Core>) {
        let core = core.clone();
        tokio::spawn(async move {
            let cameras = tokio::task::spawn_blocking(crate::media::voip_video::list_cameras)
                .await
                .unwrap_or_default();
            core.emit(BackendEvent::CallCamerasLoaded(cameras));
        });
    }
}
