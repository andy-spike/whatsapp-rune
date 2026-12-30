use super::*;
use crate::domain::{CallLocalVideoRole, CallLocalVideoState};
use crate::media::ScreenShareCancellation;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum ScreenReturnRole {
    #[default]
    Off,
    Camera,
}

impl ScreenReturnRole {
    fn role(self) -> CallLocalVideoRole {
        match self {
            Self::Off => CallLocalVideoRole::Off,
            Self::Camera => CallLocalVideoRole::Camera,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum LocalVideoState {
    #[default]
    Off,
    Camera,
    Screen {
        return_to: ScreenReturnRole,
    },
    StartingScreen {
        return_to: ScreenReturnRole,
    },
    StoppingScreen {
        return_to: ScreenReturnRole,
    },
}

impl LocalVideoState {
    pub(super) fn to_domain(self) -> CallLocalVideoState {
        match self {
            Self::Off => CallLocalVideoState::Off,
            Self::Camera => CallLocalVideoState::Camera,
            Self::Screen { return_to: _ } => CallLocalVideoState::Screen,
            Self::StartingScreen { return_to } => CallLocalVideoState::StartingScreen {
                previous: return_to.role(),
            },
            Self::StoppingScreen { return_to } => CallLocalVideoState::StoppingScreen {
                returning: return_to.role(),
            },
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum LocalVideoEvent {
    CameraStarted,
    CameraStopped,
    StartScreen,
    ScreenStarted,
    ScreenStartFailed,
    StopScreen,
    ScreenStopped,
    CaptureFailed,
    StopAll,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum LocalVideoEffect {
    Publish,
    BeginScreenStart,
    BeginScreenStop,
    RestoreCamera,
    StopLocalVideoPlane,
    StopCapture,
    ReleaseScreen,
}

#[derive(Default)]
pub(crate) enum ScreenStartCancel {
    #[default]
    Idle,
    Active(Arc<ScreenShareCancellation>),
}

impl ScreenStartCancel {
    pub(crate) fn cancel(&mut self) {
        if let Self::Active(cancel) = self {
            cancel.cancel();
        }
        *self = Self::Idle;
    }
}

impl Drop for ScreenStartCancel {
    fn drop(&mut self) {
        if let Self::Active(cancel) = self {
            cancel.cancel();
        }
    }
}

pub(super) fn step_local_video(
    state: LocalVideoState,
    event: LocalVideoEvent,
) -> (LocalVideoState, Vec<LocalVideoEffect>) {
    let mut effects = Vec::new();
    let next = match (state, event) {
        (LocalVideoState::Off, LocalVideoEvent::CameraStarted) => LocalVideoState::Camera,
        (LocalVideoState::Off, LocalVideoEvent::CameraStopped) => LocalVideoState::Off,
        (LocalVideoState::Camera, LocalVideoEvent::CameraStarted) => LocalVideoState::Camera,
        (LocalVideoState::Camera, LocalVideoEvent::CameraStopped) => LocalVideoState::Off,
        (LocalVideoState::Screen { .. }, LocalVideoEvent::CameraStopped) => state,
        (LocalVideoState::Off, LocalVideoEvent::StartScreen) => {
            effects.extend([LocalVideoEffect::Publish, LocalVideoEffect::BeginScreenStart]);
            LocalVideoState::StartingScreen {
                return_to: ScreenReturnRole::Off,
            }
        }
        (LocalVideoState::Camera, LocalVideoEvent::StartScreen) => {
            effects.extend([LocalVideoEffect::Publish, LocalVideoEffect::BeginScreenStart]);
            LocalVideoState::StartingScreen {
                return_to: ScreenReturnRole::Camera,
            }
        }
        (LocalVideoState::StartingScreen { return_to }, LocalVideoEvent::ScreenStarted) => {
            effects.push(LocalVideoEffect::Publish);
            LocalVideoState::Screen { return_to }
        }
        (LocalVideoState::StartingScreen { return_to }, LocalVideoEvent::ScreenStartFailed)
        | (LocalVideoState::StartingScreen { return_to }, LocalVideoEvent::StopScreen) => {
            effects.extend([
                LocalVideoEffect::Publish,
                LocalVideoEffect::StopCapture,
                LocalVideoEffect::ReleaseScreen,
            ]);
            match return_to {
                ScreenReturnRole::Off => LocalVideoState::Off,
                ScreenReturnRole::Camera => LocalVideoState::Camera,
            }
        }
        (LocalVideoState::Screen { return_to }, LocalVideoEvent::StopScreen)
        | (LocalVideoState::Screen { return_to }, LocalVideoEvent::CaptureFailed)
        | (LocalVideoState::StartingScreen { return_to }, LocalVideoEvent::CaptureFailed) => {
            effects.extend([
                LocalVideoEffect::Publish,
                LocalVideoEffect::BeginScreenStop,
                LocalVideoEffect::StopCapture,
            ]);
            LocalVideoState::StoppingScreen { return_to }
        }
        (LocalVideoState::StoppingScreen { return_to }, LocalVideoEvent::ScreenStopped) => {
            effects.push(LocalVideoEffect::Publish);
            match return_to {
                ScreenReturnRole::Off => {
                    effects.push(LocalVideoEffect::StopLocalVideoPlane);
                    LocalVideoState::Off
                }
                ScreenReturnRole::Camera => {
                    effects.push(LocalVideoEffect::RestoreCamera);
                    LocalVideoState::Camera
                }
            }
        }
        (LocalVideoState::Camera, LocalVideoEvent::CaptureFailed) => {
            effects.push(LocalVideoEffect::Publish);
            LocalVideoState::Off
        }
        (LocalVideoState::Off, LocalVideoEvent::CaptureFailed)
        | (LocalVideoState::Off, LocalVideoEvent::StopAll) => LocalVideoState::Off,
        (LocalVideoState::Camera, LocalVideoEvent::StopAll)
        | (LocalVideoState::Screen { .. }, LocalVideoEvent::StopAll)
        | (LocalVideoState::StoppingScreen { .. }, LocalVideoEvent::StopAll) => {
            effects.extend([
                LocalVideoEffect::Publish,
                LocalVideoEffect::StopCapture,
                LocalVideoEffect::StopLocalVideoPlane,
            ]);
            LocalVideoState::Off
        }
        (LocalVideoState::StartingScreen { .. }, LocalVideoEvent::StopAll) => {
            effects.extend([
                LocalVideoEffect::Publish,
                LocalVideoEffect::StopCapture,
                LocalVideoEffect::ReleaseScreen,
                LocalVideoEffect::StopLocalVideoPlane,
            ]);
            LocalVideoState::Off
        }
        _ => state,
    };
    if next != state
        && !effects
            .iter()
            .any(|effect| matches!(effect, LocalVideoEffect::Publish))
    {
        effects.push(LocalVideoEffect::Publish);
    }
    (next, effects)
}

pub(super) fn initial_local_video(camera_on: bool) -> LocalVideoState {
    if camera_on {
        LocalVideoState::Camera
    } else {
        LocalVideoState::Off
    }
}

pub(super) fn apply_local_video(
    core: &Core,
    inner: &Arc<Mutex<VoipInner>>,
    seq: u64,
    event: LocalVideoEvent,
) -> Option<ActiveCallState> {
    let mut guard = lock_voip(inner);
    let CallSlot::Active(active) = &mut guard.slot else {
        return None;
    };
    if active.seq != seq {
        return None;
    }
    let (next, effects) = step_local_video(active.local_video, event);
    active.local_video = next;
    active.state.local_video_state = next.to_domain();
    let _ = core;
    effects
        .iter()
        .any(|effect| matches!(effect, LocalVideoEffect::Publish))
        .then(|| active.state.clone())
}
