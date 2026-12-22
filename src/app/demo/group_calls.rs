use super::*;

use crate::domain::{
    ActiveCallParticipant, ActiveCallState, CallLinkPreviewInfo, CallLocalVideoState, CallMuteState,
    CallPeerVideo, CallPhaseUi, CallScreenSharer, CallVideoState, CallWaitingRoom, CallWaitingUser,
};
use crate::ui::state::{
    ActiveCallPhase, CallLinkDialogState, CallLinkFlow, CallLinkPreviewView, CallReactionPickerPhase,
    CallVideoTile, CallViewMode,
};
use super::channels_calls::synthetic_video_frame;

fn active_group_call_scene(s: &mut AppUiState, dark: bool) {
    if dark {
        chat_dark(s);
    } else {
        chat_light(s);
    }
    s.settings.theme = if dark {
        ThemePreference::Dark
    } else {
        ThemePreference::Light
    };
    s.session.own_user_id = Some(UserId::new(ME));
    s.calls.video_local = Some(synthetic_video_frame(80, 60, false));
    let now = now_ts();
    let call = ActiveCallState {
        call_id: "demo-group-controls".into(),
        peer_chat: Some(ChatId::new(TEAM)),
        title: "Design Team".into(),
        is_group: true,
        is_video: true,
        phase: CallPhaseUi::Connected,
        connected_at: Some(now - 310),
        muted: false,
        speaker_muted: false,
        participants: vec![
            ActiveCallParticipant {
                user_id: UserId::new(ME),
                name: "You".into(),
                muted: CallMuteState::Unmuted,
                hand_raised: false,
                connected: true,
                call_jid: Some(ME.into()),
            },
            ActiveCallParticipant {
                user_id: UserId::new(ADA),
                name: "Ada Lovelace".into(),
                muted: CallMuteState::Muted,
                hand_raised: true,
                connected: true,
                call_jid: Some(ADA.into()),
            },
            ActiveCallParticipant {
                user_id: UserId::new(BOB),
                name: "Bob Martínez".into(),
                muted: CallMuteState::Unmuted,
                hand_raised: false,
                connected: true,
                call_jid: Some(BOB.into()),
            },
            ActiveCallParticipant {
                user_id: UserId::new(MIA),
                name: "Mia Chen".into(),
                muted: CallMuteState::Unknown,
                hand_raised: false,
                connected: true,
                call_jid: Some(MIA.into()),
            },
        ],
        hand_raised: false,
        waiting_room: None,
        call_link_url: None,
        video: CallVideoState::On(CallPeerVideo::Off),
        video_prompt: 0,
        local_video_state: crate::domain::CallLocalVideoState::Camera,
        remote_screen_share: None,
    };
    s.calls.active = ActiveCallPhase::Active {
        call,
        mode: CallViewMode::Expanded,
        elapsed_secs: 310,
    };
    s.calls.reaction_picker = CallReactionPickerPhase::Open;
    s.calls.reactions = vec![
        crate::ui::state::CallReactionFloat {
            id: 1,
            participant: UserId::new(ADA),
            name: "Ada Lovelace".into(),
            emoji: "👍".into(),
            created_at: None,
        },
        crate::ui::state::CallReactionFloat {
            id: 2,
            participant: UserId::new(BOB),
            name: "Bob Martínez".into(),
            emoji: "❤️".into(),
            created_at: None,
        },
    ];
}

pub fn active_group_call_dark(s: &mut AppUiState) {
    active_group_call_scene(s, true);
}

pub fn active_group_call_light(s: &mut AppUiState) {
    active_group_call_scene(s, false);
}

