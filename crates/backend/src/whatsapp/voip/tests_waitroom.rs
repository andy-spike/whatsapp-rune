use whatsapp_rust::Server;
use whatsapp_rust::wacore::types::group_call::{CallLinkMedia, WaitingRoom, WaitingRoomUser};

use super::*;
use crate::domain::{ActiveCallState, CallPhaseUi, CallVideoState, parse_call_link_token};
use crate::whatsapp::test_support::*;

fn demo_state(waiting: Option<CallWaitingRoom>) -> ActiveCallState {
    ActiveCallState {
        call_id: "demo-link".into(),
        peer_chat: None,
        title: "Call link".into(),
        is_group: true,
        is_video: true,
        phase: CallPhaseUi::Connected,
        connected_at: Some(1),
        muted: false,
        speaker_muted: false,
        participants: Vec::new(),
        hand_raised: false,
        waiting_room: waiting,
        call_link_url: None,
        video: CallVideoState::Off,
        video_prompt: 0,
        local_video_state: crate::domain::CallLocalVideoState::Off,
        remote_screen_share: None,
    }
}

#[test]
fn waiting_room_maps_approval_admin_and_canonical_users() {
    let rig = Rig::new();
    rig.core.learn(
        &whatsapp_rust::Jid::new("100000000000001", Server::Pn),
        &whatsapp_rust::Jid::new("100000000000002", Server::Lid),
    );
    let room = WaitingRoom::builder()
        .call_id("demo-link".to_string())
        .call_creator(whatsapp_rust::Jid::new("100000000000009", Server::Lid))
        .link_token("invented-token".to_string())
        .media(CallLinkMedia::Video)
        .enabled(true)
        .is_admin(true)
        .transaction_id(2)
        .users(vec![
            WaitingRoomUser::builder()
                .jid(whatsapp_rust::Jid::new("100000000000002", Server::Lid))
                .pn(whatsapp_rust::Jid::new("100000000000001", Server::Pn))
                .state("pending".to_string())
                .build(),
        ])
        .build();
    let mapped = map_waiting_room(&rig.core, &room);
    assert!(mapped.approval_required);
    assert!(mapped.is_admin);
    assert_eq!(mapped.users.len(), 1);
    assert_eq!(
        mapped.users[0].user_id.as_str(),
        "100000000000001@s.whatsapp.net"
    );
    assert!(!mapped.users[0].name.is_empty());
}

#[test]
fn admit_deny_and_approval_update_only_the_target() {
    let rig = Rig::new();
    let bob = UserId::new("15555550101@s.whatsapp.net");
    let mia = UserId::new("15555550102@s.whatsapp.net");
    let state = demo_state(Some(CallWaitingRoom {
        approval_required: false,
        is_admin: true,
        users: vec![
            crate::domain::CallWaitingUser {
                user_id: bob.clone(),
                name: "Bob".into(),
            },
            crate::domain::CallWaitingUser {
                user_id: mia.clone(),
                name: "Mia".into(),
            },
        ],
    }));
    let mut state = state;
    assert!(set_approval_required_state(&mut state, true));
    assert!(!set_approval_required_state(&mut state, true));
    assert!(state.waiting_room.as_ref().unwrap().approval_required);
    assert!(remove_waiting_user(&rig.core, &mut state, &bob));
    let room = state.waiting_room.as_ref().unwrap();
    assert_eq!(room.users.len(), 1);
    assert_eq!(room.users[0].user_id, mia);
    assert!(!remove_waiting_user(&rig.core, &mut state, &bob));
}

#[test]
fn join_failure_messages_cover_denied_waiting_room_and_other_errors() {
    assert_eq!(
        join_link_failure_message(true, true),
        "You weren't admitted to the call"
    );
    assert_eq!(
        join_link_failure_message(true, false),
        "Couldn't join the call. Check your connection and try again."
    );
    assert_eq!(
        join_link_failure_message(false, true),
        "Couldn't join the call. Check your connection and try again."
    );
}

#[test]
fn call_link_parse_rejects_invalid_and_keeps_tokens_out_of_errors() {
    assert_eq!(
        parse_call_link_token("https://call.whatsapp.com/video/inventedToken").as_deref(),
        Some("inventedToken")
    );
    assert!(parse_call_link_token("not a link at all").is_none());
    assert!(parse_call_link_token("https://call.whatsapp.com/audio/x").is_none());
}

#[test]
fn waiting_room_controls_without_active_call_only_toast_nothing() {
    let rig = Rig::new();
    let manager = VoipManager::new();
    manager.set_call_approval_required(&rig.core, true);
    manager.admit_waiting_user(&rig.core, UserId::new("15555550101@s.whatsapp.net"));
    manager.deny_waiting_user(&rig.core, UserId::new("15555550101@s.whatsapp.net"));
    manager.join_call_link(&rig.core, None, "not a valid link".into(), true);
    let events = rig.events();
    assert!(events.iter().any(|event| matches!(
        event,
        BackendEvent::Toast { message, is_error: true }
            if message == "Enter a valid WhatsApp call link"
    )));
    assert!(
        !events
            .iter()
            .any(|event| matches!(event, BackendEvent::ActiveCallUpdated(_)))
    );
}

#[test]
fn old_active_call_json_defaults_waiting_room() {
    let call: ActiveCallState = serde_json::from_value(serde_json::json!({
        "call_id": "old",
        "peer_chat": null,
        "title": "Call link",
        "is_group": true,
        "is_video": false,
        "phase": "Connecting",
        "connected_at": 100,
        "muted": false,
        "speaker_muted": false,
        "participants": [],
        "call_link_url": null
    }))
    .expect("old call");
    assert!(call.waiting_room.is_none());
}
