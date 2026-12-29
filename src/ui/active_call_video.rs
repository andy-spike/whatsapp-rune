use rune::{Color, El, SurfaceFit, col, el, icon, row, text};
use rune_kit::{Button, ButtonVariant, IconButton, IconButtonVariant};

use crate::domain::{
    ActiveCallParticipant, ActiveCallState, CallLocalVideoState, CallMuteState, CallScreenSharer,
    CallVideoState,
};
use crate::theme::WhatsAppTheme;
use crate::ui::active_call::{
    VIDEO_CALL_ICON, active_call_participant_name, active_call_title, active_call_user_name,
};
use crate::ui::active_call_view::{PARTICIPANT_MUTED_ICON, RAISED_HAND_ICON};
use crate::ui::state::{AppUiState, CallEvent, CallVideoTile};
use crate::ui::typo;
use crate::ui::widgets::initials_of;

const MAX_GROUP_TILES: usize = 4;

pub(super) fn shows_video(call: &ActiveCallState) -> bool {
    call.is_video || call.video.shows_video() || call.remote_screen_share.is_some()
}

pub(super) fn compact_status(s: &AppUiState, call: &ActiveCallState, default: &str) -> String {
    if let Some(sharer) = &call.remote_screen_share {
        let name = active_call_user_name(s, &sharer.user_id, &sharer.name);
        format!("{name} is sharing their screen")
    } else if call.video == CallVideoState::PeerRequesting {
        "Video request".to_owned()
    } else {
        default.to_owned()
    }
}

fn is_own(s: &AppUiState, participant: &ActiveCallParticipant) -> bool {
    s.session.own_user_id.as_ref() == Some(&participant.user_id)
        || active_call_participant_name(s, participant) == "You"
}

fn tile_for_participant<'a>(
    s: &'a AppUiState,
    participant: &ActiveCallParticipant,
) -> Option<&'a CallVideoTile> {
    s.calls.video_tiles.values().find(|tile| {
        participant
            .call_jid
            .as_deref()
            .is_some_and(|jid| tile.sender == jid)
            || tile.sender == participant.user_id.as_str()
    })
}

fn participant_for_sharer<'a>(
    call: &'a ActiveCallState,
    sharer: &CallScreenSharer,
) -> Option<&'a ActiveCallParticipant> {
    call.participants.iter().find(|participant| {
        participant.user_id == sharer.user_id
            || sharer
                .call_jid
                .as_deref()
                .is_some_and(|jid| participant.call_jid.as_deref() == Some(jid))
    })
}

fn tile_for_sharer<'a>(
    s: &'a AppUiState,
    call: &ActiveCallState,
    sharer: &CallScreenSharer,
) -> Option<&'a CallVideoTile> {
    if let Some(participant) = participant_for_sharer(call, sharer)
        && let Some(tile) = tile_for_participant(s, participant)
    {
        return Some(tile);
    }
    s.calls.video_tiles.values().find(|tile| {
        sharer
            .call_jid
            .as_deref()
            .is_some_and(|jid| tile.sender == jid)
            || tile.sender == sharer.user_id.as_str()
    })
}

fn peer_avatar(_t: &WhatsAppTheme, title: &str, caption: &str, fullscreen: bool) -> El {
    let side = if fullscreen { 88.0 } else { 64.0 };
    let mut avatar = col().center().gap(10.0).child(
        el().size(side, side)
            .radius(side / 2.0)
            .center()
            .fill(Color::WHITE.alpha(0.16))
            .child(
                text(initials_of(title))
                    .font(if fullscreen {
                        typo::DISPLAY
                    } else {
                        typo::HEADING
                    })
                    .color(Color::WHITE),
            ),
    );
    if !caption.is_empty() {
        avatar = avatar.child(
            text(caption.to_owned())
                .font(typo::CAPTION)
                .color(Color::WHITE.alpha(0.78)),
        );
    }
    avatar
}

fn self_preview(
    s: &AppUiState,
    call: &ActiveCallState,
    fullscreen: bool,
) -> El {
    let (width, height) = if fullscreen { (160.0, 120.0) } else { (104.0, 78.0) };
    let mut preview = el()
        .key("call-video-self")
        .pin(None, Some(8.0), Some(8.0), None)
        .w(width)
        .h(height)
        .radius(8.0)
        .clip_rounded(8.0)
        .center()
        .fill(Color::BLACK.alpha(0.72))
        .border(1.0, Color::WHITE.alpha(0.28));
    if let Some(image) = &s.calls.video_local {
        preview = preview.child(
            el().absolute(0.0, 0.0)
                .w_full()
                .h_full()
                .pixels_fit(image.pixels(), SurfaceFit::Fill),
        );
    } else {
        let caption = if matches!(call.local_video_state, CallLocalVideoState::Screen) {
            "Screen"
        } else if call.video == CallVideoState::Requesting {
            "Waiting…"
        } else {
            "Starting…"
        };
        preview = preview.child(
            text(caption.to_owned())
                .font(typo::META)
                .color(Color::WHITE.alpha(0.85)),
        );
    }
    preview
}

