use std::sync::Arc;

use whatsapp_rust::voip::{
    CallHandle, KeyframeUrgency, VideoState as PeerSignalState, VideoUpgradeToken,
};

use super::video_state::{peer_state_event, step_video, VideoEffect, VideoEvent, VideoState};
use super::*;
use crate::media::voip_video::{VoipVideoIo, VoipVideoOpener, VoipVideoRequest};

pub(super) fn attach_keyframe_requester(handle: &CallHandle, io: &dyn VoipVideoIo) {
    let handle = handle.clone();
    io.set_keyframe_requester(Arc::new(move || {
        handle.request_peer_keyframe(KeyframeUrgency::Immediate);
    }));
}

pub(super) fn open_call_video(
    core: &Core,
    opener: &Arc<dyn VoipVideoOpener>,
) -> Result<Box<dyn VoipVideoIo>, String> {
    let request = VoipVideoRequest {
        camera: core.settings().video_camera,
    };
    opener.open(request).map_err(|error| {
        tracing::warn!(%error, "could not start call video");
        error.message().to_owned()
    })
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
    let publish = effects.contains(&VideoEffect::Publish);
    let stop_camera = if effects.contains(&VideoEffect::StopLocalCamera) {
        active.video.io.clone()
    } else {
        None
    };
    (publish.then(|| active.state.clone()), stop_camera)
}

fn update_video_event(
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
        io.stop_camera();
    }
    if let Some(state) = snapshot {
        core.emit(BackendEvent::ActiveCallUpdated(Some(state.clone())));
        Some(state)
    } else {
        None
    }
}

pub(super) fn handle_peer_video_state(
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
        io.stop_camera();
    }
    if let Some(state) = snapshot {
        core.emit(BackendEvent::ActiveCallUpdated(Some(state)));
    }
    if let Some(message) = notice {
        toast(core, message, false);
    }
}

fn camera_setting(core: &Core) -> Option<String> {
    core.settings().video_camera
}

async fn accept_call_video_locked(
    core: &Arc<Core>,
    inner: &Arc<Mutex<VoipInner>>,
    opener: &Arc<dyn VoipVideoOpener>,
    seq: u64,
    handle: CallHandle,
    existing_io: Option<Arc<dyn VoipVideoIo>>,
    token: VideoUpgradeToken,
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
        Some(io) => match io.restart_camera(camera_setting(core)) {
            Ok(()) => (io, false),
            Err(error) => return Err(error.message().to_owned()),
        },
        None => {
            let boxed = open_call_video(core, opener)?;
            (Arc::from(boxed), true)
        }
    };
    attach_keyframe_requester(&handle, io.as_ref());
    match handle.accept_video(token, io.source(), io.sink()).await {
        Ok(()) => {
            let (snapshot, stop_io) = {
                let mut guard = lock_voip(inner);
                let CallSlot::Active(active) = &mut guard.slot else {
                    drop(guard);
                    io.stop();
                    return Ok(());
                };
                if active.seq != seq {
                    drop(guard);
                    io.stop();
                    return Ok(());
                }
                if newly_opened || active.video.io.is_none() {
                    active.video.io = Some(io.clone());
                }
                apply_video_event(active, VideoEvent::LocalAcceptCompleted)
            };
            if let Some(stop_io) = stop_io {
                stop_io.stop_camera();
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
            if stale {
                if newly_opened {
                    io.stop();
                } else {
                    io.stop_camera();
                }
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
                    stop_io.stop_camera();
                }
                if let Some(state) = snapshot {
                    core.emit(BackendEvent::ActiveCallUpdated(Some(state)));
                }
                return Err("That video request is no longer available".to_owned());
            }
            if newly_opened {
                io.stop();
            } else {
                io.stop_camera();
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
    let (handle, existing_io, state) = {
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
        )
    };
    if let Some(token) = state.peer_request_token() {
        return accept_call_video_locked(core, inner, &opener, seq, handle, existing_io, token)
            .await;
    }
    if state.local_camera_on() {
        return Ok(());
    }
    let (io, newly_opened) = if let Some(io) = existing_io {
        if let Err(error) = io.restart_camera(camera_setting(core)) {
            update_video_event(core, inner, seq, VideoEvent::LocalFailed);
            return Err(error.message().to_owned());
        }
        (io, false)
    } else {
        match open_call_video(core, &opener) {
            Ok(boxed) => (Arc::from(boxed), true),
            Err(message) => {
                update_video_event(core, inner, seq, VideoEvent::LocalFailed);
                return Err(message);
            }
        }
    };
    attach_keyframe_requester(&handle, io.as_ref());
    let Some((self_state, peer_state)) = handle.video_states() else {
        if newly_opened {
            io.stop();
        }
        return Ok(());
    };
    if peer_state.is_upgrade_request() {
        if newly_opened {
            io.stop();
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
            let (snapshot, stop_io) = {
                let mut guard = lock_voip(inner);
                let CallSlot::Active(active) = &mut guard.slot else {
                    drop(guard);
                    if newly_opened {
                        io.stop();
                    }
                    return Ok(());
                };
                if active.seq != seq {
                    drop(guard);
                    if newly_opened {
                        io.stop();
                    }
                    return Ok(());
                }
                if active.video.io.is_none() || newly_opened {
                    active.video.io = Some(io.clone());
                }
                apply_video_event(active, event)
            };
            if let Some(stop_io) = stop_io {
                stop_io.stop_camera();
            }
            if let Some(state) = snapshot {
                core.emit(BackendEvent::ActiveCallUpdated(Some(state)));
            }
            Ok(())
        }
        Err(error) => {
            tracing::warn!(%error, "could not start call video");
            if newly_opened {
                io.stop();
            } else {
                io.stop_camera();
            }
            update_video_event(core, inner, seq, VideoEvent::LocalFailed);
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
        io.stop_camera();
    }
    if let Err(error) = handle.stop_video().await {
        tracing::warn!(%error, "could not stop call video");
    }
    update_video_event(core, inner, seq, VideoEvent::LocalStopped);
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
            if let Err(message) =
                accept_call_video_locked(&core, &inner, &opener, seq, handle, existing_io, token)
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
