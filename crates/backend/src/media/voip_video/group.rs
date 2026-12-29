use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use whatsapp_rust::voip::VideoFrame;

use super::{
    AuQueue, DecodeInput, DecoderSession, KeyframeRequesterSlot, LatestFrameSlot,
    PEER_VIDEO_HEIGHT, PEER_VIDEO_WIDTH,
};

pub const GROUP_PEER_WIDTH: u32 = 480;
pub const GROUP_PEER_HEIGHT: u32 = 360;
pub const GROUP_MAX_DECODERS: usize = 4;
pub const GROUP_PEER_STALE: Duration = Duration::from_secs(3);

#[derive(Clone)]
pub struct PeerVideoSlotSnapshot {
    pub id: u64,
    pub key: String,
    pub sender: String,
    pub device: Option<String>,
    pub slot: LatestFrameSlot,
}

impl std::fmt::Debug for PeerVideoSlotSnapshot {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PeerVideoSlotSnapshot")
            .field("id", &self.id)
            .field("key", &self.key)
            .field("sender", &self.sender)
            .field("device", &self.device)
            .finish()
    }
}

struct GroupDecoder {
    id: u64,
    sender: String,
    device: Option<String>,
    screen: bool,
    slot: LatestFrameSlot,
    feed: AuQueue<DecodeInput>,
    session: DecoderSession,
    last_frame: Instant,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum GroupRouterPhase {
    Active,
    Stopped,
}

struct GroupState {
    phase: GroupRouterPhase,
    decoders: HashMap<String, GroupDecoder>,
    screen_sharer: Option<String>,
    active_participants: Option<HashSet<String>>,
    next_id: u64,
}

struct GroupShared {
    state: Mutex<GroupState>,
    expiry: Condvar,
    requester: Mutex<KeyframeRequesterSlot>,
    waker: Mutex<Option<Arc<dyn Fn() + Send + Sync>>>,
    stale: Duration,
}

struct Maintenance {
    shared: Arc<GroupShared>,
    stop: Arc<AtomicBool>,
    thread: Mutex<Option<JoinHandle<()>>>,
}

impl Maintenance {
    fn ensure_running(&self) {
        let mut slot = self
            .thread
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if slot.as_ref().is_some_and(|handle| !handle.is_finished()) {
            return;
        }
        if let Some(previous) = slot.take() {
            let _ = previous.join();
        }
        let shared = self.shared.clone();
        let stop = self.stop.clone();
        *slot = std::thread::Builder::new()
            .name("voip-group-video-expire".into())
            .spawn(move || expire_loop(&shared, &stop))
            .ok();
    }
}

impl Drop for Maintenance {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        self.shared.expiry.notify_all();
        if let Some(thread) = self
            .thread
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
        {
            let _ = thread.join();
        }
    }
}

fn expire_loop(shared: &GroupShared, stop: &AtomicBool) {
    loop {
        if stop.load(Ordering::SeqCst) {
            return;
        }
        let mut state = shared
            .state
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if state.decoders.is_empty() {
            return;
        }
        let now = Instant::now();
        let mut expired = Vec::new();
        let mut next: Option<Instant> = None;
        for (key, decoder) in &state.decoders {
            let deadline = decoder.last_frame + shared.stale;
            if deadline <= now {
                expired.push(key.clone());
            } else {
                next = Some(next.map_or(deadline, |current| current.min(deadline)));
            }
        }
        if !expired.is_empty() {
            for key in expired {
                if let Some(decoder) = state.decoders.remove(&key) {
                    decoder.session.stop();
                }
            }
            drop(state);
            wake(shared);
            continue;
        }
        let Some(deadline) = next else {
            return;
        };
        let wait = deadline.saturating_duration_since(now);
        let (guard, timeout) = shared
            .expiry
            .wait_timeout(state, wait)
            .unwrap_or_else(|error| error.into_inner());
        state = guard;
        if stop.load(Ordering::SeqCst) {
            return;
        }
        let _ = timeout;
    }
}