fn local_video_visible(call: &ActiveCallState) -> bool {
    let local_screen = matches!(
        call.local_video_state,
        CallLocalVideoState::Screen
            | CallLocalVideoState::StartingScreen { .. }
            | CallLocalVideoState::StoppingScreen { .. }
    );
    call.video.local_camera_on() || local_screen
}

fn screen_caption(s: &AppUiState, t: &WhatsAppTheme, sharer: &CallScreenSharer) -> El {
    let name = active_call_user_name(s, &sharer.user_id, &sharer.name);
    text(format!("{name} is sharing their screen"))
        .key("call-screen-caption")
        .font(typo::CAPTION_STRONG)
        .color(t.text)
        .wrap()
        .w_full()
}

fn build_stage(
    s: &AppUiState,
    t: &WhatsAppTheme,
    call: &ActiveCallState,
    title: &str,
    fullscreen: bool,
) -> El {
    let mut stage = el()
        .key("call-video-remote")
        .w_full()
        .radius(12.0)
        .clip_rounded(12.0)
        .center()
        .fill(Color::BLACK);
    if fullscreen {
        stage = stage.grow(1.0).min_h(0.0);
    } else {
        stage = stage.h(220.0);
    }
    if call.remote_screen_share.is_some() {
        if let Some(image) = &s.calls.video_remote {
            stage = stage.child(
                el().key("call-screen-remote-image")
                    .absolute(0.0, 0.0)
                    .w_full()
                    .h_full()
                    .pixels_fit(image.pixels(), SurfaceFit::Fit),
            );
        } else {
            stage = stage.child(peer_avatar(t, title, "Starting screen…", fullscreen));
        }
    } else if call.video.peer_camera_on() {
        if let Some(image) = &s.calls.video_remote {
            stage = stage.child(
                el().absolute(0.0, 0.0)
                    .w_full()
                    .h_full()
                    .pixels_fit(image.pixels(), SurfaceFit::Fit),
            );
        } else {
            stage = stage.child(peer_avatar(t, title, "Starting video…", fullscreen));
        }
    } else {
        stage = stage.child(peer_avatar(t, title, "Camera off", fullscreen));
    }
    if call.remote_screen_share.is_none() && local_video_visible(call) {
        stage = stage.child(self_preview(s, call, fullscreen));
    }
    let local_failed = matches!(call.video, CallVideoState::Failed(_));
    if local_failed {
        stage = stage.child(
            el().key("call-video-warning")
                .pin(Some(8.0), None, None, Some(8.0))
                .px(8.0)
                .py(4.0)
                .radius(8.0)
                .fill(Color::BLACK.alpha(0.66))
                .child(
                    text("Camera unavailable".to_owned())
                        .font(typo::META)
                        .color(Color::WHITE.alpha(0.88)),
                ),
        );
    }
    stage
}

#[allow(clippy::too_many_arguments)]
fn tile_view(
    t: &WhatsAppTheme,
    title: &str,
    participant: Option<&ActiveCallParticipant>,
    image: Option<&rune::Image>,
    small: bool,
    fullscreen: bool,
    empty_caption: &str,
    key: String,
) -> El {
    let mut tile = el()
        .key(key)
        .grow(1.0)
        .shrink()
        .min_w(0.0)
        .h_full()
        .min_h(0.0)
        .radius(10.0)
        .clip_rounded(10.0)
        .center()
        .fill(Color::BLACK);
    if let Some(image) = image {
        tile = tile.child(
            el().absolute(0.0, 0.0)
                .w_full()
                .h_full()
                .pixels_fit(image.pixels(), SurfaceFit::Fit),
        );
    } else {
        let caption = if small { "" } else { empty_caption };
        tile = tile.child(peer_avatar(t, title, caption, fullscreen && !small));
    }
    let mut label = row()
        .key("tile-label")
        .pin(Some(4.0), None, Some(4.0), Some(4.0))
        .gap(if small { 3.0 } else { 6.0 })
        .center_y()
        .padding(if small { 3.0 } else { 5.0 })
        .radius(6.0)
        .fill(Color::BLACK.alpha(0.66))
        .child(
            text(title.to_owned())
                .font(if small { typo::META } else { typo::CAPTION_STRONG })
                .color(Color::WHITE)
                .grow(1.0)
                .shrink()
                .min_w(0.0)
                .truncate(),
        );
    if let Some(participant) = participant {
        if participant.muted == CallMuteState::Muted {
            label = label.child(
                icon(&PARTICIPANT_MUTED_ICON, if small { 11.0 } else { 13.0 })
                    .color(Color::WHITE)
                    .label("Muted"),
            );
        }
        if participant.hand_raised {
            label = label.child(
                icon(&RAISED_HAND_ICON, if small { 11.0 } else { 13.0 })
                    .color(t.accent)
                    .label("Hand raised"),
            );
        }
    }
    tile.child(label)
}