fn call_link_preview_scene(s: &mut AppUiState, dark: bool) {
    if dark {
        chat_dark(s);
    } else {
        chat_light(s);
    }
    s.settings.theme = if dark {
        ThemePreference::Dark
    } else {
        ThemePreference::Light
    };
    let dialog = CallLinkDialogState {
        input: rune::TextEdit::new("https://call.whatsapp.com/video/demo-link-token"),
        flow: CallLinkFlow::Previewed(CallLinkPreviewView {
            request: "https://call.whatsapp.com/video/demo-link-token".into(),
            info: CallLinkPreviewInfo {
                is_video: true,
                creator: UserId::new(ADA),
                creator_name: "Ada Lovelace".into(),
                approval_required: true,
                is_admin: false,
            },
        }),
        ..Default::default()
    };
    s.calls.link_dialog = crate::ui::state::CallLinkDialogPhase::Open(dialog);
}

pub fn call_link_preview_dark(s: &mut AppUiState) {
    call_link_preview_scene(s, true);
}

pub fn call_link_preview_light(s: &mut AppUiState) {
    call_link_preview_scene(s, false);
}

fn call_waiting_room_scene(s: &mut AppUiState, dark: bool) {
    if dark {
        chat_dark(s);
    } else {
        chat_light(s);
    }
    s.settings.theme = if dark {
        ThemePreference::Dark
    } else {
        ThemePreference::Light
    };
    let call = ActiveCallState {
        call_id: "pending-call-link".into(),
        peer_chat: None,
        title: "Call link".into(),
        is_group: true,
        is_video: true,
        phase: CallPhaseUi::WaitingRoom,
        connected_at: None,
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
    };
    s.calls.active = ActiveCallPhase::Active {
        call,
        mode: CallViewMode::Expanded,
        elapsed_secs: 0,
    };
}

pub fn call_waiting_dark(s: &mut AppUiState) {
    call_waiting_room_scene(s, true);
}

pub fn call_waiting_light(s: &mut AppUiState) {
    call_waiting_room_scene(s, false);
}

fn call_admit_list_scene(s: &mut AppUiState, dark: bool) {
    active_group_call_scene(s, dark);
    s.calls.reaction_picker = CallReactionPickerPhase::Closed;
    s.calls.reactions.clear();
    if let ActiveCallPhase::Active { call, .. } = &mut s.calls.active {
        call.is_video = false;
        call.video = CallVideoState::Off;
        call.waiting_room = Some(CallWaitingRoom {
            approval_required: true,
            is_admin: true,
            users: vec![
                CallWaitingUser {
                    user_id: UserId::new(BOB),
                    name: "Bob Martínez".into(),
                },
                CallWaitingUser {
                    user_id: UserId::new(MIA),
                    name: "Mia Chen".into(),
                },
            ],
        });
    }
}

pub fn call_admit_list_dark(s: &mut AppUiState) {
    call_admit_list_scene(s, true);
}

pub fn call_admit_list_light(s: &mut AppUiState) {
    call_admit_list_scene(s, false);
}

fn synthetic_screen_frame(width: u32, height: u32) -> rune::Image {
    let mut rgba = vec![0u8; (width as usize) * (height as usize) * 4];
    for y in 0..height {
        for x in 0..width {
            let fx = x as f32 / width.max(1) as f32;
            let fy = y as f32 / height.max(1) as f32;
            let (r, g, b) = if fy < 0.11 {
                (38.0, 44.0, 54.0)
            } else if fx > 0.16 && fx < 0.86 && fy > 0.20 && fy < 0.86 {
                if fy < 0.28 {
                    (52.0, 86.0, 122.0)
                } else if fx < 0.38 {
                    (236.0, 240.0, 244.0)
                } else {
                    (250.0, 250.0, 248.0)
                }
            } else if fx < 0.15 {
                (28.0, 34.0, 42.0)
            } else {
                (22.0 + 18.0 * fy, 30.0 + 24.0 * fy, 42.0 + 34.0 * fy)
            };
            let index = ((y as usize) * (width as usize) + x as usize) * 4;
            rgba[index] = r.clamp(0.0, 255.0) as u8;
            rgba[index + 1] = g.clamp(0.0, 255.0) as u8;
            rgba[index + 2] = b.clamp(0.0, 255.0) as u8;
            rgba[index + 3] = 255;
        }
    }
    let waker: rune::Waker = std::sync::Arc::new(|| {});
    let cache = rune::ImageCache::new(waker);
    cache.rgba(width, height, rgba)
}

