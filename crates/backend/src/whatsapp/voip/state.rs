use whatsapp_rust::wacore::voip_control::CallPhase;

use crate::domain::{ActiveCallState, CallPhaseUi};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CallSlotState {
    Idle,
    Starting { seq: u64 },
    Active { seq: u64 },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CallSlotEvent {
    Reserve { online: bool, seq: u64 },
    Release { seq: u64 },
    Install { seq: u64 },
    HangUp,
    Shutdown,
    Finish { seq: u64 },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CallSlotEffect {
    Reject(&'static str),
    Started,
    Released,
    Installed,
    StopActive,
}

pub(crate) fn step_call_slot(
    state: CallSlotState,
    event: CallSlotEvent,
) -> (CallSlotState, Vec<CallSlotEffect>) {
    match event {
        CallSlotEvent::Reserve { online, seq } => {
            let has_active = matches!(state, CallSlotState::Active { .. });
            let is_starting = matches!(state, CallSlotState::Starting { .. });
            match call_guard(has_active, is_starting, online) {
                Ok(()) => (
                    CallSlotState::Starting { seq },
                    vec![CallSlotEffect::Started],
                ),
                Err(message) => (state, vec![CallSlotEffect::Reject(message)]),
            }
        }
        CallSlotEvent::Release { seq } => match state {
            CallSlotState::Starting { seq: active } if active == seq => {
                (CallSlotState::Idle, vec![CallSlotEffect::Released])
            }
            other => (other, Vec::new()),
        },
        CallSlotEvent::Install { seq } => match state {
            CallSlotState::Starting { seq: active } if active == seq => {
                (CallSlotState::Active { seq }, vec![CallSlotEffect::Installed])
            }
            other => (other, Vec::new()),
        },
        CallSlotEvent::HangUp => match state {
            CallSlotState::Active { .. } => (CallSlotState::Idle, vec![CallSlotEffect::StopActive]),
            CallSlotState::Starting { .. } => (CallSlotState::Idle, Vec::new()),
            CallSlotState::Idle => (CallSlotState::Idle, Vec::new()),
        },
        CallSlotEvent::Shutdown => match state {
            CallSlotState::Active { .. } => (CallSlotState::Idle, vec![CallSlotEffect::StopActive]),
            CallSlotState::Starting { .. } => (CallSlotState::Idle, Vec::new()),
            CallSlotState::Idle => (CallSlotState::Idle, Vec::new()),
        },
        CallSlotEvent::Finish { seq } => match state {
            CallSlotState::Active { seq: active } if active == seq => {
                (CallSlotState::Idle, vec![CallSlotEffect::StopActive])
            }
            other => (other, Vec::new()),
        },
    }
}

pub(crate) fn call_guard(
    has_active: bool,
    is_starting: bool,
    online: bool,
) -> Result<(), &'static str> {
    if !online {
        return Err("Connect to WhatsApp before starting a call");
    }
    if has_active || is_starting {
        return Err("You're already in a call");
    }
    Ok(())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ConnectedClock {
    Never,
    At(i64),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CallUiPhase {
    Dialing,
    Ringing,
    Connecting,
    WaitingRoom,
    Connected,
    Reconnecting,
    Ended,
}

impl CallUiPhase {
    fn from_domain(phase: CallPhaseUi) -> Self {
        match phase {
            CallPhaseUi::Dialing => Self::Dialing,
            CallPhaseUi::Ringing => Self::Ringing,
            CallPhaseUi::Connecting => Self::Connecting,
            CallPhaseUi::WaitingRoom => Self::WaitingRoom,
            CallPhaseUi::Connected => Self::Connected,
            CallPhaseUi::Reconnecting => Self::Reconnecting,
            CallPhaseUi::Ended => Self::Ended,
        }
    }

    fn to_domain(self) -> CallPhaseUi {
        match self {
            Self::Dialing => CallPhaseUi::Dialing,
            Self::Ringing => CallPhaseUi::Ringing,
            Self::Connecting => CallPhaseUi::Connecting,
            Self::WaitingRoom => CallPhaseUi::WaitingRoom,
            Self::Connected => CallPhaseUi::Connected,
            Self::Reconnecting => CallPhaseUi::Reconnecting,
            Self::Ended => CallPhaseUi::Ended,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct CallPhaseMachine {
    pub phase: CallUiPhase,
    pub clock: ConnectedClock,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CallPhaseEvent {
    Remote(Option<CallPhase>),
    MediaConnected,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CallPhaseEffect {
    Publish,
}

impl CallPhaseMachine {
    pub fn new(phase: CallPhaseUi, connected_at: Option<i64>) -> Self {
        Self {
            phase: CallUiPhase::from_domain(phase),
            clock: connected_at.map_or(ConnectedClock::Never, ConnectedClock::At),
        }
    }

    pub fn from_state(state: &ActiveCallState) -> Self {
        Self::new(state.phase, state.connected_at)
    }

    pub fn connected_at(self) -> Option<i64> {
        match self.clock {
            ConnectedClock::Never => None,
            ConnectedClock::At(timestamp) => Some(timestamp),
        }
    }

    pub fn apply_to_state(self, state: &mut ActiveCallState) {
        state.phase = self.phase.to_domain();
        state.connected_at = self.connected_at();
    }
}

pub(crate) fn map_call_phase(phase: CallPhase) -> CallPhaseUi {
    match phase {
        CallPhase::Idle | CallPhase::Calling => CallPhaseUi::Dialing,
        CallPhase::Ringing => CallPhaseUi::Ringing,
        CallPhase::WaitingRoom => CallPhaseUi::WaitingRoom,
        CallPhase::Connecting => CallPhaseUi::Connecting,
        CallPhase::Active => CallPhaseUi::Connected,
        CallPhase::Ended => CallPhaseUi::Ended,
        _ => CallPhaseUi::Dialing,
    }
}

pub(crate) fn step_call_phase(
    state: CallPhaseMachine,
    event: CallPhaseEvent,
    now: i64,
) -> (CallPhaseMachine, Vec<CallPhaseEffect>) {
    let before = state;
    let mut next = state;
    match event {
        CallPhaseEvent::Remote(Some(remote)) => {
            let mut phase = map_call_phase(remote);
            if next.phase == CallUiPhase::Connected && phase == CallPhaseUi::Connecting {
                phase = CallPhaseUi::Reconnecting;
            }
            next.phase = CallUiPhase::from_domain(phase);
            if phase == CallPhaseUi::Connected && next.clock == ConnectedClock::Never {
                next.clock = ConnectedClock::At(now);
            }
        }
        CallPhaseEvent::Remote(None) => {}
        CallPhaseEvent::MediaConnected => {
            next.phase = CallUiPhase::Connected;
            if next.clock == ConnectedClock::Never {
                next.clock = ConnectedClock::At(now);
            }
        }
    }
    let effects = if next == before {
        Vec::new()
    } else {
        vec![CallPhaseEffect::Publish]
    };
    (next, effects)
}