#[allow(clippy::too_many_arguments)]
fn video_tile(
    s: &AppUiState,
    t: &WhatsAppTheme,
    participant: Option<&ActiveCallParticipant>,
    fallback_title: &str,
    image: Option<&CallVideoTile>,
    small: bool,
    fullscreen: bool,
    key: String,
) -> El {
    let title = participant
        .map(|participant| active_call_participant_name(s, participant))
        .unwrap_or_else(|| fallback_title.to_owned());
    tile_view(
        t,
        &title,
        participant,
        image.map(|tile| &tile.image),
        small,
        fullscreen,
        "Camera off",
        key,
    )
}

fn self_grid_tile(
    s: &AppUiState,
    t: &WhatsAppTheme,
    call: &ActiveCallState,
    small: bool,
    fullscreen: bool,
    key: String,
) -> El {
    let participant = call.participants.iter().find(|entry| is_own(s, entry));
    let title = participant
        .map(|participant| active_call_participant_name(s, participant))
        .unwrap_or_else(|| "You".to_owned());
    tile_view(
        t,
        &title,
        participant,
        s.calls.video_local.as_ref(),
        small,
        fullscreen,
        "Camera off",
        key,
    )
}

fn grid_spacer() -> El {
    el().grow(1.0).shrink().min_w(0.0).h_full().min_h(0.0)
}

fn group_grid(
    s: &AppUiState,
    t: &WhatsAppTheme,
    call: &ActiveCallState,
    fullscreen: bool,
) -> El {
    let mut remote: Vec<&ActiveCallParticipant> = call
        .participants
        .iter()
        .filter(|participant| !is_own(s, participant))
        .collect();
    remote.sort_by_key(|participant| usize::from(tile_for_participant(s, participant).is_none()));
    if remote.len() > MAX_GROUP_TILES {
        remote.truncate(MAX_GROUP_TILES);
    }
    let mut container = el()
        .key("call-group-grid")
        .w_full()
        .gap(6.0)
        .fill(Color::BLACK.alpha(0.15));
    if fullscreen {
        container = container.grow(1.0).min_h(0.0);
    } else {
        container = container.h(240.0);
    }
    let own_visible = local_video_visible(call);
    if remote.is_empty() {
        let mut stage = el()
            .w_full()
            .h_full()
            .min_h(0.0)
            .grow(1.0)
            .radius(10.0)
            .center()
            .fill(Color::BLACK);
        stage = stage.child(peer_avatar(
            t,
            &active_call_title(s, call),
            "Waiting for participants…",
            fullscreen,
        ));
        container = container.child(stage);
        if own_visible {
            container = container.child(self_preview(s, call, fullscreen));
        }
    } else if remote.len() == 1 {
        let participant = remote[0];
        let tile = video_tile(
            s,
            t,
            Some(participant),
            &call.title,
            tile_for_participant(s, participant),
            false,
            fullscreen,
            format!("call-video-tile-{}", participant.user_id),
        );
        container = container.child(tile);
        if own_visible {
            container = container.child(self_preview(s, call, fullscreen));
        }
    } else {
        let total = remote.len() + usize::from(own_visible);
        let mut layout = col().w_full().gap(6.0).grow(1.0).min_h(0.0);
        for start in (0..total).step_by(2) {
            let mut line = row().w_full().gap(6.0).grow(1.0).min_h(0.0);
            let end = (start + 2).min(total);
            for slot in start..end {
                if let Some(participant) = remote.get(slot) {
                    line = line.child(video_tile(
                        s,
                        t,
                        Some(participant),
                        &call.title,
                        tile_for_participant(s, participant),
                        false,
                        fullscreen,
                        format!("call-video-tile-{}", participant.user_id),
                    ));
                } else {
                    line = line.child(self_grid_tile(
                        s,
                        t,
                        call,
                        false,
                        fullscreen,
                        "call-video-tile-self".into(),
                    ));
                }
            }
            if end - start == 1 {
                line = line.child(grid_spacer());
            }
            layout = layout.child(line);
        }
        container = container.child(layout);
    }
    container
}

