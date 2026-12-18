#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SyncPhase {
    Idle,
    Syncing,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SyncEvent {
    Progress { done: bool },
    IdleTimeout,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SyncEffect {
    EmitConnected,
    EmitConnectedIfLoggedIn,
    RefreshAvatars,
}

pub fn step_history_sync(phase: SyncPhase, event: SyncEvent) -> (SyncPhase, Vec<SyncEffect>) {
    match event {
        SyncEvent::Progress { done: true } => (
            SyncPhase::Idle,
            vec![SyncEffect::EmitConnected, SyncEffect::RefreshAvatars],
        ),
        SyncEvent::Progress { done: false } => (SyncPhase::Syncing, Vec::new()),
        SyncEvent::IdleTimeout => match phase {
            SyncPhase::Syncing => (
                SyncPhase::Idle,
                vec![SyncEffect::EmitConnectedIfLoggedIn],
            ),
            SyncPhase::Idle => (SyncPhase::Idle, Vec::new()),
        },
    }
}
