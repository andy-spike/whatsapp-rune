use super::*;
use crate::whatsapp::test_support::*;
use whatsapp_rust::wacore::voip_control::CallPhase;

#[test]
fn call_guard_requires_online_and_single_active_call() {
    assert_eq!(
        call_guard(false, false, false),
        Err("Connect to WhatsApp before starting a call")
    );
    assert_eq!(call_guard(false, false, true), Ok(()));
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
    assert!(is_video_call_link(
        "  https://call.whatsapp.com/video/token  "
    ));
    assert!(!is_video_call_link("https://call.whatsapp.com/voice/token"));
    assert!(!is_video_call_link("rawtoken"));
    assert_eq!(map_call_phase(CallPhase::Calling), CallPhaseUi::Dialing);
    assert_eq!(map_call_phase(CallPhase::Ringing), CallPhaseUi::Ringing);
    assert_eq!(
        map_call_phase(CallPhase::WaitingRoom),
        CallPhaseUi::WaitingRoom
    );
    assert_eq!(map_call_phase(CallPhase::Active), CallPhaseUi::Connected);
    assert_eq!(map_call_phase(CallPhase::Ended), CallPhaseUi::Ended);
    assert_eq!(
        close_reason_toast(&MediaCloseReason::RelayDisconnected),
        "Call ended: connection lost"
    );
    assert_eq!(
        close_reason_toast(&MediaCloseReason::SetupFailed("relay".into())),
        "Call ended: couldn't connect the call"
    );
    assert_eq!(close_reason_toast(&MediaCloseReason::Local), "Call ended");
}

#[test]
fn call_slot_transition_reserves_installs_and_finishes_only_matching_call() {
    let (state, effects) = step_call_slot(
        CallSlotState::Idle,
        CallSlotEvent::Reserve {
            online: true,
            seq: 4,
        },
    );
    assert_eq!(state, CallSlotState::Starting { seq: 4 });
    assert_eq!(effects, vec![CallSlotEffect::Started]);
    let (state, effects) = step_call_slot(
        CallSlotState::Starting { seq: 4 },
        CallSlotEvent::Reserve {
            online: true,
            seq: 5,
        },
    );
    assert_eq!(state, CallSlotState::Starting { seq: 4 });
    assert_eq!(
        effects,
        vec![CallSlotEffect::Reject("You're already in a call")]
    );
    let (state, effects) = step_call_slot(
        CallSlotState::Idle,
        CallSlotEvent::Reserve {
            online: false,
            seq: 4,
        },
    );
    assert_eq!(state, CallSlotState::Idle);
    assert_eq!(
        effects,
        vec![CallSlotEffect::Reject(
            "Connect to WhatsApp before starting a call"
        )]
    );
    let (state, effects) = step_call_slot(
        CallSlotState::Starting { seq: 4 },
        CallSlotEvent::Install { seq: 4 },
    );
    assert_eq!(state, CallSlotState::Active { seq: 4 });
    assert_eq!(effects, vec![CallSlotEffect::Installed]);
    let (state, effects) = step_call_slot(
        CallSlotState::Active { seq: 4 },
        CallSlotEvent::Finish { seq: 3 },
    );
    assert_eq!(state, CallSlotState::Active { seq: 4 });
    assert!(effects.is_empty());
    let (state, effects) = step_call_slot(CallSlotState::Active { seq: 4 }, CallSlotEvent::HangUp);
    assert_eq!(state, CallSlotState::Idle);
    assert_eq!(effects, vec![CallSlotEffect::StopActive]);
}

#[test]
fn call_slot_shutdown_stops_active_and_releases_starting() {
    let (state, effects) =
        step_call_slot(CallSlotState::Active { seq: 3 }, CallSlotEvent::Shutdown);
    assert_eq!(state, CallSlotState::Idle);
    assert_eq!(effects, vec![CallSlotEffect::StopActive]);
    let (state, effects) =
        step_call_slot(CallSlotState::Starting { seq: 3 }, CallSlotEvent::Shutdown);
    assert_eq!(state, CallSlotState::Idle);
    assert!(effects.is_empty());
}

#[test]
fn call_phase_transition_preserves_reconnecting_and_connected_clock() {
    let machine = CallPhaseMachine::new(CallPhaseUi::Dialing, None);
    let (machine, effects) = step_call_phase(
        machine,
        CallPhaseEvent::Remote(Some(CallPhase::Active)),
        100,
    );
    assert_eq!(machine.phase, CallUiPhase::Connected);
    assert_eq!(machine.connected_at(), Some(100));
    assert_eq!(effects, vec![CallPhaseEffect::Publish]);
    let (machine, effects) = step_call_phase(
        machine,
        CallPhaseEvent::Remote(Some(CallPhase::Connecting)),
        120,
    );
    assert_eq!(machine.phase, CallUiPhase::Reconnecting);
    assert_eq!(machine.connected_at(), Some(100));
    assert_eq!(effects, vec![CallPhaseEffect::Publish]);
    let (machine, effects) = step_call_phase(
        machine,
        CallPhaseEvent::Remote(Some(CallPhase::Connecting)),
        130,
    );
    assert_eq!(machine.phase, CallUiPhase::Connecting);
    assert_eq!(machine.connected_at(), Some(100));
    assert_eq!(effects, vec![CallPhaseEffect::Publish]);
    let (machine, effects) = step_call_phase(machine, CallPhaseEvent::MediaConnected, 140);
    assert_eq!(machine.phase, CallUiPhase::Connected);
    assert_eq!(machine.connected_at(), Some(100));
    assert_eq!(effects, vec![CallPhaseEffect::Publish]);
    let (machine, effects) = step_call_phase(machine, CallPhaseEvent::MediaConnected, 150);
    assert_eq!(machine.phase, CallUiPhase::Connected);
    assert_eq!(machine.connected_at(), Some(100));
    assert!(effects.is_empty());
}

