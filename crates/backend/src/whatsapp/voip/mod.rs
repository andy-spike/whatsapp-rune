use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use whatsapp_rust::Client;
use whatsapp_rust::types::call::{CallAction, IncomingCall};
use whatsapp_rust::voip::{CallEvent, CallEvents, CallHandle, CallLinkMedia, GroupCallUpdate};
use whatsapp_rust::voip_control::MediaCloseReason;

use super::core::{Core, jid_of, now};
use super::jid;
use crate::bridge::BackendEvent;
use crate::domain::{
    ActiveCallParticipant, ActiveCallState, CallDirection, CallPhaseUi, ChatId, ChatKind, UserId,
    parse_call_link_token,
};
use crate::media::{VoipAudioIo, VoipAudioOpener};

mod helpers;
mod pump;
mod state;
mod tasks;

use self::helpers::*;
use self::pump::*;
use self::state::*;
use self::tasks::*;

#[cfg(test)]
mod tests;

pub(super) struct ActiveCall {
    pub(super) state: ActiveCallState,
    pub(super) phase: CallPhaseMachine,
    pub(super) handle: CallHandle,
    pub(super) bridge: Box<dyn VoipAudioIo>,
    pub(super) pump: Option<tokio::task::JoinHandle<()>>,
    pub(super) seq: u64,
    pub(super) started_at: i64,
    pub(super) direction: CallDirection,
}

#[derive(Default)]
pub(super) enum CallSlot {
    #[default]
    Idle,
    Starting {
        seq: u64,
    },
    Active(Box<ActiveCall>),
}

impl CallSlot {
    pub(super) fn phase(&self) -> CallSlotState {
        match self {
            Self::Idle => CallSlotState::Idle,
            Self::Starting { seq } => CallSlotState::Starting { seq: *seq },
            Self::Active(active) => CallSlotState::Active { seq: active.seq },
        }
    }
}

#[derive(Default)]
pub(super) struct VoipInner {
    pub(super) slot: CallSlot,
}

pub(super) fn take_active(slot: &mut CallSlot) -> Option<ActiveCall> {
    if matches!(slot, CallSlot::Active(_)) {
        match std::mem::replace(slot, CallSlot::Idle) {
            CallSlot::Active(active) => Some(*active),
            _ => None,
        }
    } else {
        None
    }
}

pub(super) fn apply_call_slot_transition(
    slot: &mut CallSlot,
    next: CallSlotState,
    effects: &[CallSlotEffect],
) -> Option<ActiveCall> {
    let stop_active = effects
        .iter()
        .any(|effect| matches!(effect, CallSlotEffect::StopActive));
    let taken = if stop_active { take_active(slot) } else { None };
    match next {
        CallSlotState::Idle => *slot = CallSlot::Idle,
        CallSlotState::Starting { seq } => *slot = CallSlot::Starting { seq },
        CallSlotState::Active { .. } => {}
    }
    taken
}

pub struct VoipManager {
    inner: Arc<Mutex<VoipInner>>,
    next_seq: Arc<AtomicU64>,
    audio: Arc<dyn VoipAudioOpener>,
}

impl Default for VoipManager {
    fn default() -> Self {
        Self::new()
    }
}

impl VoipManager {
    pub fn new() -> Self {
        Self::with_audio(crate::media::unavailable_voip_audio())
    }

    pub fn with_audio(audio: Arc<dyn VoipAudioOpener>) -> Self {
        Self {
            inner: Arc::new(Mutex::new(VoipInner::default())),
            next_seq: Arc::new(AtomicU64::new(1)),
            audio,
        }
    }

    pub fn start_voice_call(&self, core: &Arc<Core>, client: Option<Arc<Client>>, chat: ChatId) {
        let Some((client, seq)) = self.reserve_start(core, &client) else {
            return;
        };
        let core = core.clone();
        let inner = self.inner.clone();
        let audio = self.audio.clone();
        tokio::spawn(async move {
            if let Err(message) =
                start_voice_call_task(&core, &client, &chat, &inner, seq, audio).await
            {
                release_starting(&inner, seq);
                toast(&core, message, true);
            }
        });
    }

    pub fn accept_call(&self, core: &Arc<Core>, client: Option<Arc<Client>>, call_id: String) {
        let Some((client, seq)) = self.reserve_start(core, &client) else {
            return;
        };
        let Some(incoming) = core.take_voip_incoming_call(&call_id) else {
            release_starting(&self.inner, seq);
            toast(core, "That call is no longer available", true);
            return;
        };
        let core = core.clone();
        let inner = self.inner.clone();
        let audio = self.audio.clone();
        tokio::spawn(async move {
            if let Err(message) =
                accept_call_task(&core, &client, incoming, &inner, seq, audio).await
            {
                release_starting(&inner, seq);
                toast(&core, message, true);
            }
        });
    }