fn group_screen_stage(
    s: &AppUiState,
    t: &WhatsAppTheme,
    call: &ActiveCallState,
    sharer: &CallScreenSharer,
    fullscreen: bool,
) -> El {
    let mut body = col()
        .key("call-group-screen-stage")
        .w_full()
        .gap(6.0)
        .child(screen_caption(s, t, sharer));
    if fullscreen {
        body = body.grow(1.0).min_h(0.0);
    }
    let participant = participant_for_sharer(call, sharer);
    let image = tile_for_sharer(s, call, sharer);
    let screen_name = active_call_user_name(s, &sharer.user_id, &sharer.name);
    let mut screen_stage = el()
        .key("call-screen-share")
        .w_full()
        .min_h(0.0)
        .radius(12.0)
        .clip_rounded(12.0)
        .center()
        .fill(Color::BLACK);
    if fullscreen {
        screen_stage = screen_stage.grow(1.0);
    } else {
        screen_stage = screen_stage.h(220.0);
    }
    if let Some(image) = image {
        screen_stage = screen_stage.child(
            el().absolute(0.0, 0.0)
                .w_full()
                .h_full()
                .pixels_fit(image.image.pixels(), SurfaceFit::Fit),
        );
    } else {
        screen_stage = screen_stage.child(peer_avatar(t, &screen_name, "Starting screen…", fullscreen));
    }
    body = body.child(screen_stage);
    let others: Vec<&ActiveCallParticipant> = call
        .participants
        .iter()
        .filter(|entry| {
            !is_own(s, entry)
                && !participant.is_some_and(|sharer_participant| {
                    sharer_participant.user_id == entry.user_id
                })
                && !entry.call_jid.as_deref().is_some_and(|jid| {
                    sharer.call_jid.as_deref() == Some(jid)
                })
        })
        .take(MAX_GROUP_TILES)
        .collect();
    let own_visible = local_video_visible(call);
    if !others.is_empty() || own_visible {
        let mut row = row().key("call-screen-others").w_full().gap(6.0).h(68.0);
        if own_visible {
            row = row.child(self_grid_tile(
                s,
                t,
                call,
                true,
                false,
                "call-screen-self".into(),
            ));
        }
        for entry in others {
            let key = format!("call-screen-other-{}", entry.user_id);
            row = row.child(video_tile(
                s,
                t,
                Some(entry),
                &call.title,
                tile_for_participant(s, entry),
                true,
                false,
                key,
            ));
        }
        body = body.child(row);
    }
    body
}

fn screen_self_row(s: &AppUiState, t: &WhatsAppTheme, call: &ActiveCallState) -> Option<El> {
    if call.remote_screen_share.is_none() || !local_video_visible(call) {
        return None;
    }
    Some(
        row().key("call-screen-self-row")
            .w_full()
            .h(68.0)
            .gap(6.0)
            .justify_end()
            .child(
                el().w(120.0)
                    .h_full()
                    .child(self_grid_tile(
                        s,
                        t,
                        call,
                        true,
                        false,
                        "call-screen-self".into(),
                    )),
            ),
    )
}

fn group_stage(
    s: &AppUiState,
    t: &WhatsAppTheme,
    call: &ActiveCallState,
    fullscreen: bool,
) -> El {
    if let Some(sharer) = &call.remote_screen_share {
        return group_screen_stage(s, t, call, sharer, fullscreen);
    }
    group_grid(s, t, call, fullscreen)
}

pub(super) fn remote_stage(
    s: &AppUiState,
    t: &WhatsAppTheme,
    call: &ActiveCallState,
    title: &str,
) -> El {
    if call.is_group {
        return group_stage(s, t, call, false);
    }
    let mut wrapper = col().key("call-video-stage-wrap").w_full().gap(6.0);
    if let Some(sharer) = &call.remote_screen_share {
        wrapper = wrapper.child(screen_caption(s, t, sharer));
    }
    let mut wrapper = wrapper.child(build_stage(s, t, call, title, false));
    if let Some(row) = screen_self_row(s, t, call) {
        wrapper = wrapper.child(row);
    }
    wrapper
}

