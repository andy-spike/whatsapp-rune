use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use whatsapp_rust::Client;
use whatsapp_rust::types::call::{CallAction, IncomingCall};
use whatsapp_rust::voip::{
    CallEvent, CallEvents, CallHandle, CallLinkMedia, GroupCallUpdate,
};
use whatsapp_rust::voip_control::MediaCloseReason;
use whatsapp_rust::wacore::voip_control::CallPhase;

use super::core::{Core, jid_of, now};
use super::jid;
use crate::bridge::BackendEvent;
use crate::domain::{
    ActiveCallParticipant, ActiveCallState, CallPhaseUi, ChatId, ChatKind, UserId,
    parse_call_link_token,
};
use crate::media::VoipAudioBridge;

struct ActiveCall {
    state: ActiveCallState,
    handle: CallHandle,
    bridge: VoipAudioBridge,
    pump: Option<tokio::task::JoinHandle<()>>,
    seq: u64,
}

#[derive(Default)]
struct VoipInner {
    active: Option<ActiveCall>,
    starting: bool,
}

pub struct VoipManager {
    inner: Arc<Mutex<VoipInner>>,
    next_seq: Arc<AtomicU64>,
}

impl Default for VoipManager {
    fn default() -> Self {
        Self::new()
    }
}

impl VoipManager {
    pub fn new() -> Self {
        Self {
            inner: Arc::new(Mutex::new(VoipInner::default())),
            next_seq: Arc::new(AtomicU64::new(1)),
        }
    }

    pub fn start_voice_call(&self, core: &Arc<Core>, client: Option<Arc<Client>>, chat: ChatId) {
        let Some(client) = self.reserve_start(core, &client) else {
            return;
        };
        let core = core.clone();
        let inner = self.inner.clone();
        let seq = self.next_seq.fetch_add(1, Ordering::Relaxed);
        tokio::spawn(async move {
            if let Err(message) = start_voice_call_task(&core, &client, &chat, &inner, seq).await {
                release_starting(&inner);
                toast(&core, message, true);
            }
        });
    }

    pub fn accept_call(
        &self,
        core: &Arc<Core>,
        client: Option<Arc<Client>>,
        call_id: String,
    ) {
        let Some(client) = self.reserve_start(core, &client) else {
            return;
        };
        let Some(incoming) = core.take_voip_incoming_call(&call_id) else {
            release_starting(&self.inner);
            toast(core, "That call is no longer available", true);
            return;
        };
        let core = core.clone();
        let inner = self.inner.clone();
        let seq = self.next_seq.fetch_add(1, Ordering::Relaxed);
        tokio::spawn(async move {
            if let Err(message) =
                accept_call_task(&core, &client, incoming, &inner, seq).await
            {
                release_starting(&inner);
                toast(&core, message, true);
            }
        });
    }

    pub fn hang_up(&self, core: &Arc<Core>) {
        let active = {
            let mut inner = lock_voip(&self.inner);
            inner.active.take()
        };
        let Some(active) = active else {
            return;
        };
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
            inner.starting = false;
            inner.active.take()
        };
        let Some(active) = active else {
            return;
        };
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
            let Some(active) = inner.active.as_mut() else {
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
            let Some(active) = inner.active.as_mut() else {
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

    pub fn create_call_link(
        &self,
        core: &Arc<Core>,
        client: Option<Arc<Client>>,
        is_video: bool,
    ) {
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
                    toast(&core, format!("Couldn't create call link: {error}"), true);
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
        let Some(client) = self.reserve_start(core, &client) else {
            return;
        };
        let core = core.clone();
        let inner = self.inner.clone();
        let seq = self.next_seq.fetch_add(1, Ordering::Relaxed);
        let link_url = format!("https://call.whatsapp.com/voice/{token}");
        tokio::spawn(async move {
            if let Err(message) =
                join_call_link_task(&core, &client, token, link_url, &inner, seq).await
            {
                release_starting(&inner);
                toast(&core, message, true);
            }
        });
    }

    fn reserve_start(&self, core: &Core, client: &Option<Arc<Client>>) -> Option<Arc<Client>> {
        let online = client
            .as_ref()
            .filter(|client| client.is_socket_connected())
            .cloned();
        let mut inner = lock_voip(&self.inner);
        if let Err(message) = call_guard(inner.active.is_some(), inner.starting, online.is_some()) {
            drop(inner);
            toast(core, message, true);
            return None;
        }
        inner.starting = true;
        online
    }
}

fn lock_voip(inner: &Mutex<VoipInner>) -> MutexGuard<'_, VoipInner> {
    inner.lock().unwrap_or_else(PoisonError::into_inner)
}

fn call_guard(has_active: bool, is_starting: bool, online: bool) -> Result<(), &'static str> {
    if !online {
        return Err("Connect to WhatsApp before starting a call");
    }
    if has_active || is_starting {
        return Err("You're already in a call");
    }
    Ok(())
}