#[test]
fn voip_manager_emits_offline_toasts_and_ignores_controls_without_active_call() {
    let rig = Rig::new();
    rig.events();
    let manager = crate::whatsapp::voip::VoipManager::new();
    manager.start_voice_call(&rig.core, None, ChatId::new(ANA));
    let events = rig.events();
    assert!(events.iter().any(|event| matches!(
        event,
        BackendEvent::Toast { message, is_error: true }
            if message == "Connect to WhatsApp before starting a call"
    )));
    assert!(
        !events
            .iter()
            .any(|event| matches!(event, BackendEvent::ActiveCallUpdated(_)))
    );

    manager.create_call_link(&rig.core, None, false);
    let events = rig.events();
    assert!(events.iter().any(|event| matches!(
        event,
        BackendEvent::Toast { message, is_error: true }
            if message == "Connect to WhatsApp before starting a call"
    )));

    manager.join_call_link(
        &rig.core,
        None,
        "https://call.whatsapp.com/voice/Token123".into(),
        false,
    );
    let events = rig.events();
    assert!(events.iter().any(|event| matches!(
        event,
        BackendEvent::Toast { message, is_error: true }
            if message == "Connect to WhatsApp before starting a call"
    )));

    manager.join_call_link(&rig.core, None, "not a valid link".into(), false);
    let events = rig.events();
    assert!(events.iter().any(|event| matches!(
        event,
        BackendEvent::Toast { message, is_error: true }
            if message == "Enter a valid WhatsApp call link"
    )));

    manager.set_call_muted(&rig.core, true);
    manager.set_call_speaker_muted(&rig.core, true);
    manager.hang_up(&rig.core);
    assert!(rig.events().is_empty());
}

#[test]
fn call_slot_rejects_mismatched_install_and_release_seqs() {
    for state in [
        CallSlotState::Idle,
        CallSlotState::Starting { seq: 2 },
        CallSlotState::Active { seq: 2 },
    ] {
        let (next, effects) = step_call_slot(state, CallSlotEvent::Install { seq: 1 });
        assert_eq!(next, state);
        assert!(effects.is_empty());
        let (next, effects) = step_call_slot(state, CallSlotEvent::Release { seq: 1 });
        assert_eq!(next, state);
        assert!(effects.is_empty());
    }
    let (next, effects) = step_call_slot(
        CallSlotState::Starting { seq: 2 },
        CallSlotEvent::Release { seq: 2 },
    );
    assert_eq!(next, CallSlotState::Idle);
    assert_eq!(effects, vec![CallSlotEffect::Released]);
    let (next, effects) = step_call_slot(
        CallSlotState::Starting { seq: 2 },
        CallSlotEvent::HangUp,
    );
    assert_eq!(next, CallSlotState::Idle);
    assert!(effects.is_empty());
}

#[tokio::test]
async fn hang_up_in_starting_transitions_to_idle_and_cancels_setup() {
    let rig = Rig::new();
    let manager = VoipManager::new();
    let (cancel_tx, cancel_rx) = tokio::sync::oneshot::channel();
    {
        let mut inner = lock_voip(&manager.inner);
        inner.slot = CallSlot::Starting { seq: 7 };
        inner.arm_cancel(7, cancel_tx);
    }
    manager.hang_up(&rig.core);
    assert!(matches!(lock_voip(&manager.inner).slot, CallSlot::Idle));
    assert!(cancel_rx.await.is_ok());
}

#[test]
fn record_finished_call_skips_db_writes_when_fenced() {
    let rig = Rig::new();
    let chat = ChatId::new(ANA);
    let state = ActiveCallState {
        call_id: "CALL-FENCED-1".into(),
        peer_chat: Some(chat.clone()),
        title: "Ana".into(),
        is_group: false,
        is_video: false,
        phase: CallPhaseUi::Connected,
        connected_at: Some(now().saturating_sub(30)),
        muted: false,
        speaker_muted: false,
        participants: Vec::new(),
        hand_raised: false,
        waiting_room: None,
        call_link_url: None,
        video: CallVideoState::Off,
        video_prompt: 0,
        local_video_state: CallLocalVideoState::Off,
        remote_screen_share: None,
    };
    let stale_epoch = rig.core.wipe_epoch();
    let _ = rig.core.advance_wipe_epoch();
    record_finished_call_fields(
        &rig.core,
        &state,
        CallDirection::Outgoing,
        now().saturating_sub(40),
        stale_epoch,
        true,
    );
    assert!(rig.store.list_call_logs(10).unwrap().is_empty());
    assert!(
        rig.store
            .get_message(&chat, &MessageId::new("call:CALL-FENCED-1"))
            .unwrap()
            .is_none()
    );

    let live_epoch = rig.core.wipe_epoch();
    rig.core.set_quarantined(true);
    record_finished_call_fields(
        &rig.core,
        &state,
        CallDirection::Outgoing,
        now().saturating_sub(40),
        live_epoch,
        true,
    );
    assert!(rig.store.list_call_logs(10).unwrap().is_empty());
    assert!(
        rig.store
            .get_message(&chat, &MessageId::new("call:CALL-FENCED-1"))
            .unwrap()
            .is_none()
    );

    rig.core.set_quarantined(false);
    record_finished_call_fields(
        &rig.core,
        &state,
        CallDirection::Outgoing,
        now().saturating_sub(40),
        live_epoch,
        true,
    );
    assert_eq!(rig.store.list_call_logs(10).unwrap().len(), 1);
    assert!(
        rig.store
            .get_message(&chat, &MessageId::new("call:CALL-FENCED-1"))
            .unwrap()
            .is_some()
    );
}
