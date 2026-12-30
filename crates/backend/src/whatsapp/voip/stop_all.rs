use super::*;
use crate::media::ScreenShareCancellation;

async fn stop_screen_and_camera_async(io: Arc<dyn VoipVideoIo>) {
    let _ = tokio::task::spawn_blocking(move || {
        io.stop_screen();
        io.stop_camera();
    })
    .await;
}

pub(super) trait CallVideoSignals: Send + Sync {
    fn self_video_active(&self) -> bool;
    fn stop_screen_share(&self) -> impl std::future::Future<Output = Result<(), String>> + Send;
    fn stop_video(&self) -> impl std::future::Future<Output = Result<(), String>> + Send;
}

impl CallVideoSignals for CallHandle {
    fn self_video_active(&self) -> bool {
        self.video_states()
            .is_some_and(|(self_state, _)| !self_state.is_inactive_for_call_mode())
    }

    async fn stop_screen_share(&self) -> Result<(), String> {
        CallHandle::stop_screen_share(self)
            .await
            .map_err(|error| error.to_string())
    }

    async fn stop_video(&self) -> Result<(), String> {
        CallHandle::stop_video(self)
            .await
            .map_err(|error| error.to_string())
    }
}

pub(super) struct StopAllFields<'a> {
    pub(super) local_video: &'a mut LocalVideoState,
    pub(super) screen_cancel: &'a mut ScreenStartCancel,
    pub(super) video_state: &'a mut VideoState,
    pub(super) prompt_seq: &'a mut u64,
    pub(super) call_state: &'a mut ActiveCallState,
    pub(super) io: &'a Option<Arc<dyn VoipVideoIo>>,
}

pub(super) struct StopAllPreLock {
    pub(super) seq: u64,
    pub(super) action_lock: Arc<tokio::sync::Mutex<()>>,
    pub(super) cancel: Option<Arc<ScreenShareCancellation>>,
    pub(super) screen_io: Option<Arc<dyn VoipVideoIo>>,
    pub(super) downgraded_from_camera: bool,
}

pub(super) struct StopAllPlan {
    pub(super) io: Option<Arc<dyn VoipVideoIo>>,
    pub(super) should_stop_io: bool,
    pub(super) should_stop_screen_share: bool,
    pub(super) should_stop_video: bool,
    pub(super) publish: Option<ActiveCallState>,
}

pub(super) trait StopAllTarget: Send + Sync {
    type Signals: CallVideoSignals;
    fn prepare_stop_all(&self) -> Option<StopAllPreLock>;
    fn commit_stop_all(
        &self,
        seq: u64,
        downgraded_from_camera: bool,
    ) -> Option<(StopAllPlan, Self::Signals)>;
}

pub(super) fn prepare_stop_all_fields(
    local_video: &mut LocalVideoState,
    screen_cancel: &ScreenStartCancel,
    call_state: &mut ActiveCallState,
) -> (Option<Arc<ScreenShareCancellation>>, bool, bool) {
    let cancel = match (*local_video, screen_cancel) {
        (LocalVideoState::StartingScreen { .. }, ScreenStartCancel::Active(cancel)) => {
            Some(cancel.clone())
        }
        _ => None,
    };
    let should_stop_screen = is_screen_share_state(*local_video);
    let downgraded_from_camera = matches!(
        *local_video,
        LocalVideoState::Screen {
            return_to: ScreenReturnRole::Camera
        } | LocalVideoState::StartingScreen {
            return_to: ScreenReturnRole::Camera
        } | LocalVideoState::StoppingScreen {
            return_to: ScreenReturnRole::Camera
        }
    );
    *local_video = match *local_video {
        LocalVideoState::Screen { .. } => LocalVideoState::Screen {
            return_to: ScreenReturnRole::Off,
        },
        LocalVideoState::StartingScreen { .. } => LocalVideoState::StartingScreen {
            return_to: ScreenReturnRole::Off,
        },
        LocalVideoState::StoppingScreen { .. } => LocalVideoState::StoppingScreen {
            return_to: ScreenReturnRole::Off,
        },
        other => other,
    };
    call_state.local_video_state = local_video.to_domain();
    (cancel, should_stop_screen, downgraded_from_camera)
}