fn online_client(core: &Core, client: &Option<Arc<Client>>) -> Option<Arc<Client>> {
    match client
        .as_ref()
        .filter(|client| client.is_socket_connected())
        .cloned()
    {
        Some(client) => Some(client),
        None => {
            toast(core, "Connect to WhatsApp before starting a call", true);
            None
        }
    }
}

fn toast(core: &Core, message: impl Into<String>, is_error: bool) {
    core.emit(BackendEvent::Toast {
        message: message.into(),
        is_error,
    });
}

fn release_starting(inner: &Arc<Mutex<VoipInner>>) {
    lock_voip(inner).starting = false;
}

fn is_video_call_link(input: &str) -> bool {
    input
        .trim()
        .starts_with("https://call.whatsapp.com/video/")
}

fn chat_title_opt(core: &Core, chat: &ChatId) -> Option<String> {
    core.get_chat(chat)
        .map(|summary| summary.title)
        .filter(|title| !title.trim().is_empty())
}

fn chat_title(core: &Core, chat: &ChatId) -> String {
    chat_title_opt(core, chat).unwrap_or_else(|| jid::fallback_name(chat.as_str()))
}

fn participant_name(core: &Core, user_id: &UserId) -> String {
    let id = user_id.as_str();
    if core.own().is(id) {
        return "You".to_owned();
    }
    core.contact(id)
        .map(|contact| contact.display_name())
        .filter(|name| !name.trim().is_empty())
        .unwrap_or_else(|| core.name_of(id))
}

fn map_participants(core: &Core, update: &GroupCallUpdate) -> Vec<ActiveCallParticipant> {
    update
        .participants
        .iter()
        .map(|participant| {
            let user_id = UserId::new(core.canonical(&participant.jid, participant.pn.as_ref()));
            let name = participant_name(core, &user_id);
            ActiveCallParticipant {
                user_id,
                name,
                muted: false,
                connected: participant.is_connected(),
            }
        })
        .collect()
}

fn snapshot_meta(core: &Core, handle: &CallHandle) -> (Option<ChatId>, Option<String>, Vec<ActiveCallParticipant>) {
    let Some(snapshot) = handle
        .group_state()
        .and_then(|state| state.snapshot().cloned())
    else {
        return (None, None, Vec::new());
    };
    let chat = snapshot
        .group_jid
        .as_ref()
        .map(|jid| ChatId::new(core.canonical(jid, None)));
    let title = chat.as_ref().and_then(|chat| chat_title_opt(core, chat));
    let participants = map_participants(core, &snapshot);
    (chat, title, participants)
}

fn map_call_phase(phase: CallPhase) -> CallPhaseUi {
    match phase {
        CallPhase::Idle | CallPhase::Calling => CallPhaseUi::Dialing,
        CallPhase::Ringing => CallPhaseUi::Ringing,
        CallPhase::WaitingRoom | CallPhase::Connecting => CallPhaseUi::Connecting,
        CallPhase::Active => CallPhaseUi::Connected,
        CallPhase::Ended => CallPhaseUi::Ended,
        _ => CallPhaseUi::Dialing,
    }
}

fn close_reason_toast(reason: &MediaCloseReason) -> String {
    match reason {
        MediaCloseReason::Local => "Call ended".to_owned(),
        MediaCloseReason::RelayDisconnected => "Call ended: connection lost".to_owned(),
        MediaCloseReason::SendFailed(error) | MediaCloseReason::SetupFailed(error) => {
            format!("Call ended: {error}")
        }
        _ => "Call ended".to_owned(),
    }
}

