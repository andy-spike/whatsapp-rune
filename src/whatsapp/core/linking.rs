use super::*;

use crate::domain::AuthPrompt;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum QrVisibility {
    Visible,
    Hidden,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum LinkingPhase {
    #[default]
    Idle,
    Qr {
        data: String,
        expires_at: i64,
    },
    CodePreparing {
        pending_qr: Option<(String, i64)>,
        visibility: QrVisibility,
    },
    CodeAwaiting {
        pending_qr: Option<(String, i64)>,
    },
    CodeIssued {
        code: String,
        pending_qr: Option<(String, i64)>,
    },
    CodeSettled {
        pending_qr: Option<(String, i64)>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LinkingEvent {
    QrCode {
        data: String,
        expires_at: i64,
    },
    RequestCode,
    CodeStarted,
    CodeAbandoned,
    CodeIssued {
        code: String,
    },
    PromptCode {
        code: String,
    },
    CodeFailed {
        already_linked: bool,
    },
    CancelCode,
    SessionEnded,
    Reset,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LinkingEffect {
    EmitAuth(AuthPrompt),
    CodeReserved,
    CodeRejected,
}

fn pending_qr(phase: &LinkingPhase) -> Option<(String, i64)> {
    match phase {
        LinkingPhase::Idle | LinkingPhase::Qr { .. } => None,
        LinkingPhase::CodePreparing { pending_qr, .. }
        | LinkingPhase::CodeAwaiting { pending_qr }
        | LinkingPhase::CodeIssued { pending_qr, .. }
        | LinkingPhase::CodeSettled { pending_qr } => pending_qr.clone(),
    }
}

fn linked_qr(phase: &LinkingPhase) -> Option<(String, i64)> {
    match phase {
        LinkingPhase::Qr { data, expires_at } => Some((data.clone(), *expires_at)),
        LinkingPhase::Idle => None,
        _ => pending_qr(phase),
    }
}

fn restore_prompt(phase: LinkingPhase, now: i64) -> (LinkingPhase, Vec<LinkingEffect>) {
    let qr = linked_qr(&phase);
    match qr {
        Some((data, expires_at)) if expires_at > now => (
            LinkingPhase::Qr {
                data: data.clone(),
                expires_at,
            },
            vec![LinkingEffect::EmitAuth(AuthPrompt::QrCode {
                data,
                expires_at: Some(expires_at),
            })],
        ),
        _ => (
            LinkingPhase::Idle,
            vec![LinkingEffect::EmitAuth(AuthPrompt::None)],
        ),
    }
}

fn restore_quiet(phase: &LinkingPhase) -> LinkingPhase {
    match linked_qr(phase) {
        Some((data, expires_at)) => LinkingPhase::Qr { data, expires_at },
        None => LinkingPhase::Idle,
    }
}

pub fn step_linking(
    phase: LinkingPhase,
    event: LinkingEvent,
    now: i64,
) -> (LinkingPhase, Vec<LinkingEffect>) {
    match event {
        LinkingEvent::Reset => (LinkingPhase::Idle, Vec::new()),
        LinkingEvent::QrCode { data, expires_at } => match phase {
            LinkingPhase::Idle | LinkingPhase::Qr { .. } => {
                let prompt = AuthPrompt::QrCode {
                    data: data.clone(),
                    expires_at: Some(expires_at),
                };
                (
                    LinkingPhase::Qr { data, expires_at },
                    vec![LinkingEffect::EmitAuth(prompt)],
                )
            }
            LinkingPhase::CodePreparing {
                visibility: QrVisibility::Visible,
                ..
            } => (
                LinkingPhase::CodePreparing {
                    pending_qr: Some((data.clone(), expires_at)),
                    visibility: QrVisibility::Visible,
                },
                vec![LinkingEffect::EmitAuth(AuthPrompt::QrCode {
                    data,
                    expires_at: Some(expires_at),
                })],
            ),
            LinkingPhase::CodePreparing {
                visibility: QrVisibility::Hidden,
                ..
            } => (
                LinkingPhase::CodePreparing {
                    pending_qr: Some((data, expires_at)),
                    visibility: QrVisibility::Hidden,
                },
                Vec::new(),
            ),
            LinkingPhase::CodeAwaiting { .. } => (
                LinkingPhase::CodeAwaiting {
                    pending_qr: Some((data, expires_at)),
                },
                Vec::new(),
            ),
            LinkingPhase::CodeIssued { code, .. } => (
                LinkingPhase::CodeIssued {
                    code,
                    pending_qr: Some((data, expires_at)),
                },
                Vec::new(),
            ),
            LinkingPhase::CodeSettled { .. } => (
                LinkingPhase::CodeSettled {
                    pending_qr: Some((data, expires_at)),
                },
                Vec::new(),
            ),
        },
        LinkingEvent::RequestCode => match phase {
            LinkingPhase::Idle => (
                LinkingPhase::CodePreparing {
                    pending_qr: None,
                    visibility: QrVisibility::Visible,
                },
                vec![LinkingEffect::CodeReserved],
            ),
            LinkingPhase::Qr {
                data,
                expires_at,
            } => (
                LinkingPhase::CodePreparing {
                    pending_qr: Some((data, expires_at)),
                    visibility: QrVisibility::Visible,
                },
                vec![LinkingEffect::CodeReserved],
            ),
            LinkingPhase::CodePreparing { .. } | LinkingPhase::CodeAwaiting { .. } => {
                (phase, vec![LinkingEffect::CodeRejected])
            }
            LinkingPhase::CodeIssued { pending_qr, .. }
            | LinkingPhase::CodeSettled { pending_qr } => (
                LinkingPhase::CodePreparing {
                    pending_qr,
                    visibility: QrVisibility::Hidden,
                },
                vec![LinkingEffect::CodeReserved],
            ),
        },
        LinkingEvent::CodeStarted => {
            let pending_qr = linked_qr(&phase);
            (LinkingPhase::CodeAwaiting { pending_qr }, Vec::new())
        }
        LinkingEvent::CodeAbandoned => match phase {
            LinkingPhase::CodePreparing {
                visibility: QrVisibility::Hidden,
                pending_qr,
            } => (LinkingPhase::CodeSettled { pending_qr }, Vec::new()),
            LinkingPhase::CodePreparing {
                visibility: QrVisibility::Visible,
                ..
            } => (restore_quiet(&phase), Vec::new()),
            LinkingPhase::CodeAwaiting { pending_qr } => {
                (LinkingPhase::CodeSettled { pending_qr }, Vec::new())
            }
            LinkingPhase::CodeIssued { pending_qr, .. } => {
                (LinkingPhase::CodeSettled { pending_qr }, Vec::new())
            }
            other => (other, Vec::new()),
        },
        LinkingEvent::CodeIssued { code } => {
            let pending_qr = linked_qr(&phase);
            (
                LinkingPhase::CodeIssued {
                    code: code.clone(),
                    pending_qr,
                },
                vec![LinkingEffect::EmitAuth(AuthPrompt::PairingCode { code })],
            )
        }
        LinkingEvent::PromptCode { code } => (
            phase,
            vec![LinkingEffect::EmitAuth(AuthPrompt::PairingCode { code })],
        ),
        LinkingEvent::CodeFailed { already_linked } => {
            if already_linked {
                match phase {
                    LinkingPhase::CodeAwaiting { pending_qr }
                    | LinkingPhase::CodeIssued { pending_qr, .. }
                    | LinkingPhase::CodeSettled { pending_qr } => {
                        (LinkingPhase::CodeSettled { pending_qr }, Vec::new())
                    }
                    LinkingPhase::CodePreparing {
                        pending_qr,
                        visibility: QrVisibility::Hidden,
                    } => (LinkingPhase::CodeSettled { pending_qr }, Vec::new()),
                    other => (other, Vec::new()),
                }
            } else {
                restore_prompt(phase, now)
            }
        }
        LinkingEvent::CancelCode => restore_prompt(phase, now),
        LinkingEvent::SessionEnded => match phase {
            LinkingPhase::CodePreparing {
                visibility: QrVisibility::Visible,
                ..
            } => (restore_quiet(&phase), Vec::new()),
            LinkingPhase::CodePreparing {
                visibility: QrVisibility::Hidden,
                pending_qr,
            } => (LinkingPhase::CodeSettled { pending_qr }, Vec::new()),
            LinkingPhase::CodeAwaiting { pending_qr } => {
                (LinkingPhase::CodeSettled { pending_qr }, Vec::new())
            }
            other => (other, Vec::new()),
        },
    }
}

impl Core {
    pub fn linking_event(&self, event: LinkingEvent) -> Vec<LinkingEffect> {
        let effects = {
            let mut phase = lock(&self.linking);
            let current = std::mem::take(&mut *phase);
            let (next, effects) = step_linking(current, event, now());
            *phase = next;
            effects
        };
        for effect in &effects {
            if let LinkingEffect::EmitAuth(prompt) = effect {
                self.emit(BackendEvent::Auth(prompt.clone()));
            }
        }
        effects
    }

    pub fn reset_linking(&self) {
        self.linking_event(LinkingEvent::Reset);
    }
}
