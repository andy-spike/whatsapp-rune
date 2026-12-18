use crate::domain::ReceiptState;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResendPhase {
    Idle,
    Failed,
    StuckPending,
    InFlightPending,
    Ineligible,
    ResentRaw,
    Reuploading,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ResendEvent {
    Inspect {
        outgoing: bool,
        receipt: ReceiptState,
        in_flight: bool,
    },
    Retry {
        raw_available: bool,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ResendEffect {
    MarkPending,
    TrackSending,
    NotifyPending,
    RefreshPreview,
}

pub fn step_resend(
    phase: ResendPhase,
    event: ResendEvent,
) -> (ResendPhase, Vec<ResendEffect>) {
    match event {
        ResendEvent::Inspect {
            outgoing,
            receipt,
            in_flight,
        } => {
            if !outgoing {
                (ResendPhase::Ineligible, Vec::new())
            } else if receipt == ReceiptState::Failed {
                (ResendPhase::Failed, Vec::new())
            } else if receipt == ReceiptState::Pending {
                if in_flight {
                    (ResendPhase::InFlightPending, Vec::new())
                } else {
                    (ResendPhase::StuckPending, Vec::new())
                }
            } else {
                (ResendPhase::Ineligible, Vec::new())
            }
        }
        ResendEvent::Retry { raw_available } => match phase {
            ResendPhase::Failed | ResendPhase::StuckPending => {
                let next = if raw_available {
                    ResendPhase::ResentRaw
                } else {
                    ResendPhase::Reuploading
                };
                (
                    next,
                    vec![
                        ResendEffect::MarkPending,
                        ResendEffect::TrackSending,
                        ResendEffect::NotifyPending,
                        ResendEffect::RefreshPreview,
                    ],
                )
            }
            other => (other, Vec::new()),
        },
    }
}