fn incoming_metadata(
    core: &Core,
    incoming: &IncomingCall,
) -> (String, bool, bool, Option<ChatId>, String) {
    let (call_id, is_video, group_jid, caller_pn) = match &incoming.action {
        CallAction::Offer {
            call_id,
            is_video,
            group_jid,
            caller_pn,
            ..
        } => (
            call_id.clone(),
            *is_video,
            group_jid.clone(),
            caller_pn.clone(),
        ),
        _ => (
            incoming.action.call_id().to_owned(),
            false,
            None,
            None,
        ),
    };
    let group_jid = group_jid.or_else(|| {
        incoming
            .group
            .as_ref()
            .and_then(|group| group.group_jid.clone())
    });
    let is_group = incoming.group.is_some() || group_jid.is_some();
    let peer_chat = if let Some(group) = group_jid.as_ref() {
        Some(ChatId::new(core.canonical(group, None)))
    } else {
        Some(ChatId::new(
            core.canonical(&incoming.from, caller_pn.as_ref()),
        ))
    };
    let title = if is_group {
        peer_chat
            .as_ref()
            .and_then(|chat| chat_title_opt(core, chat))
            .unwrap_or_else(|| "Group call".to_owned())
    } else {
        incoming
            .notify
            .as_deref()
            .map(str::trim)
            .filter(|name| !name.is_empty())
            .map(str::to_owned)
            .unwrap_or_else(|| {
                peer_chat
                    .as_ref()
                    .map(|chat| core.name_of(chat.as_str()))
                    .unwrap_or_else(|| "Unknown".to_owned())
            })
    };
    (call_id, is_video, is_group, peer_chat, title)
}

async fn start_voice_call_task(
    core: &Arc<Core>,
    client: &Arc<Client>,
    chat: &ChatId,
    inner: &Arc<Mutex<VoipInner>>,
    seq: u64,
) -> Result<(), String> {
    let jid = jid_of(chat.as_str())?;
    let is_group = jid::kind_of(chat.as_str()) == ChatKind::Group;
    let title = chat_title(core, chat);
    let bridge = VoipAudioBridge::open()
        .map_err(|error| format!("Couldn't start call audio: {error}"))?;
    let source = bridge.source();
    let sink = bridge.sink();
    let started = if is_group {
        client
            .voip()
            .group_call_by_id(&jid)
            .audio_opus(source, sink)
            .start()
            .await
    } else {
        client
            .voip()
            .call(&jid)
            .audio_opus(source, sink)
            .start()
            .await
    };
    match started {
        Ok(handle) => {
            let (_, snapshot_title, participants) = snapshot_meta(core, &handle);
            let state = ActiveCallState {
                call_id: handle.call_id().to_owned(),
                peer_chat: Some(chat.clone()),
                title: snapshot_title.unwrap_or(title),
                is_group,
                is_video: false,
                phase: CallPhaseUi::Dialing,
                connected_at: None,
                muted: false,
                speaker_muted: false,
                participants,
                call_link_url: None,
            };
            install_active(core, inner, seq, state, handle, bridge);
            Ok(())
        }
        Err(error) => {
            bridge.stop();
            Err(format!("Couldn't start call: {error}"))
        }
    }
}

async fn accept_call_task(
    core: &Arc<Core>,
    client: &Arc<Client>,
    incoming: IncomingCall,
    inner: &Arc<Mutex<VoipInner>>,
    seq: u64,
) -> Result<(), String> {
    let (call_id, is_video, is_group, peer_chat, title) = incoming_metadata(core, &incoming);
    if call_id.is_empty() {
        return Err("That call is no longer available".to_owned());
    }
    let bridge = VoipAudioBridge::open()
        .map_err(|error| format!("Couldn't start call audio: {error}"))?;
    let source = bridge.source();
    let sink = bridge.sink();
    let started = {
        let voip = client.voip();
        voip.accept(&incoming)
            .audio_opus(source, sink)
            .start()
            .await
    };
    match started {
        Ok(handle) => {
            let (_, snapshot_title, participants) = snapshot_meta(core, &handle);
            let state = ActiveCallState {
                call_id: if handle.call_id().is_empty() {
                    call_id
                } else {
                    handle.call_id().to_owned()
                },
                peer_chat,
                title: snapshot_title.unwrap_or(title),
                is_group,
                is_video,
                phase: CallPhaseUi::Connecting,
                connected_at: None,
                muted: false,
                speaker_muted: false,
                participants,
                call_link_url: None,
            };
            install_active(core, inner, seq, state, handle, bridge);
            Ok(())
        }
        Err(error) => {
            bridge.stop();
            Err(format!("Couldn't answer call: {error}"))
        }
    }
}

