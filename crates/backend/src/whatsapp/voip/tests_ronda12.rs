use super::screen_actions::apply_failed_camera_restore_state;
use super::screen_share::{LocalVideoState, ScreenReturnRole};
use super::video_actions::{StartVideoKind, start_video_completion_event};
use super::video_state::{PeerVideo, VideoEvent, VideoState, step_video};
use super::*;
use crate::domain::{CallLocalVideoState, CallPeerVideo, CallVideoState};

fn sample_group_video_call(
    video: CallVideoState,
    local_video_state: CallLocalVideoState,
) -> ActiveCallState {
    ActiveCallState {
        call_id: "group-call-12".into(),
        peer_chat: None,
        title: "Group".into(),
        is_group: true,
        is_video: true,
        phase: CallPhaseUi::Connected,
        connected_at: Some(100),
        muted: false,
        speaker_muted: false,
        participants: Vec::new(),
        hand_raised: false,
        waiting_room: None,
        call_link_url: Some("https://call.whatsapp.com/video/token123".into()),
        video,
        video_prompt: 0,
        local_video_state,
        remote_screen_share: None,
    }
}

#[test]
fn group_start_video_transitions_directly_to_on_while_direct_call_requests() {
    let group_event = start_video_completion_event(true, StartVideoKind::StartCall);
    assert_eq!(group_event, VideoEvent::LocalStarted);
    for initial in [
        VideoState::Off,
        VideoState::PeerOnly,
        VideoState::Failed(PeerVideo::Off),
    ] {
        let (next, effects) = step_video(initial, group_event);
        assert_eq!(next, VideoState::On(PeerVideo::On));
        assert!(next.local_camera_on());
        assert!(!next.local_camera_requesting());
        assert_eq!(next.to_domain(), CallVideoState::On(CallPeerVideo::On));
        assert!(effects.contains(&super::video_state::VideoEffect::Publish));
    }

    let group_resume = start_video_completion_event(true, StartVideoKind::ResumeCall);
    assert_eq!(group_resume, VideoEvent::LocalResumed);
    let (resumed, _) = step_video(VideoState::PeerOnly, group_resume);
    assert_eq!(resumed, VideoState::On(PeerVideo::On));

    let direct_event = start_video_completion_event(false, StartVideoKind::StartCall);
    assert_eq!(direct_event, VideoEvent::LocalStartRequested);
    let (direct_next, _) = step_video(VideoState::Off, direct_event);
    assert_eq!(direct_next, VideoState::Requesting);
    assert!(direct_next.local_camera_requesting());

    assert_eq!(
        start_video_completion_event(false, StartVideoKind::ResumeCall),
        VideoEvent::LocalResumed
    );
    assert_eq!(
        start_video_completion_event(false, StartVideoKind::AlreadyUpgrading),
        VideoEvent::LocalStartRequested
    );
    assert_eq!(
        start_video_completion_event(true, StartVideoKind::AlreadyUpgrading),
        VideoEvent::LocalStartRequested
    );
    assert_eq!(
        start_video_completion_event(false, StartVideoKind::AlreadyActive),
        VideoEvent::LocalStarted
    );
    assert_eq!(
        start_video_completion_event(true, StartVideoKind::AlreadyActive),
        VideoEvent::LocalStarted
    );
}