pub(super) fn fullscreen_stage(
    s: &AppUiState,
    t: &WhatsAppTheme,
    call: &ActiveCallState,
    title: &str,
) -> El {
    if call.is_group {
        return group_stage(s, t, call, true);
    }
    let mut wrapper = col()
        .key("call-video-stage-wrap")
        .w_full()
        .gap(6.0)
        .grow(1.0)
        .min_h(0.0);
    if let Some(sharer) = &call.remote_screen_share {
        wrapper = wrapper.child(screen_caption(s, t, sharer));
    }
    let mut wrapper = wrapper.child(build_stage(s, t, call, title, true));
    if let Some(row) = screen_self_row(s, t, call) {
        wrapper = wrapper.child(row);
    }
    wrapper
}

pub(super) fn upgrade_prompt(s: &AppUiState, t: &WhatsAppTheme, call: &ActiveCallState) -> Option<El> {
    if call.video != CallVideoState::PeerRequesting {
        return None;
    }
    if s.calls.dismissed_video_prompt == call.video_prompt {
        return None;
    }
    let accept = Button::new("Turn on video")
        .variant(ButtonVariant::Submit)
        .on_press(|s: &mut AppUiState| {
            s.calls_step(CallEvent::AcceptCallVideo);
        })
        .build(&t.kit)
        .key("call-video-upgrade-accept");
    let dismiss = Button::new("Not now")
        .variant(ButtonVariant::Ghost)
        .on_press(|s: &mut AppUiState| {
            s.calls_step(CallEvent::DismissVideoPrompt);
        })
        .build(&t.kit)
        .key("call-video-upgrade-dismiss");
    Some(
        row()
            .key("call-video-upgrade-prompt")
            .w_full()
            .gap(8.0)
            .center_y()
            .padding(10.0)
            .radius(10.0)
            .fill(t.accent.alpha(0.12))
            .border(1.0, t.accent.alpha(0.30))
            .child(
                text("Start video?".to_owned())
                    .font(typo::CAPTION_STRONG)
                    .color(t.text)
                    .grow(1.0)
                    .shrink()
                    .min_w(0.0)
                    .truncate(),
            )
            .child(dismiss)
            .child(accept),
    )
}

#[derive(Clone, Copy)]
enum CameraAction {
    Start,
    Stop,
    Retry,
    Waiting,
}

fn camera_action(call: &ActiveCallState) -> Option<CameraAction> {
    if call.is_group && !call.is_video {
        return None;
    }
    if call.local_video_state.is_sharing_screen() || call.local_video_state.is_transitioning() {
        return None;
    }
    match call.video {
        CallVideoState::PeerRequesting => None,
        CallVideoState::Requesting => Some(CameraAction::Waiting),
        CallVideoState::On(_) => Some(CameraAction::Stop),
        CallVideoState::PeerOnly | CallVideoState::Off => Some(CameraAction::Start),
        CallVideoState::Failed(_) => Some(CameraAction::Retry),
    }
}

fn camera_label(action: CameraAction) -> &'static str {
    match action {
        CameraAction::Start => "Turn on camera",
        CameraAction::Stop => "Turn camera off",
        CameraAction::Retry => "Try camera again",
        CameraAction::Waiting => "Turning on camera…",
    }
}

fn on_camera_press(s: &mut AppUiState, action: CameraAction) {
    match action {
        CameraAction::Stop => {
            s.calls_step(CallEvent::StopCallVideo);
        }
        CameraAction::Start | CameraAction::Retry => {
            s.calls_step(CallEvent::StartCallVideo);
        }
        CameraAction::Waiting => {}
    }
}

pub(super) fn camera_icon_button(
    _s: &AppUiState,
    t: &WhatsAppTheme,
    call: &ActiveCallState,
) -> Option<El> {
    let action = camera_action(call)?;
    let active = matches!(action, CameraAction::Stop | CameraAction::Waiting);
    let variant = if active {
        IconButtonVariant::Submit
    } else {
        IconButtonVariant::GhostMuted
    };
    let label = camera_label(action).trim_end_matches('…').to_owned();
    let waiting = matches!(action, CameraAction::Waiting);
    let mut button = IconButton::new(&VIDEO_CALL_ICON)
        .variant(variant)
        .pressed(active)
        .label(label.clone())
        .help(label)
        .disabled(waiting);
    if !waiting {
        button = button.on_press(move |s: &mut AppUiState| {
            on_camera_press(s, action);
        });
    }
    Some(button.build(&t.kit).key("call-camera-toggle"))
}
