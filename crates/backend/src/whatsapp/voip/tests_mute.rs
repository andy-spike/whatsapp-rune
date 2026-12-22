use std::sync::atomic::{AtomicBool, Ordering};

use super::*;
use crate::media::{VoipAudioError, VoipAudioIo, VoipAudioOpener, VoipAudioSink, VoipAudioSource};
use crate::whatsapp::test_support::*;

struct FakeBridge {
    muted: AtomicBool,
    speaker: AtomicBool,
}

impl FakeBridge {
    fn new() -> Self {
        Self {
            muted: AtomicBool::new(false),
            speaker: AtomicBool::new(false),
        }
    }
}

impl VoipAudioIo for FakeBridge {
    fn source(&self) -> VoipAudioSource {
        let (_tx, rx) = whatsapp_rust::async_channel::bounded(1);
        VoipAudioSource::new(rx)
    }

    fn sink(&self) -> VoipAudioSink {
        let (tx, _rx) = whatsapp_rust::async_channel::bounded(1);
        VoipAudioSink::new(tx)
    }

    fn set_mic_muted(&self, muted: bool) {
        self.muted.store(muted, Ordering::SeqCst);
    }

    fn mic_muted(&self) -> bool {
        self.muted.load(Ordering::SeqCst)
    }

    fn set_speaker_muted(&self, muted: bool) {
        self.speaker.store(muted, Ordering::SeqCst);
    }

    fn speaker_muted(&self) -> bool {
        self.speaker.load(Ordering::SeqCst)
    }

    fn stop(&self) {}
}

struct ConstantAudio;

impl VoipAudioOpener for ConstantAudio {
    fn open(&self) -> std::result::Result<Box<dyn VoipAudioIo>, VoipAudioError> {
        Ok(Box::new(FakeBridge::new()))
    }
}

fn demo_state() -> ActiveCallState {
    ActiveCallState {
        call_id: "demo-mute".into(),
        peer_chat: None,
        title: "Demo".into(),
        is_group: true,
        is_video: false,
        phase: CallPhaseUi::Connected,
        connected_at: Some(1),
        muted: false,
        speaker_muted: false,
        participants: Vec::new(),
        hand_raised: false,
        waiting_room: None,
        call_link_url: None,
        video: CallVideoState::Off,
        video_prompt: 0,
        local_video_state: crate::domain::CallLocalVideoState::Off,
        remote_screen_share: None,
    }
}

#[tokio::test]
async fn mute_reaches_bridge_and_state_before_library_call_finishes() {
    let rig = Rig::new();
    let bridge = FakeBridge::new();
    let mut state = demo_state();
    let mut controller = MuteController::default();
    let library_call = tokio::spawn(async { std::future::pending::<bool>().await });
    let seq = controller.request(true);
    let changed = begin_mute(&rig.core, &mut state, &bridge, true);
    assert!(changed);
    assert!(bridge.mic_muted());
    assert!(state.muted);
    assert!(controller.is_latest(seq, true));
    assert!(!library_call.is_finished(), "library call has not returned yet");
    library_call.abort();
}

#[test]
fn quick_mute_unmute_mute_resolves_to_the_last_request() {
    let rig = Rig::new();
    let bridge = FakeBridge::new();
    let mut state = demo_state();
    let mut controller = MuteController::default();
    let first = controller.request(true);
    begin_mute(&rig.core, &mut state, &bridge, true);
    let second = controller.request(false);
    let third = controller.request(true);
    begin_mute(&rig.core, &mut state, &bridge, true);
    assert_eq!(
        controller.resolve(first, true, true),
        MuteResolution::Ignore
    );
    assert_eq!(
        controller.resolve(second, false, true),
        MuteResolution::Ignore
    );
    assert_eq!(
        controller.resolve(third, true, true),
        MuteResolution::MuteDone
    );
    assert!(bridge.mic_muted());
    assert!(state.muted);
}

#[test]
fn stale_unmute_never_opens_the_microphone() {
    let rig = Rig::new();
    let bridge = FakeBridge::new();
    let mut state = demo_state();
    let mut controller = MuteController::default();
    let mute = controller.request(true);
    begin_mute(&rig.core, &mut state, &bridge, true);
    let unmute = controller.request(false);
    let _later_mute = controller.request(true);
    assert_eq!(
        controller.resolve(mute, true, true),
        MuteResolution::Ignore
    );
    assert_eq!(
        controller.resolve(unmute, false, true),
        MuteResolution::Ignore
    );
    assert!(bridge.mic_muted());
    assert!(state.muted);
}

#[test]
fn latest_unmute_applies_only_after_success_and_failure_stays_muted() {
    let rig = Rig::new();
    let bridge = FakeBridge::new();
    let mut state = demo_state();
    let mut controller = MuteController::default();
    let mute = controller.request(true);
    begin_mute(&rig.core, &mut state, &bridge, true);
    assert_eq!(
        controller.resolve(mute, true, true),
        MuteResolution::MuteDone
    );
    let unmute = controller.request(false);
    assert_eq!(
        controller.resolve(unmute, false, true),
        MuteResolution::UnmuteApply
    );
    assert!(apply_unmute(&rig.core, &mut state, &bridge));
    assert!(!bridge.mic_muted());
    assert!(!state.muted);

    let mute2 = controller.request(true);
    begin_mute(&rig.core, &mut state, &bridge, true);
    assert_eq!(
        controller.resolve(mute2, true, false),
        MuteResolution::MuteFailed
    );
    assert!(bridge.mic_muted());
    assert!(state.muted);

    let unmute2 = controller.request(false);
    assert_eq!(
        controller.resolve(unmute2, false, false),
        MuteResolution::UnmuteFailed
    );
    assert!(bridge.mic_muted());
    assert!(state.muted);
}

#[test]
fn audio_opener_can_supply_a_fake_bridge_for_mute_tests() {
    let bridge = ConstantAudio.open().expect("fake bridge");
    assert!(!bridge.mic_muted());
    bridge.set_mic_muted(true);
    assert!(bridge.mic_muted());
}
