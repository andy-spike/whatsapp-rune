pub const MAX_PER_CHAT: usize = 8;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum NotificationState {
    #[default]
    Empty,
    Posted {
        ids: Vec<String>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NotificationEvent {
    Posted { id: String },
    RemovedMessage { message_id: String },
    Cleared,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NotificationEffect {
    Remove { ids: Vec<String> },
}

pub fn transition_notification(
    state: NotificationState,
    event: NotificationEvent,
) -> (NotificationState, Vec<NotificationEffect>) {
    match (state, event) {
        (NotificationState::Empty, NotificationEvent::Posted { id }) => {
            (NotificationState::Posted { ids: vec![id] }, Vec::new())
        }
        (NotificationState::Posted { mut ids }, NotificationEvent::Posted { id }) => {
            if ids.contains(&id) {
                return (NotificationState::Posted { ids }, Vec::new());
            }
            ids.push(id);
            let mut effects = Vec::new();
            if ids.len() > MAX_PER_CHAT {
                let stale = ids.remove(0);
                effects.push(NotificationEffect::Remove { ids: vec![stale] });
            }
            (NotificationState::Posted { ids }, effects)
        }
        (NotificationState::Empty, NotificationEvent::RemovedMessage { .. }) => {
            (NotificationState::Empty, Vec::new())
        }
        (NotificationState::Posted { ids }, NotificationEvent::RemovedMessage { message_id }) => {
            if message_id.is_empty() {
                return (NotificationState::Posted { ids }, Vec::new());
            }
            let suffix = format!("/{message_id}");
            let reaction = format!("/reaction-{message_id}-");
            let (removed, remaining): (Vec<String>, Vec<String>) = ids
                .into_iter()
                .partition(|id| id.ends_with(&suffix) || id.contains(&reaction));
            let effects = if removed.is_empty() {
                Vec::new()
            } else {
                vec![NotificationEffect::Remove { ids: removed }]
            };
            let next = if remaining.is_empty() {
                NotificationState::Empty
            } else {
                NotificationState::Posted { ids: remaining }
            };
            (next, effects)
        }
        (NotificationState::Empty, NotificationEvent::Cleared) => {
            (NotificationState::Empty, Vec::new())
        }
        (NotificationState::Posted { ids }, NotificationEvent::Cleared) => {
            let effects = if ids.is_empty() {
                Vec::new()
            } else {
                vec![NotificationEffect::Remove { ids }]
            };
            (NotificationState::Empty, effects)
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum ActivationTokenState {
    #[default]
    Missing,
    Stored(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ActivationTokenEvent {
    Store(String),
    Clear,
    Take,
}

pub fn transition_activation_token(
    state: ActivationTokenState,
    event: ActivationTokenEvent,
) -> (ActivationTokenState, Option<String>) {
    match event {
        ActivationTokenEvent::Store(token) => (ActivationTokenState::Stored(token), None),
        ActivationTokenEvent::Clear => (ActivationTokenState::Missing, None),
        ActivationTokenEvent::Take => match state {
            ActivationTokenState::Stored(token) => (ActivationTokenState::Missing, Some(token)),
            ActivationTokenState::Missing => (ActivationTokenState::Missing, None),
        },
    }
}
