use whatsapp_rust::voip::{VideoState as PeerSignalState, VideoUpgradeToken};

use crate::domain::{CallPeerVideo, CallVideoState};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PeerVideo {
    Off,
    On,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum VideoState {
    #[default]
    Off,
    Requesting,
    PeerRequesting(VideoUpgradeToken),
    On(PeerVideo),
    PeerOnly,
    Failed(PeerVideo),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VideoEvent {
    LocalStarted,
    LocalStartRequested,
    LocalResumed,
    LocalFailed,
    LocalStopped,
    LocalAcceptCompleted,
    LocalAcceptExpired,
    PeerRequested(Option<VideoUpgradeToken>),
    PeerAccepted,
    PeerEnabled,
    PeerStopped,
    PeerPaused,
    PeerRejected,
    PeerWithdrew,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VideoEffect {
    Publish,
    StopLocalCamera,
}

impl VideoState {
    pub fn local_camera_on(self) -> bool {
        matches!(self, Self::On(_) | Self::Requesting)
    }

    pub fn local_camera_requesting(self) -> bool {
        matches!(self, Self::Requesting)
    }

    pub fn peer_request_token(self) -> Option<VideoUpgradeToken> {
        match self {
            Self::PeerRequesting(token) => Some(token),
            _ => None,
        }
    }

    pub fn to_domain(self) -> CallVideoState {
        match self {
            Self::Off => CallVideoState::Off,
            Self::Requesting => CallVideoState::Requesting,
            Self::PeerRequesting(_) => CallVideoState::PeerRequesting,
            Self::On(PeerVideo::On) => CallVideoState::On(CallPeerVideo::On),
            Self::On(PeerVideo::Off) => CallVideoState::On(CallPeerVideo::Off),
            Self::PeerOnly => CallVideoState::PeerOnly,
            Self::Failed(PeerVideo::On) => CallVideoState::Failed(CallPeerVideo::On),
            Self::Failed(PeerVideo::Off) => CallVideoState::Failed(CallPeerVideo::Off),
        }
    }
}

pub fn step_video(state: VideoState, event: VideoEvent) -> (VideoState, Vec<VideoEffect>) {
    let next = match event {
        VideoEvent::LocalStarted => VideoState::On(PeerVideo::On),
        VideoEvent::LocalStartRequested => match state {
            VideoState::Off | VideoState::Failed(_) | VideoState::PeerOnly => {
                VideoState::Requesting
            }
            other => other,
        },
        VideoEvent::LocalResumed => VideoState::On(PeerVideo::On),
        VideoEvent::LocalFailed => match state {
            VideoState::On(peer) | VideoState::Failed(peer) => VideoState::Failed(peer),
            VideoState::PeerOnly => VideoState::Failed(PeerVideo::On),
            VideoState::Requesting => VideoState::Failed(PeerVideo::Off),
            VideoState::PeerRequesting(token) => VideoState::PeerRequesting(token),
            VideoState::Off => VideoState::Failed(PeerVideo::Off),
        },
        VideoEvent::LocalStopped => match state {
            VideoState::On(PeerVideo::On) | VideoState::Failed(PeerVideo::On) => {
                VideoState::PeerOnly
            }
            VideoState::On(PeerVideo::Off)
            | VideoState::Requesting
            | VideoState::Failed(PeerVideo::Off) => VideoState::Off,
            VideoState::PeerOnly => VideoState::PeerOnly,
            VideoState::PeerRequesting(token) => VideoState::PeerRequesting(token),
            VideoState::Off => VideoState::Off,
        },
        VideoEvent::LocalAcceptCompleted => match state {
            VideoState::PeerRequesting(_) => VideoState::On(PeerVideo::On),
            other => other,
        },
        VideoEvent::LocalAcceptExpired => match state {
            VideoState::PeerRequesting(_) => VideoState::Off,
            other => other,
        },
        VideoEvent::PeerRequested(Some(token)) => VideoState::PeerRequesting(token),
        VideoEvent::PeerRequested(None) => match state {
            VideoState::Requesting => VideoState::On(PeerVideo::On),
            VideoState::PeerRequesting(_) => VideoState::On(PeerVideo::On),
            other => other,
        },
        VideoEvent::PeerAccepted => match state {
            VideoState::Requesting => VideoState::On(PeerVideo::On),
            other => other,
        },
        VideoEvent::PeerEnabled => match state {
            VideoState::Requesting => VideoState::On(PeerVideo::On),
            VideoState::On(_) => VideoState::On(PeerVideo::On),
            VideoState::PeerOnly => VideoState::PeerOnly,
            VideoState::PeerRequesting(_) => VideoState::PeerOnly,
            VideoState::Off => VideoState::PeerOnly,
            VideoState::Failed(_) => VideoState::Failed(PeerVideo::On),
        },
        VideoEvent::PeerStopped => match state {
            VideoState::On(_) => VideoState::On(PeerVideo::Off),
            VideoState::PeerOnly => VideoState::Off,
            VideoState::PeerRequesting(_) => VideoState::Off,
            VideoState::Requesting => VideoState::Requesting,
            VideoState::Failed(_) => VideoState::Failed(PeerVideo::Off),
            VideoState::Off => VideoState::Off,
        },
        VideoEvent::PeerPaused => match state {
            VideoState::On(_) => VideoState::On(PeerVideo::Off),
            other => other,
        },
        VideoEvent::PeerRejected => match state {
            VideoState::Requesting => VideoState::Failed(PeerVideo::Off),
            other => other,
        },
        VideoEvent::PeerWithdrew => match state {
            VideoState::Requesting
            | VideoState::PeerRequesting(_)
            | VideoState::On(_)
            | VideoState::PeerOnly => VideoState::Off,
            VideoState::Failed(_) => VideoState::Failed(PeerVideo::Off),
            VideoState::Off => VideoState::Off,
        },
    };
    let mut effects = Vec::new();
    if next != state {
        effects.push(VideoEffect::Publish);
    }
    let stops_local = matches!(
        (state, next),
        (VideoState::Requesting | VideoState::On(_), VideoState::Failed(_))
            | (VideoState::Requesting | VideoState::On(_), VideoState::Off)
    );
    if stops_local {
        effects.push(VideoEffect::StopLocalCamera);
    }
    (next, effects)
}

pub fn peer_state_event(
    state: PeerSignalState,
    token: Option<VideoUpgradeToken>,
) -> Option<VideoEvent> {
    match state {
        PeerSignalState::UpgradeRequest | PeerSignalState::UpgradeRequestV2 => {
            Some(VideoEvent::PeerRequested(token))
        }
        PeerSignalState::UpgradeAccept => Some(VideoEvent::PeerAccepted),
        PeerSignalState::Enabled => Some(VideoEvent::PeerEnabled),
        PeerSignalState::Stopped => Some(VideoEvent::PeerStopped),
        PeerSignalState::Paused | PeerSignalState::UnknownPeer => Some(VideoEvent::PeerPaused),
        PeerSignalState::UpgradeReject | PeerSignalState::UpgradeRejectByTimeout => {
            Some(VideoEvent::PeerRejected)
        }
        PeerSignalState::Disabled
        | PeerSignalState::UpgradeCancel
        | PeerSignalState::UpgradeCancelByTimeout
        | PeerSignalState::Error => Some(VideoEvent::PeerWithdrew),
        PeerSignalState::Unknown(_) => None,
    }
}
