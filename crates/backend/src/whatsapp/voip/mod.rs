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
    ActiveCallParticipant, ActiveCallState, CallDirection, CallLinkPreviewInfo,
    CallLocalVideoState, CallPhaseUi, CallVideoState, ChatId, ChatKind, UserId,
    parse_call_link_token,
};
use crate::media::{
    ScreenShareProvider, VoipAudioIo, VoipAudioOpener, VoipVideoError,
    VoipVideoIo, VoipVideoOpener, unavailable_screen_share, unavailable_voip_video,
};
use whatsapp_rust::async_channel::{Receiver, Sender};

mod controls;
mod helpers;
mod pump;
mod screen_actions;
mod screen_share;
mod state;
mod tasks;
mod video_actions;
mod video_state;
mod waitroom;

use self::controls::*;
use self::helpers::*;
use self::pump::*;
use self::screen_actions::*;
use self::screen_share::*;
use self::state::*;
use self::tasks::*;
use self::video_actions::*;
use self::video_state::*;
use self::waitroom::*;

#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_controls;
#[cfg(test)]
mod tests_screen;
#[cfg(test)]
mod tests_video;
#[cfg(test)]
mod tests_waitroom;

pub(super) struct ActiveVideo {
    pub(super) state: VideoState,
    pub(super) io: Option<Arc<dyn VoipVideoIo>>,
    pub(super) lock: Arc<tokio::sync::Mutex<()>>,
    pub(super) prompt_seq: u64,
    pub(super) failures: Sender<VoipVideoError>,
}

impl ActiveVideo {
    pub(super) fn new(
        state: VideoState,
        io: Option<Box<dyn VoipVideoIo>>,
        failures: Sender<VoipVideoError>,
    ) -> Self {
        Self {
            state,
            io: io.map(Arc::from),
            lock: Arc::new(tokio::sync::Mutex::new(())),
            prompt_seq: 0,
            failures,
        }
    }

    pub(super) fn stop(&self) {
        if let Some(io) = &self.io {
            io.stop();
        }
    }
}

impl Drop for ActiveVideo {
    fn drop(&mut self) {
        self.stop();
    }
}

pub(super) struct ActiveCall {
    pub(super) state: ActiveCallState,
    pub(super) phase: CallPhaseMachine,
    pub(super) handle: CallHandle,
    pub(super) bridge: Box<dyn VoipAudioIo>,
    pub(super) video: ActiveVideo,
    pub(super) pump: Option<tokio::task::JoinHandle<()>>,
    pub(super) seq: u64,
    pub(super) started_at: i64,
    pub(super) direction: CallDirection,
    pub(super) local_video: LocalVideoState,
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
pub(super) enum PendingStartCancel {
    #[default]
    None,
    Armed {
        seq: u64,
        cancel: tokio::sync::oneshot::Sender<()>,
    },
}

#[derive(Default)]
pub(super) struct VoipInner {
    pub(super) slot: CallSlot,
    pub(super) pending_cancel: PendingStartCancel,
}

impl VoipInner {
    pub(super) fn arm_cancel(&mut self, seq: u64, cancel: tokio::sync::oneshot::Sender<()>) {
        self.pending_cancel = PendingStartCancel::Armed { seq, cancel };
    }

    pub(super) fn disarm_cancel(&mut self, seq: u64) {
        if matches!(
            &self.pending_cancel,
            PendingStartCancel::Armed { seq: armed, .. } if *armed == seq
        ) {
            self.pending_cancel = PendingStartCancel::None;
        }
    }

    pub(super) fn take_cancel(&mut self) -> PendingStartCancel {
        std::mem::take(&mut self.pending_cancel)
    }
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
    video: Arc<dyn VoipVideoOpener>,
    screen: Arc<dyn ScreenShareProvider>,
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
        Self::with_media(audio, unavailable_voip_video())
    }

    pub fn with_media(
        audio: Arc<dyn VoipAudioOpener>,
        video: Arc<dyn VoipVideoOpener>,
    ) -> Self {
        Self::with_media_and_screen(audio, video, unavailable_screen_share())
    }

