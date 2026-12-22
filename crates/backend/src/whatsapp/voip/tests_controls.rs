use whatsapp_rust::Jid;
use whatsapp_rust::Server;
use whatsapp_rust::wacore::types::group_call::{
    GroupCallDevice, GroupCallParticipant, GroupCallUpdate,
};

use super::*;
use crate::domain::{ActiveCallState, CallMuteState};
use crate::whatsapp::test_support::*;

fn participant_jid() -> Jid {
    Jid::new("100000000000001", Server::Lid)
}

fn participant_update(with_pn: bool) -> GroupCallUpdate {
    let jid = participant_jid();
    let mut participant = GroupCallParticipant::new(jid.clone(), vec![GroupCallDevice::new(jid.clone())]);
    participant.state = Some("connected".to_string());
    if with_pn {
        participant.pn = Some(Jid::new("15555550123", Server::Pn));
    }
    GroupCallUpdate::builder()
        .call_id("demo-group-call".to_string())
        .call_creator(jid.clone())
        .transaction_id(1)
        .media("video".to_string())
        .connected_limit(32)
        .joinable(true)
        .av_upgradable(true)
        .rekey_requested(false)
        .participants(vec![participant])
        .build()
}

fn demo_state(participants: Vec<ActiveCallParticipant>) -> ActiveCallState {
    ActiveCallState {
        call_id: "demo-group-call".into(),
        peer_chat: None,
        title: "Demo".into(),
        is_group: true,
        is_video: true,
        phase: CallPhaseUi::Connected,
        connected_at: Some(1),
        muted: false,
        speaker_muted: false,
        participants,
        hand_raised: false,
        waiting_room: None,
        call_link_url: None,
        video: CallVideoState::Off,
        video_prompt: 0,
        local_video_state: crate::domain::CallLocalVideoState::Off,
        remote_screen_share: None,
    }
}

#[test]
fn participants_start_with_unknown_mute_and_match_lid_and_phone_events() {
    let rig = Rig::new();
    let update = participant_update(true);
    let participants = map_participants(&rig.core, &update);
    assert_eq!(participants.len(), 1);
    assert_eq!(participants[0].muted, CallMuteState::Unknown);
    assert!(!participants[0].hand_raised);
    assert_eq!(
        participants[0].user_id.as_str(),
        "15555550123@s.whatsapp.net"
    );
    let mut state = demo_state(participants);
    let lid = participant_jid();
    assert!(apply_peer_mute(&rig.core, &mut state, &lid, true));
    assert_eq!(state.participants[0].muted, CallMuteState::Muted);
    assert!(!apply_peer_mute(&rig.core, &mut state, &lid, true));
    let pn = Jid::new("15555550123", Server::Pn);
    assert!(apply_peer_mute(&rig.core, &mut state, &pn, false));
    assert_eq!(state.participants[0].muted, CallMuteState::Unmuted);
}

#[test]
fn group_update_preserves_known_mute_and_applies_authoritative_hands() {
    let rig = Rig::new();
    let update = participant_update(true);
    let mut state = demo_state(map_participants(&rig.core, &update));
    let lid = participant_jid();
    assert!(apply_peer_mute(&rig.core, &mut state, &lid, true));
    let fresh = map_participants(&rig.core, &update);
    let merged = merge_participants(&rig.core, &state.participants, fresh, None);
    assert_eq!(merged[0].muted, CallMuteState::Muted);
    let mut group = whatsapp_rust::wacore::voip_control::group::GroupCallState::new(
        "demo-group-call",
        lid.clone(),
    );
    group.set_raised_hand(&lid, true);
    let merged = merge_participants(&rig.core, &state.participants, map_participants(&rig.core, &update), Some(&group));
    assert!(merged[0].hand_raised);
    assert!(apply_hand_raised(&rig.core, &mut state, &lid, true));
    assert!(state.participants[0].hand_raised);
    let pn = Jid::new("15555550123", Server::Pn);
    assert!(apply_hand_raised(&rig.core, &mut state, &pn, false));
    assert!(!state.participants[0].hand_raised);
}

#[test]
fn reaction_notice_carries_sender_name_and_removal() {
    let rig = Rig::new();
    let update = participant_update(true);
    let state = demo_state(map_participants(&rig.core, &update));
    let lid = participant_jid();
    let added = reaction_event(&rig.core, &state, &lid, Some("👍".into()), false);
    match added {
        BackendEvent::CallReaction {
            call_id,
            participant,
            name,
            emoji,
        } => {
            assert_eq!(call_id, "demo-group-call");
            assert_eq!(participant.as_str(), "15555550123@s.whatsapp.net");
            assert!(!name.is_empty());
            assert_eq!(emoji.as_deref(), Some("👍"));
        }
        other => panic!("unexpected event: {other:?}"),
    }
    let removed = reaction_event(&rig.core, &state, &lid, Some("👍".into()), true);
    assert!(matches!(
        removed,
        BackendEvent::CallReaction { emoji: None, .. }
    ));
    let empty = reaction_event(&rig.core, &state, &lid, Some(String::new()), false);
    assert!(matches!(empty, BackendEvent::CallReaction { emoji: None, .. }));
}

#[test]
fn controls_require_an_active_group_call_and_never_panic() {
    let rig = Rig::new();
    rig.events();
    let manager = VoipManager::new();
    manager.set_call_muted(&rig.core, true);
    manager.set_call_hand_raised(&rig.core, true);
    manager.send_call_reaction(&rig.core, "👍".into());
    assert!(rig.events().is_empty());
}

#[test]
fn local_hand_and_mute_update_own_participant_state() {
    let rig = Rig::new();
    let update = participant_update(true);
    let pn = Jid::new("15555550123", Server::Pn);
    rig.core.set_own(Some(&pn), None);
    let mut state = demo_state(map_participants(&rig.core, &update));
    assert!(apply_local_hand(&rig.core, &mut state, true));
    assert!(state.hand_raised);
    let own = UserId::new(pn.to_non_ad_string());
    state.participants[0].user_id = own;
    assert!(!apply_local_hand(&rig.core, &mut state, true));
    assert!(apply_local_mute(&rig.core, &mut state, true));
    assert_eq!(state.participants[0].muted, CallMuteState::Muted);
}

#[test]
fn old_active_call_json_defaults_hand_state_and_participant_defaults() {
    let call: ActiveCallState = serde_json::from_value(serde_json::json!({
        "call_id": "old",
        "peer_chat": null,
        "title": "Ada",
        "is_group": true,
        "is_video": false,
        "phase": "Connected",
        "connected_at": 100,
        "muted": false,
        "speaker_muted": false,
        "participants": [{
            "user_id": "15555550123@s.whatsapp.net",
            "name": "Ada",
            "muted": "Unknown",
            "connected": true
        }],
        "call_link_url": null
    }))
    .expect("old active call");
    assert!(!call.hand_raised);
    assert!(!call.participants[0].hand_raised);
    assert_eq!(call.participants[0].muted, CallMuteState::Unknown);
}
