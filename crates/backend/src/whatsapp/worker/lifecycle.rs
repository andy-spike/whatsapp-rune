use crate::domain::ConnectionState;
use crate::whatsapp::errors;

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
    LoggedOut,
}

#[derive(Clone, Debug, PartialEq)]
pub enum WorkerEffect {
    StopSession { drain: bool },
    StartSession,
    EmitConnection(ConnectionState),
    EmitAuthNone,
    EmitLoggedOut,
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
        WorkerEvent::LoggedOut => (
            WorkerPhase::Unlinked,
            vec![
                WorkerEffect::StopSession { drain: false },
                WorkerEffect::RemoveSessionFiles,
                WorkerEffect::WipeCore,
                WorkerEffect::ClearOpenChat,
                WorkerEffect::EmitLoggedOut,
                WorkerEffect::EmitAuthNone,
                WorkerEffect::EmitConnection(ConnectionState::Unlinked),
            ],
        ),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SessionReplay {
    Fresh,
    Replayed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SessionReplayEvent {
    SocketConnected,
}

pub fn step_session_replay(
    phase: SessionReplay,
    event: SessionReplayEvent,
) -> (SessionReplay, bool) {
    match (phase, event) {
        (SessionReplay::Fresh, SessionReplayEvent::SocketConnected) => {
            (SessionReplay::Replayed, true)
        }
        (SessionReplay::Replayed, SessionReplayEvent::SocketConnected) => {
            (SessionReplay::Replayed, false)
        }
    }
}