    pub fn with_media_and_screen(
        audio: Arc<dyn VoipAudioOpener>,
        video: Arc<dyn VoipVideoOpener>,
        screen: Arc<dyn ScreenShareProvider>,
    ) -> Self {
        Self {
            inner: Arc::new(Mutex::new(VoipInner::default())),
            next_seq: Arc::new(AtomicU64::new(1)),
            audio,
            video,
            screen,
        }
    }

    pub fn start_voice_call(&self, core: &Arc<Core>, client: Option<Arc<Client>>, chat: ChatId) {
        self.start_outgoing_call(core, client, chat, OutgoingCallKind::Voice);
    }

    pub fn start_video_call(&self, core: &Arc<Core>, client: Option<Arc<Client>>, chat: ChatId) {
        self.start_outgoing_call(core, client, chat, OutgoingCallKind::Video);
    }

    fn start_outgoing_call(
        &self,
        core: &Arc<Core>,
        client: Option<Arc<Client>>,
        chat: ChatId,
        kind: OutgoingCallKind,
    ) {
        let Some((client, seq)) = self.reserve_start(core, &client) else {
            return;
        };
        let core = core.clone();
        let inner = self.inner.clone();
        let audio = self.audio.clone();
        let video = self.video.clone();
        tokio::spawn(async move {
            if let Err(message) =
                start_outgoing_call_task(&core, &client, &chat, &inner, seq, audio, video, kind)
                    .await
            {
                release_starting(&inner, seq);
                toast(&core, message, true);
            }
        });
    }

    pub fn accept_call(
        &self,
        core: &Arc<Core>,
        client: Option<Arc<Client>>,
        call_id: String,
        with_video: bool,
    ) {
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
        let video = self.video.clone();
        tokio::spawn(async move {
            if let Err(message) =
                accept_call_task(&core, &client, incoming, &inner, seq, audio, video, with_video)
                    .await
            {
                release_starting(&inner, seq);
                toast(&core, message, true);
            }
        });
    }

