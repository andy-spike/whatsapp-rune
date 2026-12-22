use super::*;

use crate::domain::{
    ActiveCallParticipant, ActiveCallState, CallCamera, CallLinkPreviewInfo, CallLocalVideoState,
    CallMuteState, CallPeerVideo, CallPhaseUi, CallScreenSharer, CallVideoState, CallWaitingRoom,
    CallWaitingUser,
};
use crate::ui::state::{
    ActiveCallPhase, CallCamerasPhase, CallLinkDialogState, CallLinkFlow, CallLinkPreviewView,
    CallReactionPickerPhase, CallViewMode, SettingsTab,
};

pub fn channels(s: &mut AppUiState) {
    s.session_step(SessionEvent::ConnectionChanged(ConnectionState::Connected));
    s.session_step(SessionEvent::AuthUpdated(AuthPrompt::None));
    s.settings.auto_download_images = false;
    s.chat_list.nav_section = crate::ui::state::NavSection::Channels;
    s.channels.load = LoadState::Loaded;
    let design = ChatId::new("120363000000000901@newsletter");
    let news = ChatId::new("120363000000000902@newsletter");
    let community = ChatId::new("120363000000000903@newsletter");
    s.channels.items = vec![
        ChannelSummary {
            id: design.clone(),
            name: "Design Weekly".into(),
            description: Some("Product design stories and launches".into()),
            invite_code: Some("AbCd1234".into()),
            subscriber_count: 128_400,
            verified: true,
            muted: false,
            role: ChannelRole::Owner,
            avatar_path: None,
            preview_text: Some("Poll: Which spacing scale should we adopt?".into()),
            last_post_at: Some(now_ts() - 18 * 60),
        },
        ChannelSummary {
            id: news.clone(),
            name: "World Brief".into(),
            description: None,
            invite_code: None,
            subscriber_count: 2_300_000,
            verified: true,
            muted: true,
            role: ChannelRole::Subscriber,
            avatar_path: None,
            preview_text: Some("Morning headlines".into()),
            last_post_at: Some(now_ts() - 3_600),
        },
        ChannelSummary {
            id: community.clone(),
            name: "Bogotá Tech".into(),
            description: None,
            invite_code: None,
            subscriber_count: 8_900,
            verified: false,
            muted: false,
            role: ChannelRole::Subscriber,
            avatar_path: None,
            preview_text: None,
            last_post_at: None,
        },
    ];
    s.channels.channel_posts.insert(
        design.clone(),
        vec![
            ChannelPost {
                server_id: 100,
                message_id: "DEMO101".into(),
                timestamp: now_ts() - 86_400,
                views_count: 4_120,
                kind: ChannelPostKind::Text(
                    "Welcome to *Design Weekly*!\nThis week we are sharing the _new onboarding flow_ and a few details from the workshop.".into(),
                ),
                reactions: vec![
                    ChannelReactionCount {
                        emoji: "❤️".into(),
                        count: 182,
                    },
                    ChannelReactionCount {
                        emoji: "👍".into(),
                        count: 64,
                    },
                ],
                my_reaction: None,
                edited: false,
                from_me: false,
            },
            ChannelPost {
                server_id: 101,
                message_id: "DEMO102".into(),
                timestamp: now_ts() - 5_400,
                views_count: 2_908,
                kind: ChannelPostKind::Media {
                    media_type: "image".into(),
                    caption: Some("Early explorations for the new home screen".into()),
                },
                reactions: vec![ChannelReactionCount {
                    emoji: "🔥".into(),
                    count: 47,
                }],
                my_reaction: None,
                edited: false,
                from_me: false,
            },
            ChannelPost {
                server_id: 102,
                message_id: "DEMO103".into(),
                timestamp: now_ts() - 18 * 60,
                views_count: 1_204,
                kind: ChannelPostKind::Poll {
                    question: "Which spacing scale should we adopt?".into(),
                    options: vec![
                        ChannelPollOption {
                            name: "4 / 8 / 16".into(),
                            vote_count: 312,
                        },
                        ChannelPollOption {
                            name: "8 / 16 / 32".into(),
                            vote_count: 148,
                        },
                        ChannelPollOption {
                            name: "Keep current".into(),
                            vote_count: 27,
                        },
                    ],
                    my_votes: vec!["4 / 8 / 16".into()],
                },
                reactions: Vec::new(),
                my_reaction: None,
                edited: false,
                from_me: false,
            },
            ChannelPost {
                server_id: 103,
                message_id: "DEMO104".into(),
                timestamp: now_ts() - 600,
                views_count: 0,
                kind: ChannelPostKind::Revoked,
                reactions: Vec::new(),
                my_reaction: None,
                edited: false,
                from_me: false,
            },
        ],
    );
    s.channels.channel_posts.insert(news.clone(), Vec::new());
    s.channels.channel_posts.insert(community, Vec::new());
    s.channels.selected_channel.select(design);
    s.channels.channel_draft = rune::TextEdit::new("");
}

