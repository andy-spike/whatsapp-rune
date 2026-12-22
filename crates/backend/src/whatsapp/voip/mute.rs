use super::*;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum MuteRequest {
    #[default]
    Idle,
    Pending { seq: u64, muted: bool },
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct MuteController {
    next_seq: u64,
    request: MuteRequest,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum MuteResolution {
    Ignore,
    MuteDone,
    UnmuteApply,
    MuteFailed,
    UnmuteFailed,
}

impl MuteController {
    pub(super) fn request(&mut self, muted: bool) -> u64 {
        self.next_seq = self.next_seq.wrapping_add(1).max(1);
        self.request = MuteRequest::Pending {
            seq: self.next_seq,
            muted,
        };
        self.next_seq
    }

    pub(super) fn is_latest(&self, seq: u64, muted: bool) -> bool {
        self.request == (MuteRequest::Pending { seq, muted })
    }

    pub(super) fn resolve(&mut self, seq: u64, muted: bool, ok: bool) -> MuteResolution {
        if !self.is_latest(seq, muted) {
            return MuteResolution::Ignore;
        }
        self.request = MuteRequest::Idle;
        match (muted, ok) {
            (true, true) => MuteResolution::MuteDone,
            (true, false) => MuteResolution::MuteFailed,
            (false, true) => MuteResolution::UnmuteApply,
            (false, false) => MuteResolution::UnmuteFailed,
        }
    }
}

pub(crate) fn begin_mute(
    core: &Core,
    state: &mut ActiveCallState,
    bridge: &dyn VoipAudioIo,
    muted: bool,
) -> bool {
    if muted {
        bridge.set_mic_muted(true);
        let changed = !state.muted;
        state.muted = true;
        changed | apply_local_mute(core, state, true)
    } else {
        false
    }
}

pub(crate) fn apply_unmute(
    core: &Core,
    state: &mut ActiveCallState,
    bridge: &dyn VoipAudioIo,
) -> bool {
    bridge.set_mic_muted(false);
    let changed = state.muted;
    state.muted = false;
    changed | apply_local_mute(core, state, false)
}

impl VoipManager {
    pub fn set_call_muted(&self, core: &Arc<Core>, muted: bool) {
        let (seq, call_seq, state, handle) = {
            let mut inner = lock_voip(&self.inner);
            let VoipInner { slot, mute, .. } = &mut *inner;
            let CallSlot::Active(active) = slot else {
                return;
            };
            let seq = mute.request(muted);
            let call_seq = active.seq;
            let changed = begin_mute(core, &mut active.state, &*active.bridge, muted);
            let state = changed.then(|| active.state.clone());
            let handle = active.handle.clone();
            (seq, call_seq, state, handle)
        };
        if let Some(state) = state {
            core.emit(BackendEvent::ActiveCallUpdated(Some(state)));
        }
        let core = core.clone();
        let inner = self.inner.clone();
        let mute_lock = self.mute_lock.clone();
        tokio::spawn(async move {
            let _guard = mute_lock.lock().await;
            let is_latest = {
                let guard = lock_voip(&inner);
                matches!(
                    &guard.slot,
                    CallSlot::Active(active) if active.seq == call_seq
                ) && guard.mute.is_latest(seq, muted)
            };
            if !is_latest {
                return;
            }
            let ok = if muted {
                handle.set_muted(true).await.is_ok()
            } else {
                handle.set_muted(false).await.is_ok()
            };
            let resolution = {
                let mut guard = lock_voip(&inner);
                let active_current = matches!(
                    &guard.slot,
                    CallSlot::Active(active) if active.seq == call_seq
                );
                if !active_current {
                    MuteResolution::Ignore
                } else {
                    guard.mute.resolve(seq, muted, ok)
                }
            };
            match resolution {
                MuteResolution::Ignore | MuteResolution::MuteDone => {}
                MuteResolution::MuteFailed | MuteResolution::UnmuteFailed => {
                    toast(&core, "Couldn't update the microphone", true);
                }
                MuteResolution::UnmuteApply => {
                    let state = {
                        let mut guard = lock_voip(&inner);
                        match &mut guard.slot {
                            CallSlot::Active(active) if active.seq == call_seq => {
                                let changed =
                                    apply_unmute(&core, &mut active.state, &*active.bridge);
                                changed.then(|| active.state.clone())
                            }
                            _ => None,
                        }
                    };
                    if let Some(state) = state {
                        core.emit(BackendEvent::ActiveCallUpdated(Some(state)));
                    }
                }
            }
        });
    }

}