    pub fn hang_up(&self, core: &Arc<Core>) {
        let (active, cancel_start) = {
            let mut inner = lock_voip(&self.inner);
            let (next, effects) = step_call_slot(inner.slot.phase(), CallSlotEvent::HangUp);
            let active = apply_call_slot_transition(&mut inner.slot, next, &effects);
            let cancel_start = matches!(inner.slot.phase(), CallSlotState::Starting { .. })
                || matches!(next, CallSlotState::Idle) && active.is_none();
            let pending = if cancel_start {
                inner.take_cancel()
            } else {
                PendingStartCancel::None
            };
            (active, pending)
        };
        if let PendingStartCancel::Armed { cancel, .. } = cancel_start {
            let _ = cancel.send(());
        }
        let Some(active) = active else {
            return;
        };
        record_finished_call(core, &active, true);
        let ActiveCall {
            handle,
            bridge,
            video,
            pump,
            ..
        } = active;
        video.stop();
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
            video,
            pump,
            ..
        } = active;
        video.stop();
        if let Some(pump) = pump {
            pump.abort();
        }
        bridge.stop();
        core.emit(BackendEvent::ActiveCallUpdated(None));
        let _ = handle.terminate().await;
    }

    pub fn set_call_muted(&self, core: &Arc<Core>, muted: bool) {
        let Some((seq, handle, lock)) = ({
            let guard = lock_voip(&self.inner);
            match &guard.slot {
                CallSlot::Active(active) => {
                    Some((active.seq, active.handle.clone(), active.video.lock.clone()))
                }
                _ => None,
            }
        }) else {
            return;
        };
        let core = core.clone();
        let inner = self.inner.clone();
        tokio::spawn(async move {
            let _action = lock.lock().await;
            if handle.set_muted(muted).await.is_err() {
                toast(&core, "Couldn't update the microphone", true);
                return;
            }
            let state = {
                let mut guard = lock_voip(&inner);
                match &mut guard.slot {
                    CallSlot::Active(active) if active.seq == seq => {
                        let had_state = active.state.muted == muted;
                        active.bridge.set_mic_muted(muted);
                        active.state.muted = muted;
                        let participant_changed = apply_local_mute(&core, &mut active.state, muted);
                        if had_state && !participant_changed {
                            None
                        } else {
                            Some(active.state.clone())
                        }
                    }
                    _ => None,
                }
            };
            if let Some(state) = state {
                core.emit(BackendEvent::ActiveCallUpdated(Some(state)));
            }
        });
    }

    pub fn set_call_hand_raised(&self, core: &Arc<Core>, raised: bool) {
        let Some((seq, handle, lock)) = ({
            let guard = lock_voip(&self.inner);
            match &guard.slot {
                CallSlot::Active(active) if active.state.is_group => {
                    Some((active.seq, active.handle.clone(), active.video.lock.clone()))
                }
                _ => None,
            }
        }) else {
            return;
        };
        let core = core.clone();
        let inner = self.inner.clone();
        tokio::spawn(async move {
            let _action = lock.lock().await;
            if handle.set_hand_raised(raised).await.is_err() {
                toast(
                    &core,
                    if raised {
                        "Couldn't raise your hand"
                    } else {
                        "Couldn't lower your hand"
                    },
                    true,
                );
                return;
            }
            let state = update_active_state(&inner, seq, |state| {
                apply_local_hand(&core, state, raised)
            });
            if let Some(state) = state {
                core.emit(BackendEvent::ActiveCallUpdated(Some(state)));
            }
        });
    }

    pub fn send_call_reaction(&self, core: &Arc<Core>, emoji: String) {
        let handle = {
            let guard = lock_voip(&self.inner);
            match &guard.slot {
                CallSlot::Active(active) if active.state.is_group => Some(active.handle.clone()),
                _ => None,
            }
        };
        let Some(handle) = handle else {
            return;
        };
        if handle.send_reaction(emoji).is_err() {
            toast(core, "Couldn't send the reaction", true);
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

    pub fn preview_call_link(
        &self,
        core: &Arc<Core>,
        client: Option<Arc<Client>>,
        url_or_token: String,
    ) {
        let Some(token) = parse_call_link_token(&url_or_token) else {
            toast(core, "Enter a valid WhatsApp call link", true);
            return;
        };
        let is_video = is_video_call_link(&url_or_token);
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
            match client.voip().preview_call_link(&token, media).await {
                Ok(preview) => {
                    let creator = UserId::new(
                        core.canonical(&preview.creator, preview.creator_pn.as_ref()),
                    );
                    let creator_name = participant_name(&core, &creator);
                    core.emit(BackendEvent::CallLinkPreviewFinished {
                        preview: Some(CallLinkPreviewInfo {
                            is_video: preview.media == CallLinkMedia::Video,
                            creator,
                            creator_name,
                            approval_required: preview.waiting_room_enabled,
                            is_admin: preview.is_admin,
                        }),
                    });
                }
                Err(error) => {
                    tracing::warn!(%error, "could not preview call link");
                    core.emit(BackendEvent::CallLinkPreviewFinished { preview: None });
                    toast(
                        &core,
                        "Couldn't load this call link. Check the link and try again.",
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
        waiting_room: bool,
    ) {
        let Some(token) = parse_call_link_token(&url_or_token) else {
            toast(core, "Enter a valid WhatsApp call link", true);
            return;
        };
        let is_video = is_video_call_link(&url_or_token);
        let Some((client, seq)) = self.reserve_start(core, &client) else {
            return;
        };
        let core = core.clone();
        let inner = self.inner.clone();
        let audio = self.audio.clone();
        let video = self.video.clone();
        let media_path = if is_video { "video" } else { "voice" };
        let link_url = format!("https://call.whatsapp.com/{media_path}/{token}");
        if waiting_room {
            core.emit(BackendEvent::ActiveCallUpdated(Some(ActiveCallState {
                call_id: "pending-call-link".into(),
                peer_chat: None,
                title: "Call link".into(),
                is_group: true,
                is_video,
                phase: CallPhaseUi::WaitingRoom,
                connected_at: None,
                muted: false,
                speaker_muted: false,
                participants: Vec::new(),
                hand_raised: false,
                waiting_room: None,
                call_link_url: Some(link_url.clone()),
                video: CallVideoState::Off,
                video_prompt: 0,
                local_video_state: CallLocalVideoState::Off,
                remote_screen_share: None,
            })));
        }
        let (cancel_tx, cancel_rx) = tokio::sync::oneshot::channel();
        {
            let mut inner_guard = lock_voip(&self.inner);
            inner_guard.arm_cancel(seq, cancel_tx);
        }
        tokio::spawn(async move {
            let outcome = tokio::select! {
                _ = cancel_rx => None,
                result = join_call_link_task(
                    &core,
                    &client,
                    token,
                    link_url,
                    &inner,
                    seq,
                    audio,
                    video,
                    is_video,
                    waiting_room,
                ) => Some(result),
            };
            {
                let mut guard = lock_voip(&inner);
                guard.disarm_cancel(seq);
            }
            match outcome {
                Some(Ok(())) => {}
                Some(Err(message)) => {
                    release_starting(&inner, seq);
                    if waiting_room {
                        core.emit(BackendEvent::ActiveCallUpdated(None));
                    }
                    toast(&core, message, true);
                }
                None => {
                    release_starting(&inner, seq);
                    core.emit(BackendEvent::ActiveCallUpdated(None));
                    toast(&core, "Left the waiting room", false);
                }
            }
        });
    }

    pub fn set_call_approval_required(&self, core: &Arc<Core>, enabled: bool) {
        let Some((seq, handle, lock)) = ({
            let guard = lock_voip(&self.inner);
            match &guard.slot {
                CallSlot::Active(active)
                    if active
                        .state
                        .waiting_room
                        .as_ref()
                        .is_some_and(|room| room.is_admin) =>
                {
                    Some((active.seq, active.handle.clone(), active.video.lock.clone()))
                }
                _ => None,
            }
        }) else {
            return;
        };
        let core = core.clone();
        let inner = self.inner.clone();
        tokio::spawn(async move {
            let _action = lock.lock().await;
            if handle.set_approval_required(enabled).await.is_err() {
                toast(&core, "Couldn't update approval for this call", true);
                return;
            }
            let state = update_active_state(&inner, seq, |state| {
                set_approval_required_state(state, enabled)
            });
            if let Some(state) = state {
                core.emit(BackendEvent::ActiveCallUpdated(Some(state)));
            }
        });
    }

    pub fn admit_waiting_user(&self, core: &Arc<Core>, user: UserId) {
        self.waiting_user_action(core, user, true);
    }

    pub fn deny_waiting_user(&self, core: &Arc<Core>, user: UserId) {
        self.waiting_user_action(core, user, false);
    }

    fn waiting_user_action(&self, core: &Arc<Core>, user: UserId, admit: bool) {
        let Some((seq, handle, lock, target)) = ({
            let guard = lock_voip(&self.inner);
            match &guard.slot {
                CallSlot::Active(active)
                    if active
                        .state
                        .waiting_room
                        .as_ref()
                        .is_some_and(|room| room.is_admin) =>
                {
                    waiting_room_jid(core, &active.handle, &user)
                        .map(|jid| (active.seq, active.handle.clone(), active.video.lock.clone(), jid))
                }
                _ => None,
            }
        }) else {
            toast(core, "That person is no longer waiting", true);
            return;
        };
        let core = core.clone();
        let inner = self.inner.clone();
        tokio::spawn(async move {
            let _action = lock.lock().await;
            let result = if admit {
                handle.admit_waiting_user(&target).await
            } else {
                handle.deny_waiting_user(&target).await
            };
            if result.is_err() {
                toast(
                    &core,
                    if admit {
                        "Couldn't admit that person"
                    } else {
                        "Couldn't deny that person"
                    },
                    true,
                );
                return;
            }
            let state = update_active_state(&inner, seq, |state| {
                remove_waiting_user(&core, state, &user)
            });
            if let Some(state) = state {
                core.emit(BackendEvent::ActiveCallUpdated(Some(state)));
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