#[derive(Clone)]
pub struct GroupPeerVideo {
    shared: Arc<GroupShared>,
    maintenance: Arc<Maintenance>,
}

impl GroupPeerVideo {
    pub(crate) fn new() -> Self {
        Self::with_stale(GROUP_PEER_STALE)
    }

    fn with_stale(stale: Duration) -> Self {
        let shared = Arc::new(GroupShared {
            state: Mutex::new(GroupState {
                phase: GroupRouterPhase::Active,
                decoders: HashMap::new(),
                screen_sharer: None,
                active_participants: None,
                next_id: 1,
            }),
            expiry: Condvar::new(),
            requester: Mutex::new(Arc::new(Mutex::new(None))),
            waker: Mutex::new(None),
            stale,
        });
        let maintenance = Arc::new(Maintenance {
            shared: shared.clone(),
            stop: Arc::new(AtomicBool::new(false)),
            thread: Mutex::new(None),
        });
        Self {
            shared,
            maintenance,
        }
    }

    #[cfg(test)]
    pub(crate) fn with_stale_for_test(stale: Duration) -> Self {
        Self::with_stale(stale)
    }

    pub(crate) fn reset(&self, requester: KeyframeRequesterSlot) {
        *self
            .shared
            .requester
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = requester;
        let mut state = self
            .shared
            .state
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        state.phase = GroupRouterPhase::Active;
        for (_, decoder) in state.decoders.drain() {
            decoder.session.stop();
        }
        state.screen_sharer = None;
        state.active_participants = None;
        drop(state);
        self.shared.expiry.notify_all();
        wake(&self.shared);
    }

    pub(crate) fn clear(&self) {
        let mut state = self
            .shared
            .state
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        state.phase = GroupRouterPhase::Stopped;
        for (_, decoder) in state.decoders.drain() {
            decoder.session.stop();
        }
        state.screen_sharer = None;
        state.active_participants = None;
        drop(state);
        self.shared.expiry.notify_all();
        wake(&self.shared);
    }

    pub(crate) fn set_waker(&self, waker: Arc<dyn Fn() + Send + Sync>) {
        *self
            .shared
            .waker
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(waker);
    }

    pub(crate) fn snapshot_slots(&self) -> Vec<PeerVideoSlotSnapshot> {
        let state = self
            .shared
            .state
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let mut slots: Vec<PeerVideoSlotSnapshot> = state
            .decoders
            .iter()
            .map(|(key, decoder)| PeerVideoSlotSnapshot {
                id: decoder.id,
                key: key.clone(),
                sender: decoder.sender.clone(),
                device: decoder.device.clone(),
                slot: decoder.slot.clone(),
            })
            .collect();
        slots.sort_by_key(|slot| slot.id);
        slots
    }

    pub(crate) fn set_screen_sharer(&self, sharer: Option<String>) {
        let changed = {
            let mut state = self
                .shared
                .state
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            if state.screen_sharer == sharer {
                return;
            }
            state.screen_sharer = sharer.clone();
            let mut remove = Vec::new();
            for (key, decoder) in &state.decoders {
                let should_be_screen = sharer.as_deref() == Some(decoder.sender.as_str());
                if decoder.screen != should_be_screen {
                    remove.push(key.clone());
                }
            }
            let any = !remove.is_empty();
            for key in remove {
                if let Some(decoder) = state.decoders.remove(&key) {
                    decoder.session.stop();
                }
            }
            any
        };
        if changed {
            self.shared.expiry.notify_all();
            request_keyframe(&self.shared);
            wake(&self.shared);
        }
    }