pub(super) fn commit_stop_all_fields(
    fields: StopAllFields<'_>,
    downgraded_from_camera: bool,
) -> StopAllPlan {
    fields.screen_cancel.cancel();
    let was_screen = matches!(
        *fields.local_video,
        LocalVideoState::Screen { .. } | LocalVideoState::StoppingScreen { .. }
    );
    let was_starting_screen =
        matches!(*fields.local_video, LocalVideoState::StartingScreen { .. });
    let had_camera_or_video = downgraded_from_camera
        || fields.video_state.local_camera_on()
        || matches!(
            *fields.local_video,
            LocalVideoState::Camera
                | LocalVideoState::Screen {
                    return_to: ScreenReturnRole::Camera
                }
                | LocalVideoState::StartingScreen {
                    return_to: ScreenReturnRole::Camera
                }
                | LocalVideoState::StoppingScreen {
                    return_to: ScreenReturnRole::Camera
                }
        );
    let (next_local, local_effects) =
        step_local_video(*fields.local_video, LocalVideoEvent::StopAll);
    *fields.local_video = next_local;
    fields.call_state.local_video_state = next_local.to_domain();
    let local_publish = local_effects
        .iter()
        .any(|effect| matches!(effect, LocalVideoEffect::Publish));
    let video_outcome = apply_video_event_state(
        fields.video_state,
        fields.prompt_seq,
        fields.local_video,
        fields.call_state,
        VideoEvent::LocalStopped,
    );
    let publish = (local_publish || video_outcome.publish).then(|| fields.call_state.clone());
    StopAllPlan {
        io: fields.io.clone(),
        should_stop_io: had_camera_or_video || was_screen || was_starting_screen,
        should_stop_screen_share: was_screen,
        should_stop_video: had_camera_or_video || was_screen,
        publish,
    }
}

impl StopAllTarget for Mutex<VoipInner> {
    type Signals = CallHandle;

    fn prepare_stop_all(&self) -> Option<StopAllPreLock> {
        let mut guard = self.lock().unwrap_or_else(PoisonError::into_inner);
        let CallSlot::Active(active) = &mut guard.slot else {
            return None;
        };
        let (cancel, should_stop_screen, downgraded_from_camera) = prepare_stop_all_fields(
            &mut active.local_video,
            &active.screen_cancel,
            &mut active.state,
        );
        Some(StopAllPreLock {
            seq: active.seq,
            action_lock: active.video.lock.clone(),
            cancel,
            screen_io: should_stop_screen
                .then(|| active.video.io.clone())
                .flatten(),
            downgraded_from_camera,
        })
    }

    fn commit_stop_all(
        &self,
        seq: u64,
        downgraded_from_camera: bool,
    ) -> Option<(StopAllPlan, Self::Signals)> {
        let mut guard = self.lock().unwrap_or_else(PoisonError::into_inner);
        let CallSlot::Active(active) = &mut guard.slot else {
            return None;
        };
        if active.seq != seq {
            return None;
        }
        let handle = active.handle.clone();
        let plan = commit_stop_all_fields(
            StopAllFields {
                local_video: &mut active.local_video,
                screen_cancel: &mut active.screen_cancel,
                video_state: &mut active.video.state,
                prompt_seq: &mut active.video.prompt_seq,
                call_state: &mut active.state,
                io: &active.video.io,
            },
            downgraded_from_camera,
        );
        Some((plan, handle))
    }
}

pub(super) async fn run_stop_all_local_video<T: StopAllTarget>(core: &Arc<Core>, target: &T) {
    let Some(pre) = target.prepare_stop_all() else {
        return;
    };
    if let Some(cancel) = &pre.cancel {
        cancel.cancel();
    }
    if let Some(io) = &pre.screen_io {
        stop_capture_async(io).await;
    }
    let _action_guard = pre.action_lock.lock().await;
    let Some((mut plan, signals)) = target.commit_stop_all(pre.seq, pre.downgraded_from_camera)
    else {
        return;
    };
    let should_stop_video = plan.should_stop_video || signals.self_video_active();
    let should_stop_io = plan.should_stop_io || should_stop_video;
    if should_stop_io
        && let Some(io) = plan.io.take()
    {
        stop_screen_and_camera_async(io).await;
    }
    if let Some(state) = plan.publish {
        core.emit(BackendEvent::ActiveCallUpdated(Some(state)));
    }
    if plan.should_stop_screen_share
        && let Err(error) = signals.stop_screen_share().await
    {
        tracing::warn!(%error, "could not stop screen share");
    }
    if should_stop_video
        && let Err(error) = signals.stop_video().await
    {
        tracing::warn!(%error, "could not stop call video");
    }
}

pub(super) async fn stop_all_local_video_task(core: &Arc<Core>, inner: &Arc<Mutex<VoipInner>>) {
    run_stop_all_local_video(core, inner.as_ref()).await;
}

impl VoipManager {
    pub fn stop_all_local_video(&self, core: &Arc<Core>) {
        let core = core.clone();
        let inner = self.inner.clone();
        tokio::spawn(async move {
            stop_all_local_video_task(&core, &inner).await;
        });
    }
}