#[test]
fn failed_camera_restore_after_screen_share_clears_local_camera_on() {
    for (initial_peer, expected_peer) in [
        (PeerVideo::On, CallPeerVideo::On),
        (PeerVideo::Off, CallPeerVideo::Off),
    ] {
        let mut video = VideoState::On(initial_peer);
        let mut prompt_seq = 0;
        let mut local_video = LocalVideoState::StoppingScreen {
            return_to: ScreenReturnRole::Camera,
        };
        let mut call_state =
            sample_group_video_call(video.to_domain(), local_video.to_domain());
        assert!(video.local_camera_on());
        assert!(call_state.video.local_camera_on());

        let publish = apply_failed_camera_restore_state(
            &mut video,
            &mut prompt_seq,
            &mut local_video,
            &mut call_state,
        );
        assert!(publish);
        assert_eq!(local_video, LocalVideoState::Off);
        assert_eq!(call_state.local_video_state, CallLocalVideoState::Off);
        assert_eq!(video, VideoState::Failed(initial_peer));
        assert_eq!(call_state.video, CallVideoState::Failed(expected_peer));
        assert!(!video.local_camera_on());
        assert!(!call_state.video.local_camera_on());
    }

    let mut video = VideoState::On(PeerVideo::On);
    let mut prompt_seq = 0;
    let mut local_video = LocalVideoState::Screen {
        return_to: ScreenReturnRole::Camera,
    };
    let mut call_state = sample_group_video_call(video.to_domain(), local_video.to_domain());
    let publish = apply_failed_camera_restore_state(
        &mut video,
        &mut prompt_seq,
        &mut local_video,
        &mut call_state,
    );
    assert!(publish);
    assert_eq!(
        local_video,
        LocalVideoState::Screen {
            return_to: ScreenReturnRole::Off,
        }
    );
    assert!(!video.local_camera_on());
    assert!(!call_state.video.local_camera_on());
}

#[test]
fn screen_share_event_ignores_own_lid_pn_and_preserves_remote_sharer() {
    use std::str::FromStr;
    use whatsapp_rust::{Jid, Server};

    let rig = crate::whatsapp::test_support::Rig::new();
    let own_pn = Jid::new("15550000001", Server::Pn);
    let own_lid = Jid::new("199900000000001", Server::Lid);
    let own_lid_device = Jid::from_str("199900000000001:4@lid").expect("device lid");
    let remote_lid = Jid::new("188800000000002", Server::Lid);
    let remote_pn = Jid::new("15550000002", Server::Pn);
    rig.core.set_own(Some(&own_pn), Some(&own_lid));
    rig.core.learn(&remote_lid, &remote_pn);

    let mut state = sample_group_video_call(CallVideoState::Off, CallLocalVideoState::Off);

    assert!(!apply_remote_screen_share_event(&rig.core, &mut state, &own_lid, true));
    assert!(!apply_remote_screen_share_event(&rig.core, &mut state, &own_pn, true));
    assert!(!apply_remote_screen_share_event(
        &rig.core,
        &mut state,
        &own_lid_device,
        true
    ));
    assert!(state.remote_screen_share.is_none());

    assert!(apply_remote_screen_share_event(&rig.core, &mut state, &remote_lid, true));
    let sharer = state.remote_screen_share.clone().expect("remote sharer set");
    assert_eq!(sharer.user_id.as_str(), remote_pn.to_non_ad_string());
    assert_eq!(sharer.call_jid.as_deref(), Some("188800000000002@lid"));
    assert!(!apply_remote_screen_share_event(&rig.core, &mut state, &remote_lid, true));

    assert!(!apply_remote_screen_share_event(&rig.core, &mut state, &own_lid, true));
    assert!(!apply_remote_screen_share_event(&rig.core, &mut state, &own_lid, false));
    assert!(!apply_remote_screen_share_event(&rig.core, &mut state, &own_pn, false));
    assert_eq!(state.remote_screen_share.as_ref(), Some(&sharer));

    assert!(apply_remote_screen_share_event(&rig.core, &mut state, &remote_lid, false));
    assert!(state.remote_screen_share.is_none());
    assert!(!apply_remote_screen_share_event(&rig.core, &mut state, &remote_lid, false));
}

#[test]
fn effective_accept_is_video_clears_direct_voice_only_and_keeps_group_video() {
    assert!(!effective_accept_is_video(true, false, false));
    assert!(effective_accept_is_video(true, false, true));
    assert!(!effective_accept_is_video(false, false, false));
    assert!(effective_accept_is_video(true, true, false));
    assert!(effective_accept_is_video(true, true, true));
    assert!(!effective_accept_is_video(false, true, false));
}