fn call_sharing_screen_scene(s: &mut AppUiState, dark: bool, compact: bool) {
    if dark {
        chat_dark(s);
    } else {
        chat_light(s);
    }
    s.settings.theme = if dark {
        ThemePreference::Dark
    } else {
        ThemePreference::Light
    };
    s.session.own_user_id = Some(UserId::new(ME));
    s.calls.video_remote = None;
    s.calls.video_local = Some(synthetic_screen_frame(320, 180));
    let now = now_ts();
    let call = ActiveCallState {
        call_id: "demo-sharing-call".into(),
        peer_chat: Some(ChatId::new(TEAM)),
        title: "Design Team".into(),
        is_group: true,
        is_video: true,
        phase: CallPhaseUi::Connected,
        connected_at: Some(now - 186),
        muted: false,
        speaker_muted: false,
        participants: vec![
            ActiveCallParticipant {
                user_id: UserId::new(ME),
                name: "You".into(),
                muted: CallMuteState::Unmuted,
                hand_raised: false,
                connected: true,
                call_jid: Some(ME.into()),
            },
            ActiveCallParticipant {
                user_id: UserId::new(ADA),
                name: "Ada Lovelace".into(),
                muted: CallMuteState::Unmuted,
                hand_raised: false,
                connected: true,
                call_jid: Some(ADA.into()),
            },
        ],
        hand_raised: false,
        waiting_room: None,
        call_link_url: None,
        video: CallVideoState::On(CallPeerVideo::Off),
        video_prompt: 0,
        local_video_state: CallLocalVideoState::Screen,
        remote_screen_share: None,
    };
    s.calls.active = ActiveCallPhase::Active {
        call,
        mode: if compact {
            CallViewMode::Compact
        } else {
            CallViewMode::Expanded
        },
        elapsed_secs: 186,
    };
}

pub fn call_sharing_screen_dark(s: &mut AppUiState) {
    call_sharing_screen_scene(s, true, false);
}

pub fn call_sharing_screen_light(s: &mut AppUiState) {
    call_sharing_screen_scene(s, false, false);
}

pub fn call_sharing_screen_compact_dark(s: &mut AppUiState) {
    call_sharing_screen_scene(s, true, true);
}

pub fn call_sharing_screen_compact_light(s: &mut AppUiState) {
    call_sharing_screen_scene(s, false, true);
}

fn call_receiving_screen_scene(s: &mut AppUiState, dark: bool) {
    if dark {
        chat_dark(s);
    } else {
        chat_light(s);
    }
    s.settings.theme = if dark {
        ThemePreference::Dark
    } else {
        ThemePreference::Light
    };
    s.session.own_user_id = Some(UserId::new(ME));
    s.calls.video_remote = Some(synthetic_screen_frame(320, 180));
    s.calls.video_local = None;
    let now = now_ts();
    let call = ActiveCallState {
        call_id: "demo-receiving-screen".into(),
        peer_chat: Some(ChatId::new(ADA)),
        title: "Ada Lovelace".into(),
        is_group: false,
        is_video: true,
        phase: CallPhaseUi::Connected,
        connected_at: Some(now - 64),
        muted: false,
        speaker_muted: false,
        participants: Vec::new(),
        hand_raised: false,
        waiting_room: None,
        call_link_url: None,
        video: CallVideoState::PeerOnly,
        video_prompt: 0,
        local_video_state: CallLocalVideoState::Off,
        remote_screen_share: Some(CallScreenSharer {
            user_id: UserId::new(ADA),
            name: "Ada Lovelace".into(),
            call_jid: Some(ADA.into()),
        }),
    };
    s.calls.active = ActiveCallPhase::Active {
        call,
        mode: CallViewMode::Expanded,
        elapsed_secs: 64,
    };
}

pub fn call_receiving_screen_dark(s: &mut AppUiState) {
    call_receiving_screen_scene(s, true);
}

