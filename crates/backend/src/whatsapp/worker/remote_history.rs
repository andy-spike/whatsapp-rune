use super::*;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum RemoteHistoryPhase {
    Requesting,
    Awaiting { session_id: String },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum RemoteHistoryEvent<'a> {
    RequestIdAcquired {
        request_id: &'a str,
    },
    Synced {
        session_id: &'a str,
        chat_matched: bool,
    },
    Timeout {
        request_id: &'a str,
    },
    Failed,
    Disconnected,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum RemoteHistoryOutcome {
    Stay,
    Awaiting,
    Complete,
}

pub(super) fn step_remote_history(
    phase: RemoteHistoryPhase,
    event: RemoteHistoryEvent<'_>,
) -> (RemoteHistoryPhase, RemoteHistoryOutcome) {
    match event {
        RemoteHistoryEvent::RequestIdAcquired { request_id } => (
            RemoteHistoryPhase::Awaiting {
                session_id: request_id.to_owned(),
            },
            RemoteHistoryOutcome::Awaiting,
        ),
        RemoteHistoryEvent::Synced {
            session_id,
            chat_matched,
        } => {
            let matched = chat_matched
                || matches!(
                    &phase,
                    RemoteHistoryPhase::Awaiting { session_id: awaiting }
                        if awaiting == session_id
                );
            let outcome = if matched {
                RemoteHistoryOutcome::Complete
            } else {
                RemoteHistoryOutcome::Stay
            };
            (phase, outcome)
        }
        RemoteHistoryEvent::Timeout { request_id } => {
            let matched = matches!(
                &phase,
                RemoteHistoryPhase::Awaiting { session_id } if session_id == request_id
            );
            let outcome = if matched {
                RemoteHistoryOutcome::Complete
            } else {
                RemoteHistoryOutcome::Stay
            };
            (phase, outcome)
        }
        RemoteHistoryEvent::Failed | RemoteHistoryEvent::Disconnected => {
            (phase, RemoteHistoryOutcome::Complete)
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct RemoteHistoryRequest {
    pub(super) phase: RemoteHistoryPhase,
    pub(super) before: MessageCursor,
    pub(super) limit: usize,
}

impl Worker {
    pub(super) fn fail_inflight_remote_history(&self) {
        let interrupted: Vec<(ChatId, RemoteHistoryRequest)> =
            lock(&self.remote_history_in_flight).drain().collect();
        for (chat, request) in interrupted {
            let (_, outcome) = step_remote_history(request.phase, RemoteHistoryEvent::Disconnected);
            if matches!(outcome, RemoteHistoryOutcome::Complete) {
                self.core
                    .emit(BackendEvent::RemoteHistoryFetched { chat, added: 0 });
            }
        }
    }

    pub(super) fn fetch_remote_history(
        &mut self,
        chat: ChatId,
        oldest_id: MessageId,
        oldest_from_me: bool,
        oldest_timestamp: i64,
        oldest_seq: i64,
        count: u32,
    ) {
        let core = self.core.clone();
        let chat = core.resolve_merged(&chat);
        let limit = if count == 0 {
            50
        } else {
            (count as usize).clamp(1, 100)
        };
        {
            let mut in_flight = lock(&self.remote_history_in_flight);
            if in_flight.contains_key(&chat) {
                return;
            }
            in_flight.insert(
                chat.clone(),
                RemoteHistoryRequest {
                    phase: RemoteHistoryPhase::Requesting,
                    before: MessageCursor {
                        timestamp: oldest_timestamp,
                        seq: oldest_seq,
                        id: oldest_id.clone(),
                    },
                    limit,
                },
            );
        }
        let client = self.client();
        let in_flight = self.remote_history_in_flight.clone();
        self.tasks.spawn(async move {
            let Some(request_id) = actions::fetch_remote_history(
                core.clone(),
                client,
                chat.clone(),
                oldest_id,
                oldest_from_me,
                oldest_timestamp,
                count,
            )
            .await
            else {
                let mut map = lock(&in_flight);
                if let Some(request) = map.get_mut(&chat) {
                    let (next, outcome) =
                        step_remote_history(request.phase.clone(), RemoteHistoryEvent::Failed);
                    request.phase = next;
                    if matches!(outcome, RemoteHistoryOutcome::Complete) {
                        map.remove(&chat);
                    }
                }
                return;
            };
            {
                let mut map = lock(&in_flight);
                let Some(request) = map.get_mut(&chat) else {
                    return;
                };
                let (next, outcome) = step_remote_history(
                    request.phase.clone(),
                    RemoteHistoryEvent::RequestIdAcquired {
                        request_id: &request_id,
                    },
                );
                request.phase = next;
                if !matches!(outcome, RemoteHistoryOutcome::Awaiting) {
                    return;
                }
            }
            tokio::time::sleep(REMOTE_HISTORY_TIMEOUT).await;
            let timed_out = {
                let mut map = lock(&in_flight);
                let Some(request) = map.get_mut(&chat) else {
                    return;
                };
                let (next, outcome) = step_remote_history(
                    request.phase.clone(),
                    RemoteHistoryEvent::Timeout {
                        request_id: &request_id,
                    },
                );
                request.phase = next;
                if matches!(outcome, RemoteHistoryOutcome::Complete) {
                    map.remove(&chat);
                    true
                } else {
                    false
                }
            };
            if timed_out {
                core.emit(BackendEvent::RemoteHistoryFetched { chat, added: 0 });
            }
        });
    }
}