async fn join_call_link_task(
    core: &Arc<Core>,
    client: &Arc<Client>,
    token: String,
    link_url: String,
    inner: &Arc<Mutex<VoipInner>>,
    seq: u64,
) -> Result<(), String> {
    let bridge = VoipAudioBridge::open()
        .map_err(|error| format!("Couldn't start call audio: {error}"))?;
    let source = bridge.source();
    let sink = bridge.sink();
    let started = client
        .voip()
        .call_link(&token, CallLinkMedia::Audio)
        .audio_opus(source, sink)
        .start()
        .await;
    match started {
        Ok(handle) => {
            let (snapshot_chat, snapshot_title, participants) = snapshot_meta(core, &handle);
            let state = ActiveCallState {
                call_id: handle.call_id().to_owned(),
                peer_chat: snapshot_chat,
                title: snapshot_title.unwrap_or_else(|| "Call link".to_owned()),
                is_group: true,
                is_video: false,
                phase: CallPhaseUi::Connecting,
                connected_at: None,
                muted: false,
                speaker_muted: false,
                participants,
                call_link_url: Some(link_url),
            };
            install_active(core, inner, seq, state, handle, bridge);
            Ok(())
        }
        Err(error) => {
            bridge.stop();
            Err(format!("Couldn't join call link: {error}"))
        }
    }
}

fn install_active(
    core: &Arc<Core>,
    inner: &Arc<Mutex<VoipInner>>,
    seq: u64,
    state: ActiveCallState,
    handle: CallHandle,
    bridge: VoipAudioBridge,
) {
    let events = handle.take_events();
    let pump_handle = handle.clone();
    {
        let mut inner_guard = lock_voip(inner);
        inner_guard.starting = false;
        inner_guard.active = Some(ActiveCall {
            state: state.clone(),
            handle,
            bridge,
            pump: None,
            seq,
        });
    }
    core.emit(BackendEvent::ActiveCallUpdated(Some(state)));
    let pump = tokio::spawn(run_call_pump(
        events,
        pump_handle,
        seq,
        inner.clone(),
        core.clone(),
    ));
    let mut inner_guard = lock_voip(inner);
    match inner_guard
        .active
        .as_mut()
        .filter(|active| active.seq == seq)
    {
        Some(active) => active.pump = Some(pump),
        None => pump.abort(),
    }
}

fn update_active_state(
    inner: &Arc<Mutex<VoipInner>>,
    seq: u64,
    change: impl FnOnce(&mut ActiveCallState) -> bool,
) -> Option<ActiveCallState> {
    let mut inner = lock_voip(inner);
    let active = inner
        .active
        .as_mut()
        .filter(|active| active.seq == seq)?;
    change(&mut active.state).then(|| active.state.clone())
}

fn sync_call_phase(
    handle: &CallHandle,
    seq: u64,
    inner: &Arc<Mutex<VoipInner>>,
    core: &Arc<Core>,
) {
    let phase = handle.phase();
    let state = update_active_state(inner, seq, |state| {
        let mut changed = false;
        if let Some(phase) = phase {
            let mut next = map_call_phase(phase);
            if state.phase == CallPhaseUi::Connected && next == CallPhaseUi::Connecting {
                next = CallPhaseUi::Reconnecting;
            }
            if state.phase != next {
                state.phase = next;
                changed = true;
            }
            if next == CallPhaseUi::Connected && state.connected_at.is_none() {
                state.connected_at = Some(now());
                changed = true;
            }
        }
        changed
    });
    if let Some(state) = state {
        core.emit(BackendEvent::ActiveCallUpdated(Some(state)));
    }
}