pub fn call_receiving_screen_light(s: &mut AppUiState) {
    call_receiving_screen_scene(s, false);
}

fn synthetic_tile_frame(width: u32, height: u32, base: (f32, f32, f32)) -> rune::Image {
    let mut rgba = vec![0u8; (width as usize) * (height as usize) * 4];
    for y in 0..height {
        for x in 0..width {
            let fx = x as f32 / width.max(1) as f32;
            let fy = y as f32 / height.max(1) as f32;
            let dx = fx - 0.5;
            let dy = fy - 0.45;
            let (r, g, b) = if dx * dx + dy * dy < 0.035 {
                (238.0, 200.0, 164.0)
            } else if dx * dx + (dy - 0.17) * (dy - 0.17) < 0.06 {
                (48.0, 36.0, 32.0)
            } else if dx * dx + dy * dy < 0.11 {
                (base.0, base.1, base.2)
            } else {
                (base.0 * 0.35, base.1 * 0.35, base.2 * 0.4)
            };
            let index = ((y as usize) * (width as usize) + x as usize) * 4;
            rgba[index] = r.clamp(0.0, 255.0) as u8;
            rgba[index + 1] = g.clamp(0.0, 255.0) as u8;
            rgba[index + 2] = b.clamp(0.0, 255.0) as u8;
            rgba[index + 3] = 255;
        }
    }
    let waker: rune::Waker = std::sync::Arc::new(|| {});
    let cache = rune::ImageCache::new(waker);
    cache.rgba(width, height, rgba)
}

fn group_grid_scene(s: &mut AppUiState, dark: bool, remote_count: usize) {
    if dark {
        chat_dark(s);
    } else {
        chat_light(s);
    }
    s.settings.theme = if dark {
        ThemePreference::Dark
    } else {
        ThemePreference::Light
    };
    s.session.own_user_id = Some(UserId::new(ME));
    s.calls.video_remote = None;
    s.calls.video_local = Some(synthetic_video_frame(80, 60, false));
    s.calls.video_tiles.clear();
    let participants_spec = [
        (ADA, "Ada Lovelace", CallMuteState::Unmuted, false, (204.0, 92.0, 78.0)),
        (BOB, "Bob Martínez", CallMuteState::Muted, false, (62.0, 126.0, 196.0)),
        (MIA, "Mia Chen", CallMuteState::Unmuted, true, (76.0, 160.0, 110.0)),
    ];
    let mut participants = vec![ActiveCallParticipant {
        user_id: UserId::new(ME),
        name: "You".into(),
        muted: CallMuteState::Unmuted,
        hand_raised: false,
        connected: true,
        call_jid: Some(ME.into()),
    }];
    for (jid, name, muted, hand, color) in participants_spec.into_iter().take(remote_count) {
        participants.push(ActiveCallParticipant {
            user_id: UserId::new(jid),
            name: name.into(),
            muted,
            hand_raised: hand,
            connected: true,
            call_jid: Some(jid.into()),
        });
        s.calls.video_tiles.insert(
            jid.to_owned(),
            CallVideoTile {
                key: jid.to_owned(),
                sender: jid.to_owned(),
                image: synthetic_tile_frame(160, 120, color),
            },
        );
    }
    let now = now_ts();
    let call = ActiveCallState {
        call_id: "demo-group-grid".into(),
        peer_chat: Some(ChatId::new(TEAM)),
        title: "Design Team".into(),
        is_group: true,
        is_video: true,
        phase: CallPhaseUi::Connected,
        connected_at: Some(now - 142),
        muted: false,
        speaker_muted: false,
        participants,
        hand_raised: false,
        waiting_room: None,
        call_link_url: None,
        video: CallVideoState::On(CallPeerVideo::On),
        video_prompt: 0,
        local_video_state: CallLocalVideoState::Camera,
        remote_screen_share: None,
    };
    s.calls.active = ActiveCallPhase::Active {
        call,
        mode: CallViewMode::Expanded,
        elapsed_secs: 142,
    };
}