    pub(crate) fn update_participants(&self, participants: Vec<String>) {
        let active: HashSet<String> = participants.into_iter().collect();
        let changed = {
            let mut state = self
                .shared
                .state
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            state.active_participants = Some(active.clone());
            let remove: Vec<String> = state
                .decoders
                .iter()
                .filter(|(_, decoder)| !active.contains(&decoder.sender))
                .map(|(key, _)| key.clone())
                .collect();
            let any = !remove.is_empty();
            for key in remove {
                if let Some(decoder) = state.decoders.remove(&key) {
                    decoder.session.stop();
                }
            }
            any
        };
        if changed {
            self.shared.expiry.notify_all();
            wake(&self.shared);
        }
    }

    pub(crate) fn route(&self, frame: VideoFrame) -> bool {
        let Some(sender) = frame
            .sender
            .as_ref()
            .or(frame.device.as_ref())
            .map(|jid| jid.to_non_ad_string())
        else {
            return false;
        };
        let device = frame.device.as_ref().map(ToString::to_string);
        let key = device
            .as_ref()
            .map(|device| format!("{sender}#{device}"))
            .unwrap_or_else(|| sender.clone());
        let mut inserted = false;
        let mut state = self
            .shared
            .state
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if state.phase == GroupRouterPhase::Stopped {
            return false;
        }
        if let Some(active) = &state.active_participants
            && !active.contains(&sender)
        {
            return false;
        }
        let screen = state.screen_sharer.as_deref() == Some(sender.as_str());
        if let Some(existing) = state.decoders.get(&key)
            && existing.screen != screen
            && let Some(decoder) = state.decoders.remove(&key)
        {
            decoder.session.stop();
        }
        if !state.decoders.contains_key(&key) {
            if state.decoders.len() >= GROUP_MAX_DECODERS {
                if screen {
                    let evict = state
                        .decoders
                        .iter()
                        .filter(|(_, decoder)| !decoder.screen)
                        .min_by_key(|(_, decoder)| decoder.last_frame)
                        .map(|(key, _)| key.clone());
                    if let Some(evict) = evict
                        && let Some(decoder) = state.decoders.remove(&evict)
                    {
                        decoder.session.stop();
                    } else {
                        return false;
                    }
                } else {
                    return false;
                }
            }
            let (width, height) = if screen {
                (PEER_VIDEO_WIDTH, PEER_VIDEO_HEIGHT)
            } else {
                (GROUP_PEER_WIDTH, GROUP_PEER_HEIGHT)
            };
            let slot = LatestFrameSlot::new();
            if let Some(waker) = self
                .shared
                .waker
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .clone()
            {
                slot.set_waker(waker);
            }
            let requester = self
                .shared
                .requester
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .clone();
            let Ok((session, feed)) =
                DecoderSession::spawn_participant(width, height, slot.clone(), requester)
            else {
                return false;
            };
            let id = state.next_id;
            state.next_id = state.next_id.wrapping_add(1).max(1);
            state.decoders.insert(
                key.clone(),
                GroupDecoder {
                    id,
                    sender,
                    device,
                    screen,
                    slot,
                    feed,
                    session,
                    last_frame: Instant::now(),
                },
            );
            inserted = true;
            request_keyframe(&self.shared);
        }
        let Some(decoder) = state.decoders.get_mut(&key) else {
            return false;
        };
        decoder.last_frame = Instant::now();
        let keyframe = frame.keyframe || super::au_has_idr(&frame.data);
        decoder.feed.push(
            DecodeInput {
                data: frame.data,
                orientation: frame.orientation,
            },
            keyframe,
        );
        drop(state);
        if inserted {
            self.shared.expiry.notify_all();
            self.maintenance.ensure_running();
        }
        wake(&self.shared);
        true
    }
}

fn wake(shared: &GroupShared) {
    if let Some(waker) = shared
        .waker
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone()
    {
        waker();
    }
}

fn request_keyframe(shared: &GroupShared) {
    let requester = shared
        .requester
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone();
    let callback = requester.lock().unwrap_or_else(PoisonError::into_inner).clone();
    if let Some(callback) = callback {
        callback();
    }
}