    pub fn hang_up(&self, core: &Arc<Core>) {
        let active = {
            let mut inner = lock_voip(&self.inner);
            let (next, effects) = step_call_slot(inner.slot.phase(), CallSlotEvent::HangUp);
            apply_call_slot_transition(&mut inner.slot, next, &effects)
        };
        let Some(active) = active else {
            return;
        };
        record_finished_call(core, &active, true);
        let ActiveCall {
            handle,
            bridge,
            pump,
            ..
        } = active;
        if let Some(pump) = pump {
            pump.abort();
        }
        bridge.stop();
        core.emit(BackendEvent::ActiveCallUpdated(None));
        tokio::spawn(async move {
            let _ = handle.terminate().await;
        });
    }

    pub async fn shutdown(&self, core: &Arc<Core>) {
        let active = {
            let mut inner = lock_voip(&self.inner);
            let (next, effects) = step_call_slot(inner.slot.phase(), CallSlotEvent::Shutdown);
            apply_call_slot_transition(&mut inner.slot, next, &effects)
        };
        let Some(active) = active else {
            return;
        };
        record_finished_call(core, &active, true);
        let ActiveCall {
            handle,
            bridge,
            pump,
            ..
        } = active;
        if let Some(pump) = pump {
            pump.abort();
        }
        bridge.stop();
        core.emit(BackendEvent::ActiveCallUpdated(None));
        let _ = handle.terminate().await;
    }

    pub fn set_call_muted(&self, core: &Arc<Core>, muted: bool) {
        let updated = {
            let mut inner = lock_voip(&self.inner);
            let CallSlot::Active(active) = &mut inner.slot else {
                return;
            };
            active.bridge.set_mic_muted(muted);
            if active.state.muted == muted {
                None
            } else {
                active.state.muted = muted;
                Some((active.state.clone(), active.handle.clone()))
            }
        };
        if let Some((state, handle)) = updated {
            core.emit(BackendEvent::ActiveCallUpdated(Some(state)));
            tokio::spawn(async move {
                let _ = handle.set_muted(muted).await;
            });
        }
    }

    pub fn set_call_speaker_muted(&self, core: &Arc<Core>, muted: bool) {
        let state = {
            let mut inner = lock_voip(&self.inner);
            let CallSlot::Active(active) = &mut inner.slot else {
                return;
            };
            active.bridge.set_speaker_muted(muted);
            if active.state.speaker_muted == muted {
                None
            } else {
                active.state.speaker_muted = muted;
                Some(active.state.clone())
            }
        };
        if let Some(state) = state {
            core.emit(BackendEvent::ActiveCallUpdated(Some(state)));
        }
    }

    pub fn create_call_link(&self, core: &Arc<Core>, client: Option<Arc<Client>>, is_video: bool) {
        let Some(client) = online_client(core, &client) else {
            return;
        };
        let media = if is_video {
            CallLinkMedia::Video
        } else {
            CallLinkMedia::Audio
        };
        let core = core.clone();
        tokio::spawn(async move {
            match client.voip().create_call_link(media).await {
                Ok(link) => {
                    let url = link.url();
                    core.emit(BackendEvent::CallLinkCreated { url, is_video });
                }
                Err(error) => {
                    tracing::warn!(%error, "could not create call link");
                    toast(
                        &core,
                        "Couldn't create the call link. Check your connection and try again.",
                        true,
                    );
                }
            }
        });
    }

    pub fn join_call_link(
        &self,
        core: &Arc<Core>,
        client: Option<Arc<Client>>,
        url_or_token: String,
    ) {
        let Some(token) = parse_call_link_token(&url_or_token) else {
            toast(core, "Enter a valid WhatsApp call link", true);
            return;
        };
        if is_video_call_link(&url_or_token) {
            toast(core, "Video call links aren't supported yet", true);
            return;
        }
        let Some((client, seq)) = self.reserve_start(core, &client) else {
            return;
        };
        let core = core.clone();
        let inner = self.inner.clone();
        let audio = self.audio.clone();
        let link_url = format!("https://call.whatsapp.com/voice/{token}");
        tokio::spawn(async move {
            if let Err(message) =
                join_call_link_task(&core, &client, token, link_url, &inner, seq, audio).await
            {
                release_starting(&inner, seq);
                toast(&core, message, true);
            }
        });
    }

    fn reserve_start(
        &self,
        core: &Core,
        client: &Option<Arc<Client>>,
    ) -> Option<(Arc<Client>, u64)> {
        let online = client
            .as_ref()
            .filter(|client| client.is_socket_connected())
            .cloned();
        let seq = self.next_seq.load(Ordering::Relaxed);
        let mut inner = lock_voip(&self.inner);
        let (next, effects) = step_call_slot(
            inner.slot.phase(),
            CallSlotEvent::Reserve {
                online: online.is_some(),
                seq,
            },
        );
        if let Some(CallSlotEffect::Reject(message)) = effects.first() {
            let message = *message;
            drop(inner);
            toast(core, message, true);
            return None;
        }
        let reserved = matches!(effects.first(), Some(CallSlotEffect::Started))
            && matches!(next, CallSlotState::Starting { seq: active } if active == seq);
        if !reserved {
            return None;
        }
        self.next_seq.fetch_add(1, Ordering::Relaxed);
        inner.slot = CallSlot::Starting { seq };
        let client = online?;
        Some((client, seq))
    }
}
