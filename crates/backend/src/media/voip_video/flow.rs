use std::collections::VecDeque;
use std::sync::{Arc, Condvar, Mutex, PoisonError};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AuFlow {
    #[default]
    Flowing,
    WaitingForIdr,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AuFlowAction {
    Accept,
    Drop,
    ClearAndAccept,
    ClearAndDrop,
}

pub fn step_au_flow(state: AuFlow, keyframe: bool, queue_full: bool) -> (AuFlow, AuFlowAction) {
    match state {
        AuFlow::Flowing => {
            if !queue_full {
                (AuFlow::Flowing, AuFlowAction::Accept)
            } else if keyframe {
                (AuFlow::Flowing, AuFlowAction::ClearAndAccept)
            } else {
                (AuFlow::WaitingForIdr, AuFlowAction::ClearAndDrop)
            }
        }
        AuFlow::WaitingForIdr => {
            if keyframe {
                (AuFlow::Flowing, AuFlowAction::ClearAndAccept)
            } else {
                (AuFlow::WaitingForIdr, AuFlowAction::Drop)
            }
        }
    }
}

struct QueueState<T> {
    items: VecDeque<T>,
    flow: AuFlow,
    closed: bool,
}

struct QueueShared<T> {
    state: Mutex<QueueState<T>>,
    ready: Condvar,
}

pub struct AuQueue<T> {
    shared: Arc<QueueShared<T>>,
    capacity: usize,
    on_overflow: Option<Arc<dyn Fn() + Send + Sync>>,
}

impl<T> Clone for AuQueue<T> {
    fn clone(&self) -> Self {
        Self {
            shared: self.shared.clone(),
            capacity: self.capacity,
            on_overflow: self.on_overflow.clone(),
        }
    }
}

impl<T: Send + 'static> AuQueue<T> {
    pub fn new(capacity: usize, on_overflow: Option<Arc<dyn Fn() + Send + Sync>>) -> Self {
        Self {
            shared: Arc::new(QueueShared {
                state: Mutex::new(QueueState {
                    items: VecDeque::with_capacity(capacity.max(1)),
                    flow: AuFlow::Flowing,
                    closed: false,
                }),
                ready: Condvar::new(),
            }),
            capacity: capacity.max(1),
            on_overflow,
        }
    }

    pub fn push(&self, item: T, keyframe: bool) {
        let dropped = {
            let mut state = self
                .shared
                .state
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            if state.closed {
                return;
            }
            let full = state.items.len() >= self.capacity;
            let (next, action) = step_au_flow(state.flow, keyframe, full);
            state.flow = next;
            match action {
                AuFlowAction::Accept => {
                    state.items.push_back(item);
                    self.shared.ready.notify_one();
                    false
                }
                AuFlowAction::Drop => true,
                AuFlowAction::ClearAndAccept => {
                    state.items.clear();
                    state.items.push_back(item);
                    self.shared.ready.notify_one();
                    false
                }
                AuFlowAction::ClearAndDrop => {
                    state.items.clear();
                    true
                }
            }
        };
        if dropped && let Some(callback) = &self.on_overflow {
            callback();
        }
    }

    pub fn pop_blocking(&self) -> Option<T> {
        let mut state = self
            .shared
            .state
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        loop {
            if let Some(item) = state.items.pop_front() {
                return Some(item);
            }
            if state.closed {
                return None;
            }
            state = self
                .shared
                .ready
                .wait(state)
                .unwrap_or_else(PoisonError::into_inner);
        }
    }

    pub fn close(&self) {
        let mut state = self
            .shared
            .state
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        state.closed = true;
        self.shared.ready.notify_all();
    }

    pub fn len(&self) -> usize {
        self.shared
            .state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .items
            .len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}
