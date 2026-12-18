use std::time::Duration;

use super::{INITIAL_SYNC_IDLE, SYNC_IDLE};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SyncPhase {
    Idle,
    AwaitingInitialSync,
    AwaitingInitialSyncDisconnected,
    Syncing,
}

impl SyncPhase {
    pub fn idle_timeout(self) -> Option<Duration> {
        match self {
            SyncPhase::AwaitingInitialSync => Some(INITIAL_SYNC_IDLE),
            SyncPhase::Syncing => Some(SYNC_IDLE),
            SyncPhase::Idle | SyncPhase::AwaitingInitialSyncDisconnected => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SyncEvent {
    Paired,
    Connected,
    Disconnected,
    OfflineSyncCompleted,
    Progress { done: bool, has_chats: bool },
    IdleTimeout,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SyncEffect {
    EmitSyncingInitial,
    EmitConnected,
    EmitConnectedIfLoggedIn,
    RefreshAvatars,
}

pub fn step_history_sync(phase: SyncPhase, event: SyncEvent) -> (SyncPhase, Vec<SyncEffect>) {
    match event {
        SyncEvent::Paired => (
            SyncPhase::AwaitingInitialSync,
            vec![SyncEffect::EmitSyncingInitial],
        ),
        SyncEvent::Connected => match phase {
            SyncPhase::Idle => (SyncPhase::Idle, vec![SyncEffect::EmitConnected]),
            SyncPhase::AwaitingInitialSync | SyncPhase::AwaitingInitialSyncDisconnected => (
                SyncPhase::AwaitingInitialSync,
                vec![SyncEffect::EmitSyncingInitial],
            ),
            SyncPhase::Syncing => (SyncPhase::Syncing, Vec::new()),
        },
        SyncEvent::Disconnected => match phase {
            SyncPhase::AwaitingInitialSync | SyncPhase::AwaitingInitialSyncDisconnected => (
                SyncPhase::AwaitingInitialSyncDisconnected,
                Vec::new(),
            ),
            SyncPhase::Idle | SyncPhase::Syncing => (SyncPhase::Idle, Vec::new()),
        },
        SyncEvent::OfflineSyncCompleted => match phase {
            SyncPhase::Idle => (
                SyncPhase::Idle,
                vec![SyncEffect::EmitConnected, SyncEffect::RefreshAvatars],
            ),
            SyncPhase::AwaitingInitialSync
            | SyncPhase::AwaitingInitialSyncDisconnected
            | SyncPhase::Syncing => (phase, vec![SyncEffect::RefreshAvatars]),
        },
        SyncEvent::Progress { done, has_chats } => {
            if done {
                if phase == SyncPhase::AwaitingInitialSync && !has_chats {
                    (
                        SyncPhase::AwaitingInitialSync,
                        vec![SyncEffect::EmitSyncingInitial],
                    )
                } else {
                    (
                        SyncPhase::Idle,
                        vec![SyncEffect::EmitConnected, SyncEffect::RefreshAvatars],
                    )
                }
            } else if phase == SyncPhase::AwaitingInitialSync && !has_chats {
                (SyncPhase::AwaitingInitialSync, Vec::new())
            } else {
                (SyncPhase::Syncing, Vec::new())
            }
        }
        SyncEvent::IdleTimeout => match phase {
            SyncPhase::AwaitingInitialSync | SyncPhase::Syncing => (
                SyncPhase::Idle,
                vec![
                    SyncEffect::EmitConnectedIfLoggedIn,
                    SyncEffect::RefreshAvatars,
                ],
            ),
            SyncPhase::Idle | SyncPhase::AwaitingInitialSyncDisconnected => (phase, Vec::new()),
        },
    }
}