pub fn calls(s: &mut AppUiState) {
    chat_dark(s);
    s.settings.theme = ThemePreference::System;
    s.chat_list.nav_section = NavSection::Calls;
    s.calls.load = LoadState::Loaded;
    let now = now_ts();
    let recent = CallRecord {
        call_id: "demo-call-ada".into(),
        peer_id: UserId::new(ADA),
        peer_name: "Ada Lovelace".into(),
        chat_id: Some(ChatId::new(ADA)),
        direction: CallDirection::Outgoing,
        is_video: true,
        is_group: false,
        outcome: CallOutcome::Connected,
        started_at: now - 15 * 60,
        duration_secs: Some(8 * 60 + 15),
        participants: vec![UserId::new(ADA), UserId::new(ME)],
    };
    let bob = CallRecord {
        call_id: "demo-call-bob".into(),
        peer_id: UserId::new(BOB),
        peer_name: "Bob Martínez".into(),
        chat_id: Some(ChatId::new(BOB)),
        direction: CallDirection::Incoming,
        is_video: false,
        is_group: false,
        outcome: CallOutcome::Missed,
        started_at: now - 2 * 3_600,
        duration_secs: None,
        participants: vec![UserId::new(BOB)],
    };
    let team = CallRecord {
        call_id: "demo-call-team".into(),
        peer_id: UserId::new(ADA),
        peer_name: "Design Team".into(),
        chat_id: Some(ChatId::new(TEAM)),
        direction: CallDirection::Incoming,
        is_video: true,
        is_group: true,
        outcome: CallOutcome::Connected,
        started_at: now - 26 * 3_600,
        duration_secs: Some(32 * 60),
        participants: vec![UserId::new(ADA), UserId::new(BOB), UserId::new(MIA)],
    };
    let mia = CallRecord {
        call_id: "demo-call-mia".into(),
        peer_id: UserId::new(MIA),
        peer_name: "Mia Chen".into(),
        chat_id: Some(ChatId::new(MIA)),
        direction: CallDirection::Outgoing,
        is_video: false,
        is_group: false,
        outcome: CallOutcome::Cancelled,
        started_at: now - 3 * 86_400,
        duration_secs: Some(0),
        participants: vec![UserId::new(MIA)],
    };
    s.calls.records = vec![recent, bob, team, mia];
    s.calls.selected = CallSelection::Selected("demo-call-ada".into());
}

pub fn incoming_call(s: &mut AppUiState) {
    chat_dark(s);
    s.chat_list.nav_section = NavSection::Calls;
    s.calls.load = LoadState::Loaded;
    s.calls.incoming = IncomingCallPhase::Ringing(IncomingCallAlert {
        call_id: "demo-ringing".into(),
        caller: UserId::new(ADA),
        caller_name: "Ada Lovelace".into(),
        caller_avatar: None,
        group_jid: None,
        is_video: true,
        is_group: false,
        received_at: now_ts(),
    });
    let _ = CallEvent::MarkMissedSeen;
}

pub fn incoming_video_call(s: &mut AppUiState) {
    incoming_call(s);
    s.settings.theme = ThemePreference::System;
}

