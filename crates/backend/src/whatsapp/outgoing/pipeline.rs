#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DeliveryPhase {
    Queued,
    Sending,
    Sent,
    QueuedOffline,
    Failed { error: String },
    Dismissed,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DeliveryEvent {
    MessageMissing,
    BeginSend,
    SendSucceeded,
    SendDeferredOffline,
    SendFailed { error: String },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DeliveryEffect {
    ClearSending,
    MarkSent,
    QueueOffline,
    Fail { error: String },
}

pub fn step_delivery(
    phase: DeliveryPhase,
    event: DeliveryEvent,
) -> (DeliveryPhase, Vec<DeliveryEffect>) {
    match (phase, event) {
        (DeliveryPhase::Queued, DeliveryEvent::MessageMissing) => {
            (DeliveryPhase::Dismissed, vec![DeliveryEffect::ClearSending])
        }
        (DeliveryPhase::Queued, DeliveryEvent::BeginSend) => (DeliveryPhase::Sending, Vec::new()),
        (DeliveryPhase::Sending, DeliveryEvent::SendSucceeded) => (
            DeliveryPhase::Sent,
            vec![DeliveryEffect::ClearSending, DeliveryEffect::MarkSent],
        ),
        (DeliveryPhase::Sending, DeliveryEvent::SendDeferredOffline) => (
            DeliveryPhase::QueuedOffline,
            vec![DeliveryEffect::ClearSending, DeliveryEffect::QueueOffline],
        ),
        (DeliveryPhase::Sending, DeliveryEvent::SendFailed { error }) => (
            DeliveryPhase::Failed {
                error: error.clone(),
            },
            vec![DeliveryEffect::ClearSending, DeliveryEffect::Fail { error }],
        ),
        (phase, _) => (phase, Vec::new()),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UploadPhase {
    Preparing,
    Uploading,
    Building,
    Ready,
    Failed,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UploadEvent {
    UploadStarted,
    UploadSucceeded,
    UploadFailed { error: String },
    Built,
    BuildFailed { error: String },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UploadEffect {
    ReportFailure { error: String },
    RawReady,
}

pub fn step_upload(phase: UploadPhase, event: UploadEvent) -> (UploadPhase, Vec<UploadEffect>) {
    match (phase, event) {
        (UploadPhase::Preparing, UploadEvent::UploadStarted) => {
            (UploadPhase::Uploading, Vec::new())
        }
        (UploadPhase::Uploading, UploadEvent::UploadSucceeded) => {
            (UploadPhase::Building, Vec::new())
        }
        (UploadPhase::Preparing | UploadPhase::Uploading, UploadEvent::UploadFailed { error }) => (
            UploadPhase::Failed,
            vec![UploadEffect::ReportFailure { error }],
        ),
        (UploadPhase::Building, UploadEvent::Built) => {
            (UploadPhase::Ready, vec![UploadEffect::RawReady])
        }
        (UploadPhase::Building, UploadEvent::BuildFailed { error }) => (
            UploadPhase::Failed,
            vec![UploadEffect::ReportFailure { error }],
        ),
        (phase, _) => (phase, Vec::new()),
    }
}