fn apply_call_event(
    core: &Arc<Core>,
    inner: &Arc<Mutex<VoipInner>>,
    seq: u64,
    event: CallEvent,
) {
    match event {
        CallEvent::MediaConnected => {
            let state = update_active_state(inner, seq, |state| {
                let mut changed = false;
                if state.phase != CallPhaseUi::Connected {
                    state.phase = CallPhaseUi::Connected;
                    changed = true;
                }
                if state.connected_at.is_none() {
                    state.connected_at = Some(now());
                    changed = true;
                }
                changed
            });
            if let Some(state) = state {
                core.emit(BackendEvent::ActiveCallUpdated(Some(state)));
            }
        }
        CallEvent::GroupUpdated(update) => {
            let participants = map_participants(core, &update);
            let state = update_active_state(inner, seq, move |state| {
                if state.participants == participants {
                    false
                } else {
                    state.participants = participants;
                    true
                }
            });
            if let Some(state) = state {
                core.emit(BackendEvent::ActiveCallUpdated(Some(state)));
            }
        }
        _ => {}
    }
}

fn finish_call(
    inner: &Arc<Mutex<VoipInner>>,
    core: &Arc<Core>,
    seq: u64,
    toast_message: Option<String>,
) {
    let active = {
        let mut guard = lock_voip(inner);
        if guard
            .active
            .as_ref()
            .is_some_and(|active| active.seq == seq)
        {
            guard.active.take()
        } else {
            None
        }
    };
    let Some(active) = active else {
        return;
    };
    let ActiveCall { bridge, .. } = active;
    bridge.stop();
    core.emit(BackendEvent::ActiveCallUpdated(None));
    if let Some(message) = toast_message {
        toast(core, message, false);
    }
}

async fn run_call_pump(
    mut events: Option<CallEvents>,
    handle: CallHandle,
    seq: u64,
    inner: Arc<Mutex<VoipInner>>,
    core: Arc<Core>,
) {
    sync_call_phase(&handle, seq, &inner, &core);
    let mut ticker = tokio::time::interval(Duration::from_millis(250));
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    ticker.tick().await;
    let mut ended = false;
    let mut end_toast = "Call ended".to_owned();
    loop {
        let next_event = async {
            match events.as_mut() {
                Some(events) => match events.recv().await {
                    Ok(event) => Some(Ok(event)),
                    Err(_) => Some(Err(())),
                },
                None => std::future::pending().await,
            }
        };
        tokio::select! {
            _ = handle.wait_ended() => {
                ended = true;
                break;
            }
            received = next_event => {
                match received {
                    Some(Ok(CallEvent::Closed(reason))) => {
                        end_toast = close_reason_toast(&reason);
                        ended = true;
                        break;
                    }
                    Some(Ok(event)) => apply_call_event(&core, &inner, seq, event),
                    Some(Err(())) => break,
                    None => {}
                }
            }
            _ = ticker.tick() => {
                sync_call_phase(&handle, seq, &inner, &core);
            }
        }
    }
    finish_call(&inner, &core, seq, Some(end_toast));
    if !ended {
        let _ = handle.terminate().await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn call_guard_requires_online_and_single_active_call() {
        assert_eq!(
            call_guard(false, false, false),
            Err("Connect to WhatsApp before starting a call")
        );
        assert_eq!(
            call_guard(false, false, true),
            Ok(())
        );
        assert_eq!(
            call_guard(true, false, true),
            Err("You're already in a call")
        );
        assert_eq!(
            call_guard(false, true, true),
            Err("You're already in a call")
        );
    }

    #[test]
    fn call_link_and_phase_helpers_map_expected_values() {
        assert!(is_video_call_link("  https://call.whatsapp.com/video/token  "));
        assert!(!is_video_call_link("https://call.whatsapp.com/voice/token"));
        assert!(!is_video_call_link("rawtoken"));
        assert_eq!(map_call_phase(CallPhase::Calling), CallPhaseUi::Dialing);
        assert_eq!(map_call_phase(CallPhase::Ringing), CallPhaseUi::Ringing);
        assert_eq!(map_call_phase(CallPhase::WaitingRoom), CallPhaseUi::Connecting);
        assert_eq!(map_call_phase(CallPhase::Active), CallPhaseUi::Connected);
        assert_eq!(map_call_phase(CallPhase::Ended), CallPhaseUi::Ended);
        assert_eq!(
            close_reason_toast(&MediaCloseReason::RelayDisconnected),
            "Call ended: connection lost"
        );
        assert_eq!(
            close_reason_toast(&MediaCloseReason::SetupFailed("relay".into())),
            "Call ended: relay"
        );
        assert_eq!(close_reason_toast(&MediaCloseReason::Local), "Call ended");
    }
}