fn synthetic_video_frame(width: u32, height: u32, remote: bool) -> rune::Image {
    let mut rgba = vec![0u8; (width as usize) * (height as usize) * 4];
    for y in 0..height {
        for x in 0..width {
            let fx = x as f32 / width.max(1) as f32;
            let fy = y as f32 / height.max(1) as f32;
            let (r, g, b) = if remote {
                let dx = fx - 0.5;
                let dy = fy - 0.48;
                if dx * dx + dy * dy < 0.055 {
                    (238.0, 196.0, 156.0)
                } else if dx * dx + (dy - 0.18) * (dy - 0.18) < 0.09 {
                    (56.0, 42.0, 38.0)
                } else if dx * dx + dy * dy < 0.16 {
                    let shade = 0.75 + 0.25 * (fy * 6.0).sin();
                    (52.0 * shade, 120.0 * shade, 156.0 * shade)
                } else {
                    (
                        24.0 + 54.0 * (1.0 - fy),
                        72.0 + 98.0 * (1.0 - fx),
                        118.0 + 92.0 * fy,
                    )
                }
            } else {
                let stripe = if ((x / 8) + (y / 8)) % 2 == 0 { 14.0 } else { -14.0 };
                (
                    214.0 - 60.0 * fx + stripe,
                    142.0 + 52.0 * fy,
                    84.0 + 70.0 * (1.0 - fx),
                )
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

pub fn active_video_call(s: &mut AppUiState) {
    chat_dark(s);
    s.settings.theme = ThemePreference::System;
    s.session.own_user_id = Some(UserId::new(ME));
    s.calls.video_remote = Some(synthetic_video_frame(160, 120, true));
    s.calls.video_local = Some(synthetic_video_frame(80, 60, false));
    let now = now_ts();
    let call = ActiveCallState {
        call_id: "demo-video-call".into(),
        peer_chat: Some(ChatId::new(ADA)),
        title: "Ada Lovelace".into(),
        is_group: false,
        is_video: true,
        phase: CallPhaseUi::Connected,
        connected_at: Some(now - 125),
        muted: false,
        speaker_muted: false,
        participants: Vec::new(),
        hand_raised: false,
        waiting_room: None,
        call_link_url: None,
        video: CallVideoState::On(CallPeerVideo::On),
        video_prompt: 0,
        local_video_state: crate::domain::CallLocalVideoState::Camera,
        remote_screen_share: None,
    };
    s.calls.active = ActiveCallPhase::Active {
        call,
        mode: CallViewMode::Expanded,
        elapsed_secs: 125,
    };
}

pub fn active_video_call_peer_off(s: &mut AppUiState) {
    active_video_call(s);
    if let ActiveCallPhase::Active { call, .. } = &mut s.calls.active {
        call.video = CallVideoState::On(CallPeerVideo::Off);
    }
    s.calls.video_remote = None;
}


pub fn active_video_call_compact(s: &mut AppUiState) {
    active_video_call(s);
    if let ActiveCallPhase::Active { mode, .. } = &mut s.calls.active {
        *mode = CallViewMode::Compact;
    }
}

pub fn active_video_call_fullscreen(s: &mut AppUiState) {
    active_video_call(s);
    if let ActiveCallPhase::Active { mode, .. } = &mut s.calls.active {
        *mode = CallViewMode::Fullscreen;
    }
}

pub fn active_video_call_failed(s: &mut AppUiState) {
    active_video_call(s);
    if let ActiveCallPhase::Active { call, .. } = &mut s.calls.active {
        call.is_video = true;
        call.video = CallVideoState::Failed(CallPeerVideo::Off);
        call.video_prompt = 0;
    }
    s.calls.video_local = None;
    s.calls.video_remote = None;
}

pub fn active_call_upgrade(s: &mut AppUiState) {
    chat_dark(s);
    s.settings.theme = ThemePreference::System;
    s.session.own_user_id = Some(UserId::new(ME));
    let now = now_ts();
    let call = ActiveCallState {
        call_id: "demo-upgrade-call".into(),
        peer_chat: Some(ChatId::new(ADA)),
        title: "Ada Lovelace".into(),
        is_group: false,
        is_video: false,
        phase: CallPhaseUi::Connected,
        connected_at: Some(now - 42),
        muted: false,
        speaker_muted: false,
        participants: Vec::new(),
        hand_raised: false,
        waiting_room: None,
        call_link_url: None,
        video: CallVideoState::PeerRequesting,
        video_prompt: 1,
        local_video_state: crate::domain::CallLocalVideoState::Off,
        remote_screen_share: None,
    };
    s.calls.active = ActiveCallPhase::Active {
        call,
        mode: CallViewMode::Expanded,
        elapsed_secs: 42,
    };
}

pub fn settings_media(s: &mut AppUiState) {
    chat_dark(s);
    s.settings.theme = ThemePreference::System;
    let _ = s.settings_step(SettingsEvent::Open);
    let _ = s.settings_step(SettingsEvent::SelectTab(SettingsTab::Media));
    s.calls.cameras = CallCamerasPhase::Loaded(vec![
        CallCamera {
            path: "/dev/video0".into(),
            name: "Integrated Camera".into(),
        },
        CallCamera {
            path: "/dev/video2".into(),
            name: "USB Webcam".into(),
        },
    ]);
}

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
            },
            ActiveCallParticipant {
                user_id: UserId::new(ADA),
                name: "Ada Lovelace".into(),
                muted: CallMuteState::Muted,
                hand_raised: true,
                connected: true,
            },
            ActiveCallParticipant {
                user_id: UserId::new(BOB),
                name: "Bob Martínez".into(),
                muted: CallMuteState::Unmuted,
                hand_raised: false,
                connected: true,
            },
            ActiveCallParticipant {
                user_id: UserId::new(MIA),
                name: "Mia Chen".into(),
                muted: CallMuteState::Unknown,
                hand_raised: false,
                connected: true,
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
            },
            ActiveCallParticipant {
                user_id: UserId::new(ADA),
                name: "Ada Lovelace".into(),
                muted: CallMuteState::Unmuted,
                hand_raised: false,
                connected: true,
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
