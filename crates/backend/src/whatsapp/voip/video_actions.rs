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

pub(super) async fn stop_io_async(io: Arc<dyn VoipVideoIo>) {
    let _ = tokio::task::spawn_blocking(move || io.stop()).await;
}

pub(super) fn apply_video_event(
    active: &mut ActiveCall,
    event: VideoEvent,
) -> (Option<ActiveCallState>, Option<Arc<dyn VoipVideoIo>>) {
    let previous_token = active.video.state.peer_request_token();
    let (next, effects) = step_video(active.video.state, event);
    active.video.state = next;
    let next_token = next.peer_request_token();
    if next_token.is_some() && next_token != previous_token {
        active.video.prompt_seq = active.video.prompt_seq.wrapping_add(1).max(1);
        active.state.video_prompt = active.video.prompt_seq;
    }
    active.state.video = next.to_domain();
    if matches!(next, VideoState::On(_) | VideoState::PeerOnly) {
        active.state.is_video = true;
    }
    if matches!(
        active.local_video,
        super::screen_share::LocalVideoState::Off | super::screen_share::LocalVideoState::Camera
    ) {
        let event = if next.local_camera_on() {
            super::screen_share::LocalVideoEvent::CameraStarted
        } else {
            super::screen_share::LocalVideoEvent::CameraStopped
        };
        let (next_local, _) = super::screen_share::step_local_video(active.local_video, event);
        active.local_video = next_local;
        active.state.local_video_state = next_local.to_domain();
    }
    let publish = effects.contains(&VideoEffect::Publish);
    let stop_camera = if effects.contains(&VideoEffect::StopLocalCamera) {
        active.video.io.clone()
    } else {
        None
    };
    (publish.then(|| active.state.clone()), stop_camera)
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
        if active.seq != seq {
            return;
        }
        let previous = active.video.state;
        let (snapshot, io) = apply_video_event(active, event);
        let notice = if previous.local_camera_requesting() && event == VideoEvent::PeerRejected {
            Some("Video request was declined")
        } else if previous.local_camera_requesting() && event == VideoEvent::PeerWithdrew {
            Some("Video request was cancelled")
        } else {
            None
        };
        (snapshot, io, notice)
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
    let screen_io = {
        let guard = lock_voip(inner);
        match &guard.slot {
            CallSlot::Active(active)
                if active.seq == seq
                    && matches!(
                        active.local_video,
                        super::screen_share::LocalVideoState::Screen { .. }
                    ) =>
            {
                Some(active.video.io.clone())
            }
            _ => None,
        }
    };
    if let Some(io) = screen_io {
        if let Some(io) = io {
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
        }
        return;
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
        if active.video.state.local_camera_on() {
            return Ok(());
        }
        (active.seq, active.video.lock.clone())
    };
    let _action_guard = action_lock.lock().await;
    let (handle, existing_io, state, failures) = {
        let guard = lock_voip(inner);
        let CallSlot::Active(active) = &guard.slot else {
            return Ok(());
        };
        if active.seq != seq {
            return Ok(());
        }
        (
            active.handle.clone(),
            active.video.io.clone(),
            active.video.state,
            active.video.failures.clone(),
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
        if newly_opened {
            stop_io_async(io).await;
        }
        return Ok(());
    };
    if peer_state.is_upgrade_request() {
        if newly_opened {
            stop_io_async(io).await;
        }
        return Err("That video request is no longer available".to_owned());
    }
    let result = if self_state.is_upgrade_request() {
        Ok(VideoEvent::LocalStartRequested)
    } else if self_state.is_inactive_for_call_mode() && peer_state.is_inactive_for_call_mode() {
        handle
            .start_video(io.source(), io.sink())
            .await
            .map(|()| VideoEvent::LocalStartRequested)
    } else if self_state.is_inactive_for_call_mode() {
        handle
            .resume_video(io.source(), io.sink())
            .await
            .map(|()| VideoEvent::LocalResumed)
    } else {
        Ok(VideoEvent::LocalStarted)
    };
    match result {
        Ok(event) => {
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
                if newly_opened {
                    stop_io_async(io).await;
                }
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
            tracing::warn!(%error, "could not start call video");
            if newly_opened {
                stop_io_async(io).await;
            } else {
                stop_camera_async(io).await;
            }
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
        if !active.video.state.local_camera_on() {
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
        if active.seq != seq || !active.video.state.local_camera_on() {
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
