use std::time::{Duration, Instant};

use crate::domain::ConnectionState;
use crate::whatsapp::errors;

pub const SESSION_REPLAY_COOLDOWN: Duration = Duration::from_secs(60);
pub const LOGOUT_WIPE_FAILED_MESSAGE: &str = "Couldn't erase local data. Try again.";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WorkerPhase {
    Idle,
    Connecting,
    Linking,
    Online,
    Offline,
    Unlinked,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WorkerEvent {
    ConnectRequested,
    SessionStarted { linked: bool },
    SessionFailed { reason: String },
    SocketConnected,
    SocketDisconnected,
    SessionEnded,
    UserLogout,
    LogoutWipeFailed,
    ServerLoggedOut {
        reason: String,
        remove_session: bool,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub enum WorkerEffect {
    StopSession { drain: bool },
    StartSession,
    EmitConnection(ConnectionState),
    EmitAuthNone,
    EmitLoggedOut,
    EmitLogoutFailed(String),
    EmitError(String),
    RemoveSessionFiles,
    WipeCore,
    ClearOpenChat,
}

pub fn step_worker(phase: WorkerPhase, event: WorkerEvent) -> (WorkerPhase, Vec<WorkerEffect>) {
    match event {
        WorkerEvent::ConnectRequested => match phase {
            WorkerPhase::Connecting | WorkerPhase::Linking | WorkerPhase::Online => {
                (phase, Vec::new())
            }
            WorkerPhase::Idle | WorkerPhase::Offline | WorkerPhase::Unlinked => (
                WorkerPhase::Connecting,
                vec![
                    WorkerEffect::StopSession { drain: false },
                    WorkerEffect::EmitConnection(ConnectionState::Connecting),
                    WorkerEffect::StartSession,
                ],
            ),
        },
        WorkerEvent::SessionStarted { linked } => {
            if linked {
                (WorkerPhase::Online, Vec::new())
            } else {
                (
                    WorkerPhase::Linking,
                    vec![WorkerEffect::EmitConnection(ConnectionState::Linking)],
                )
            }
        }
        WorkerEvent::SessionFailed { reason } => (
            WorkerPhase::Offline,
            vec![
                WorkerEffect::EmitConnection(ConnectionState::Disconnected {
                    reason: errors::friendly_disconnect_reason(&reason),
                }),
                WorkerEffect::EmitError(errors::friendly_action_error(
                    "Couldn't start WhatsApp. Try again.",
                    &reason,
                )),
            ],
        ),
        WorkerEvent::SocketConnected => (WorkerPhase::Online, Vec::new()),
        WorkerEvent::SocketDisconnected => (WorkerPhase::Offline, Vec::new()),
        WorkerEvent::SessionEnded => (
            WorkerPhase::Offline,
            vec![WorkerEffect::StopSession { drain: false }],
        ),
        WorkerEvent::UserLogout => (
            WorkerPhase::Unlinked,
            vec![
                WorkerEffect::StopSession { drain: false },
                WorkerEffect::WipeCore,
                WorkerEffect::RemoveSessionFiles,
                WorkerEffect::ClearOpenChat,
                WorkerEffect::EmitLoggedOut,
                WorkerEffect::EmitAuthNone,
                WorkerEffect::EmitConnection(ConnectionState::Unlinked),
            ],
        ),
        WorkerEvent::LogoutWipeFailed => (
            WorkerPhase::Idle,
            vec![
                WorkerEffect::EmitLogoutFailed(LOGOUT_WIPE_FAILED_MESSAGE.to_owned()),
                WorkerEffect::EmitConnection(ConnectionState::Disconnected {
                    reason: LOGOUT_WIPE_FAILED_MESSAGE.to_owned(),
                }),
            ],
        ),
        WorkerEvent::ServerLoggedOut {
            reason,
            remove_session,
        } => {
            let mut effects = vec![WorkerEffect::StopSession { drain: false }];
            if remove_session {
                effects.push(WorkerEffect::RemoveSessionFiles);
            }
            effects.push(WorkerEffect::EmitAuthNone);
            effects.push(WorkerEffect::EmitConnection(ConnectionState::Disconnected {
                reason: reason.clone(),
            }));
            effects.push(WorkerEffect::EmitError(reason));
            let next_phase = if remove_session {
                WorkerPhase::Unlinked
            } else {
                WorkerPhase::Offline
            };
            (next_phase, effects)
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SessionReplay {
    Ready,
    CoolingDown { until: Instant },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SessionReplayEvent {
    SocketConnected,
}

pub fn step_session_replay(
    phase: SessionReplay,
    event: SessionReplayEvent,
    now: Instant,
) -> (SessionReplay, bool) {
    match (phase, event) {
        (SessionReplay::Ready, SessionReplayEvent::SocketConnected) => (
            SessionReplay::CoolingDown {
                until: now + SESSION_REPLAY_COOLDOWN,
            },
            true,
        ),
        (SessionReplay::CoolingDown { until }, SessionReplayEvent::SocketConnected)
            if now >= until =>
        {
            (
                SessionReplay::CoolingDown {
                    until: now + SESSION_REPLAY_COOLDOWN,
                },
                true,
            )
        }
        (phase @ SessionReplay::CoolingDown { .. }, SessionReplayEvent::SocketConnected) => {
            (phase, false)
        }
    }
}