pub fn group_grid_2_dark(s: &mut AppUiState) {
    group_grid_scene(s, true, 1);
}

pub fn group_grid_2_light(s: &mut AppUiState) {
    group_grid_scene(s, false, 1);
}

pub fn group_grid_4_dark(s: &mut AppUiState) {
    group_grid_scene(s, true, 3);
}

pub fn group_grid_4_light(s: &mut AppUiState) {
    group_grid_scene(s, false, 3);
}

fn group_screen_share_scene(s: &mut AppUiState, dark: bool) {
    if dark {
        chat_dark(s);
    } else {
        chat_light(s);
    }
    s.settings.theme = if dark {
        ThemePreference::Dark
    } else {
        ThemePreference::Light
    };
    s.session.own_user_id = Some(UserId::new(ME));
    s.calls.video_remote = None;
    s.calls.video_local = Some(synthetic_video_frame(80, 60, false));
    s.calls.video_tiles.clear();
    s.calls.video_tiles.insert(
        ADA.to_owned(),
        CallVideoTile {
            key: ADA.to_owned(),
            sender: ADA.to_owned(),
            image: synthetic_screen_frame(320, 180),
        },
    );
    s.calls.video_tiles.insert(
        BOB.to_owned(),
        CallVideoTile {
            key: BOB.to_owned(),
            sender: BOB.to_owned(),
            image: synthetic_tile_frame(160, 120, (62.0, 126.0, 196.0)),
        },
    );
    s.calls.video_tiles.insert(
        MIA.to_owned(),
        CallVideoTile {
            key: MIA.to_owned(),
            sender: MIA.to_owned(),
            image: synthetic_tile_frame(160, 120, (76.0, 160.0, 110.0)),
        },
    );
    let now = now_ts();
    let call = ActiveCallState {
        call_id: "demo-group-screen".into(),
        peer_chat: Some(ChatId::new(TEAM)),
        title: "Design Team".into(),
        is_group: true,
        is_video: true,
        phase: CallPhaseUi::Connected,
        connected_at: Some(now - 96),
        muted: false,
        speaker_muted: false,
        participants: vec![
            ActiveCallParticipant {
                user_id: UserId::new(ME),
                name: "You".into(),
                muted: CallMuteState::Unmuted,
                hand_raised: false,
                connected: true,
                call_jid: Some(ME.into()),
            },
            ActiveCallParticipant {
                user_id: UserId::new(ADA),
                name: "Ada Lovelace".into(),
                muted: CallMuteState::Unmuted,
                hand_raised: false,
                connected: true,
                call_jid: Some(ADA.into()),
            },
            ActiveCallParticipant {
                user_id: UserId::new(BOB),
                name: "Bob Martínez".into(),
                muted: CallMuteState::Muted,
                hand_raised: false,
                connected: true,
                call_jid: Some(BOB.into()),
            },
            ActiveCallParticipant {
                user_id: UserId::new(MIA),
                name: "Mia Chen".into(),
                muted: CallMuteState::Unmuted,
                hand_raised: true,
                connected: true,
                call_jid: Some(MIA.into()),
            },
        ],
        hand_raised: false,
        waiting_room: None,
        call_link_url: None,
        video: CallVideoState::On(CallPeerVideo::On),
        video_prompt: 0,
        local_video_state: CallLocalVideoState::Camera,
        remote_screen_share: Some(CallScreenSharer {
            user_id: UserId::new(ADA),
            name: "Ada Lovelace".into(),
            call_jid: Some(ADA.into()),
        }),
    };
    s.calls.active = ActiveCallPhase::Active {
        call,
        mode: CallViewMode::Expanded,
        elapsed_secs: 96,
    };
}

pub fn group_screen_share_dark(s: &mut AppUiState) {
    group_screen_share_scene(s, true);
}

pub fn group_screen_share_light(s: &mut AppUiState) {
    group_screen_share_scene(s, false);
}
