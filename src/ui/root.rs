use rune::{Anim, Cx, El, Key, KeyEvent, Tx, col, el, row};
use rune_kit::{IconButton, IconButtonVariant};

use crate::domain::{AppSettings, AuthPrompt, ConnectionState};
use crate::theme::WhatsAppTheme;
use crate::ui::nav_rail;
use crate::ui::state::{AppUiState, NavSection};
pub use crate::ui::nav_rail::NAV_RAIL_WIDTH;
use crate::ui::{
    active_call, calls, channels, chat, communities, composer, contacts, gallery, group_admin,
    info_drawer, labels, linking, media, menus, profile, rich_cards, search, settings, sidebar,
    starred, status, video_player,
};

pub const SIDEBAR_MIN_WIDTH: f32 = 260.0;
pub const SIDEBAR_MAX_WIDTH: f32 = 560.0;
const SIDEBAR_DEFAULT_MIN: f32 = 300.0;
const SIDEBAR_DEFAULT_MAX: f32 = 380.0;
pub const MIN_INLINE_CHAT_WIDTH: f32 = 360.0;
pub const DRAWER_MIN_WIDTH: f32 = 280.0;
pub const DRAWER_MAX_WIDTH: f32 = 560.0;
const DRAWER_OVERLAY_MARGIN: f32 = 48.0;
pub const DROP_ZONE_KEY: &str = "chat-drop-zone";

pub fn sidebar_width(preferred: Option<u32>, win_w: f32) -> f32 {
    let max = (win_w - NAV_RAIL_WIDTH - 2.0 - MIN_INLINE_CHAT_WIDTH)
        .clamp(SIDEBAR_MIN_WIDTH, SIDEBAR_MAX_WIDTH);
    match preferred {
        Some(w) => (w as f32).clamp(SIDEBAR_MIN_WIDTH, max),
        None => (win_w * 0.3)
            .clamp(SIDEBAR_DEFAULT_MIN, SIDEBAR_DEFAULT_MAX)
            .min(max),
    }
}

pub fn is_drawer_inline(preferred: Option<u32>, win_w: f32) -> bool {
    win_w
        >= NAV_RAIL_WIDTH
            + 1.0
            + sidebar_width(preferred, win_w)
            + DRAWER_MIN_WIDTH
            + 2.0
            + MIN_INLINE_CHAT_WIDTH
}

pub fn drawer_width(settings: &AppSettings, win_w: f32) -> f32 {
    let room = if is_drawer_inline(settings.sidebar_width, win_w) {
        win_w
            - NAV_RAIL_WIDTH
            - 1.0
            - sidebar_width(settings.sidebar_width, win_w)
            - 2.0
            - MIN_INLINE_CHAT_WIDTH
    } else {
        win_w - DRAWER_OVERLAY_MARGIN
    };
    let max = room.min(DRAWER_MAX_WIDTH).max(DRAWER_MIN_WIDTH.min(win_w));
    settings
        .drawer_width
        .map_or(info_drawer::DRAWER_WIDTH, |w| w as f32)
        .max(DRAWER_MIN_WIDTH)
        .min(max)
}

fn drawer_resize_handle(t: &WhatsAppTheme, current: f32, settings: &AppSettings, win_w: f32) -> El {
    let bounds = settings.clone();
    el().key("drawer-resize")
        .pin(None, Some(0.0), Some(current - 5.0), Some(0.0))
        .w(9.0)
        .role("separator")
        .label("Resize contact info")
        .help("Drag to resize, double-click to reset")
        .cursor(rune::Cursor::ResizeEw)
        .center()
        .hover_group()
        .child(
            el().w(2.0)
                .h_full()
                .fill(t.accent.alpha(0.6))
                .group_opacity(0.0, 1.0),
        )
        .on_drag(
            move |s: &mut AppUiState, d: &mut rune::Drag, _tx: &mut Tx| match d.phase {
                rune::Phase::Down => {
                    d.data = current;
                    if d.clicks == 2 {
                        settings::update_settings(s, |settings| settings.drawer_width = None);
                    }
                }
                rune::Phase::Move => {
                    let wanted = AppSettings {
                        drawer_width: Some((d.data - d.dx).round().max(0.0) as u32),
                        ..bounds.clone()
                    };
                    s.settings.drawer_width = Some(drawer_width(&wanted, win_w).round() as u32);
                }
                rune::Phase::Up => {
                    if d.dx != 0.0 {
                        settings::update_settings(s, |_| {});
                    }
                }
            },
        )
}

fn sidebar_resize_handle(t: &WhatsAppTheme, current: f32, win_w: f32) -> El {
    el().key("sidebar-resize")
        .pin(Some(NAV_RAIL_WIDTH + 1.0 + current - 4.0), Some(0.0), None, Some(0.0))
        .w(9.0)
        .role("separator")
        .label("Resize sidebar")
        .help("Drag to resize, double-click to reset")
        .cursor(rune::Cursor::ResizeEw)
        .center()
        .hover_group()
        .child(
            el().w(2.0)
                .h_full()
                .fill(t.accent.alpha(0.6))
                .group_opacity(0.0, 1.0),
        )
        .on_drag(
            move |s: &mut AppUiState, d: &mut rune::Drag, _tx: &mut Tx| match d.phase {
                rune::Phase::Down => {
                    d.data = current;
                    if d.clicks == 2 {
                        settings::update_settings(s, |settings| settings.sidebar_width = None);
                    }
                }
                rune::Phase::Move => {
                    let width = sidebar_width(Some((d.data + d.dx).round().max(0.0) as u32), win_w);
                    s.settings.sidebar_width = Some(width.round() as u32);
                }
                rune::Phase::Up => {
                    if d.dx != 0.0 {
                        settings::update_settings(s, |_| {});
                    }
                }
            },
        )
}

pub fn shows_linking(s: &AppUiState) -> bool {
    s.chats.is_empty()
        && (matches!(
            s.connection,
            ConnectionState::Unlinked | ConnectionState::Linking
        ) || !matches!(s.auth, AuthPrompt::None))
}

pub fn root_view(s: &AppUiState, cx: &mut Cx<AppUiState>) -> El {
    let t = WhatsAppTheme::resolve(s.settings.theme, cx.system_dark());
    let mut layer = Vec::new();

    let body = if shows_linking(s) {
        linking_screen(s, t, cx)
    } else {
        shell(s, t, cx, &mut layer)
    };

    settings::settings_overlay(s, t, &mut layer);
    search::quick_switcher_overlay(s, t, &mut layer);
    menus::overlays_view(s, t, cx, &mut layer);
    contacts::new_chat_overlay(s, t, &mut layer);
    starred::starred_overlay(s, t, &mut layer);
    gallery::gallery_overlay(s, t, &mut layer);
    info_drawer::overlays(s, t, &mut layer);
    gallery::security_code_overlay(s, t, &mut layer);
    let (win_w, win_h) = cx.window_size();
    media::lightbox_overlay(s, t, [win_w, win_h], &mut layer);
    video_player::video_lightbox_overlay(s, t, [win_w, win_h], &mut layer);
    rich_cards::overlays(s, t, &mut layer);
    group_admin::overlays(s, t, &mut layer);
    channels::overlays(s, t, &mut layer);
    calls::incoming_call_overlay(s, t, &mut layer);
    profile::own_profile_overlay(s, t, &mut layer);
    labels::overlays(s, t, &mut layer);
    communities::overlays(s, t, &mut layer);
    status::post_status_dialog(s, t, &mut layer);
    status::status_viewer_overlay(s, t, cx, &mut layer);
    active_call::active_call_overlay(s, t, &mut layer);
    active_call::overlays(s, t, &mut layer);

    col()
        .key("root")
        .w_full()
        .h_full()
        .min_h(0.0)
        .fill(t.chat_bg)
        .instant_changes()
        .hover_motion_within(Anim::INSTANT, Anim::INSTANT)
        .child(body)
        .children(layer)
}

fn linking_screen(s: &AppUiState, t: &WhatsAppTheme, cx: &mut Cx<AppUiState>) -> El {
    let gear = IconButton::new(&sidebar::GEAR)
        .variant(IconButtonVariant::GhostMuted)
        .label("Settings")
        .help("Settings")
        .pressed(s.settings_open)
        .on_press(|s: &mut AppUiState| s.settings_open = !s.settings_open)
        .build(&t.kit);
    col()
        .key("linking-root")
        .w_full()
        .h_full()
        .grow(1.0)
        .min_h(0.0)
        .child(linking::linking_view(s, t, cx))
        .child(
            row()
                .key("linking-settings")
                .absolute(0.0, 0.0)
                .w_full()
                .justify_end()
                .padding(14.0)
                .child(gear),
        )
}

fn shell(s: &AppUiState, t: &WhatsAppTheme, cx: &mut Cx<AppUiState>, layer: &mut Vec<El>) -> El {
    let center_key = match s.nav_section {
        NavSection::Calls => "calls-center",
        NavSection::Channels => "channel-center",
        _ => DROP_ZONE_KEY,
    };
    let center_content = match s.nav_section {
        NavSection::Communities => communities::community_detail_view(s, t, cx),
        NavSection::Status => status::status_center_view(s, t),
        NavSection::Channels => channels::channel_feed_view(s, t, cx),
        NavSection::Calls => calls::call_detail_view(s, t, cx),
        _ => chat::chat_pane_view(s, t, cx, layer),
    };
    let mut center = col()
        .key(center_key)
        .grow(1.0)
        .shrink()
        .min_w(0.0)
        .h_full()
        .min_h(0.0)
        .child(center_content);
    if s.active_chat.is_some() && s.nav_section == NavSection::Chats {
        center =
            center.on_drop_files(|s: &mut AppUiState, paths, _tx| send_dropped_files(s, paths));
    }

    let (win_w, _) = cx.window_size();
    let preferred = s.settings.sidebar_width;
    let side_w = sidebar_width(preferred, win_w);
    let sidebar_content = match s.nav_section {
        NavSection::Chats => sidebar::sidebar_view(s, t, cx),
        NavSection::Communities => communities::communities_sidebar_view(s, t, cx),
        NavSection::Status => status::status_sidebar_view(s, t, cx),
        NavSection::Channels => channels::channels_sidebar_view(s, t, cx),
        NavSection::Calls => calls::calls_sidebar_view(s, t, cx),
    };
    let mut shell = row()
        .key("shell")
        .w_full()
        .h_full()
        .grow(1.0)
        .min_h(0.0)
        .child(nav_rail::nav_rail_view(s, t, cx))
        .child(
            el().key("nav-rail-separator")
                .w(1.0)
                .h_full()
                .fill(t.separator),
        )
        .child(
            el().key("sidebar-pane")
                .w(side_w)
                .h_full()
                .min_h(0.0)
                .child(sidebar_content),
        )
        .child(el().w(1.0).h_full().fill(t.separator))
        .child(center)
        .child(sidebar_resize_handle(t, side_w, win_w));
    let drawer_inline = is_drawer_inline(preferred, win_w);
    let drawer_w = drawer_width(&s.settings, win_w);
    if let Some(drawer) = info_drawer::info_drawer_view(s, t, drawer_w) {
        let handle = drawer_resize_handle(t, drawer_w, &s.settings, win_w);
        if drawer_inline {
            shell = shell.child(drawer).child(handle);
        } else {
            layer.push(
                el().key("info-drawer-scrim")
                    .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
                    .fill(rune::Color::BLACK.alpha(0.28))
                    .on_background_press(|s: &mut AppUiState| info_drawer::close_info_drawer(s)),
            );
            layer.push(
                el().key("info-drawer-overlay")
                    .pin(None, Some(0.0), Some(0.0), Some(0.0))
                    .h_full()
                    .shadow(6.0, 24.0, rune::Color::BLACK.alpha(0.30))
                    .child(drawer),
            );
            layer.push(handle);
        }
    }
    shell
}

pub fn send_dropped_files(s: &mut AppUiState, paths: &[std::path::PathBuf]) {
    if s.active_chat.is_none() {
        return;
    }
    let files = crate::desktop::classify_dropped_files(paths);
    if files.is_empty() {
        return;
    }
    for (path, _) in files {
        composer::stage_attachment(s, path, false);
    }
}

fn toggle_settings(s: &mut AppUiState) {
    if s.settings_open {
        settings::close(s);
    } else {
        search::close_switcher(s);
        s.settings_open = true;
    }
}

fn toggle_switcher(s: &mut AppUiState) {
    if s.quick_switcher_open {
        search::close_switcher(s);
    } else {
        if s.settings_open {
            settings::close(s);
        }
        sidebar::open_quick_switcher(s);
    }
}

pub fn close_topmost_overlay(s: &mut AppUiState) -> bool {
    if s.status_viewer.is_some() {
        status::close_viewer(s);
    } else if s.status_post_dialog.is_some() {
        status::close_post_status(s);
    } else if s.incoming_call.is_some() {
        s.silence_incoming_call();
    } else if s.confirm_clear_calls {
        s.cancel_clear_call_logs();
    } else if s.call_link_dialog.is_some() {
        active_call::close_call_link_dialog(s);
    } else if communities::close_topmost_overlay(s) {
        return true;
    } else if s.own_profile_open {
        profile::close(s);
    } else if s.passcode_dialog.is_some() {
        labels::close_passcode_dialog(s);
    } else if s.chat_labels_dialog.is_some() {
        labels::close_chat_labels(s);
    } else if s.manage_labels_open {
        labels::close_manage_labels(s);
    } else if s.create_poll_dialog.is_some() {
        rich_cards::close_poll_dialog(s);
    } else if s.create_event_dialog.is_some() {
        rich_cards::close_event_dialog(s);
    } else if s.create_contact_dialog.is_some() {
        rich_cards::close_contact_dialog(s);
    } else if s.security_code.is_some() {
        gallery::close_security_code(s);
    } else if s.report_dialog.is_some() {
        s.close_report_dialog();
    } else if s.confirm_block_user.is_some() {
        s.cancel_block_contact();
    } else if s.confirm_leave_group.is_some() {
        group_admin::close_leave_group(s);
    } else if s.create_group_dialog.is_some() {
        group_admin::close_create_group(s);
    } else if s.join_group_dialog.is_some() {
        group_admin::close_join_group(s);
    } else if s.add_participants_dialog.is_some() {
        group_admin::close_add_participants(s);
    } else if s.channel_join_dialog.is_some() {
        channels::close_join_channel_dialog(s);
    } else if s.channel_editor_dialog.is_some() {
        channels::close_channel_editor(s);
    } else if s.channel_poll_dialog.is_some() {
        channels::close_channel_poll_dialog(s);
    } else if s.confirm_leave_channel.is_some() {
        channels::close_leave_channel(s);
    } else if s.confirm_delete_channel.is_some() {
        channels::close_delete_channel(s);
    } else if s.participant_menu.is_some() {
        s.participant_menu = None;
    } else if s.video_lightbox.is_some() {
        video_player::close_video_lightbox(s);
    } else if s.lightbox.is_some() {
        media::close_lightbox(s);
    } else if s.gallery.is_some() {
        gallery::close_gallery(s);
    } else if s.attach_menu_open {
        s.attach_menu_open = false;
    } else if s.new_chat_open {
        contacts::close_new_chat(s);
    } else if s.starred_open {
        starred::close_starred(s);
    } else if s.confirm_clear_chat.is_some() {
        s.cancel_clear_chat();
    } else if s.confirm_delete_chat.is_some() {
        s.confirm_delete_chat = None;
    } else if s.confirm_delete_for_everyone.is_some() {
        s.confirm_delete_for_everyone = None;
    } else if s.confirm_bulk_delete_for_everyone.is_some() {
        s.confirm_bulk_delete_for_everyone = None;
    } else if s.message_info.is_some() {
        s.close_message_info();
    } else if s.pin_picker_for.is_some() {
        s.pin_picker_for = None;
    } else if s.context_menu.is_some() {
        s.context_menu = None;
    } else if s.reaction_details_for.is_some() {
        s.close_reaction_details();
    } else if s.reaction_picker_for.is_some() {
        s.close_reaction_picker();
    } else if s.forward_dialog.is_some() {
        s.forward_dialog = None;
    } else if s.quick_switcher_open {
        search::close_switcher(s);
    } else if s.confirm_logout {
        s.confirm_logout = false;
    } else if s.settings_open {
        settings::close(s);
    } else if s.emoji_picker_open {
        s.emoji_picker_open = false;
    } else if s.cancel_voice_recording(true) {
        return true;
    } else if s.chat_search.open {
        chat::close_chat_search(s);
    } else if s.info_drawer_open {
        info_drawer::close_info_drawer(s);
    } else if s.selected_messages.is_some() {
        s.cancel_message_selection();
    } else if s.filter == crate::domain::ChatFilter::Locked && !s.locked_chats_accessible() {
        sidebar::set_filter(s, crate::domain::ChatFilter::All);
    } else if s.active_call.is_some() && s.call_expanded {
        s.call_expanded = false;
    } else {
        return composer::cancel_banner(s);
    }
    true
}

fn step_active_chat(s: &mut AppUiState, delta: isize) {
    let order = sidebar::visible_chat_indices(s);
    if order.is_empty() {
        return;
    }
    let current = s
        .active_chat
        .as_ref()
        .and_then(|active| order.iter().position(|&i| &s.chats[i].id == active));
    let next = match current {
        Some(pos) => (pos as isize + delta).clamp(0, order.len() as isize - 1) as usize,
        None => 0,
    };
    let target = s.chats[order[next]].id.clone();
    s.select_chat(target);
}

fn command_char(ev: &KeyEvent) -> Option<char> {
    match &ev.key {
        Key::Command(c) => Some(c.to_ascii_lowercase()),
        Key::Text(s) if ev.mods.cmd || ev.mods.ctrl => {
            let mut chars = s.chars();
            let first = chars.next()?;
            chars.next().is_none().then(|| first.to_ascii_lowercase())
        }
        _ => None,
    }
}

pub fn handle_global_key(s: &mut AppUiState, ev: &KeyEvent, tx: &mut Tx) -> bool {
    let handled = route_global_key(s, ev, tx);
    if handled {
        tx.instant();
    }
    handled
}

fn route_global_key(s: &mut AppUiState, ev: &KeyEvent, tx: &mut Tx) -> bool {
    let m = ev.mods;
    let primary = m.cmd || m.ctrl;

    if ev.key == Key::Escape && !primary {
        if close_topmost_overlay(s) {
            if !s.has_blocking_modal() {
                s.pending_focus_composer = true;
            }
            return true;
        }
        return false;
    }

    if s.status_viewer.is_some() && !primary && !m.alt {
        match ev.key {
            Key::Left => {
                status::viewer_prev(s);
                return true;
            }
            Key::Right => {
                status::viewer_next(s);
                return true;
            }
            _ => {}
        }
    }

    if s.lightbox.is_some() && !primary && !m.alt {
        match ev.key {
            Key::Left => {
                let _ = media::step_lightbox(s, -1);
                return true;
            }
            Key::Right => {
                let _ = media::step_lightbox(s, 1);
                return true;
            }
            _ => {}
        }
    }

    if s.video_lightbox.is_some() && !primary && !m.alt {
        match &ev.key {
            Key::Text(value) if value == " " => {
                s.toggle_video_lightbox_playback();
                return true;
            }
            _ => {}
        }
    }

    if s.has_blocking_modal() {
        return false;
    }

    if let Some(c) = command_char(ev)
        && !m.alt
    {
        match (c, m.shift) {
            ('k', false) => {
                toggle_switcher(s);
                return true;
            }
            ('n', false) => {
                contacts::open_new_chat(s);
                return true;
            }
            ('f', false) if !s.quick_switcher_open => {
                if s.active_chat.is_some() {
                    chat::open_chat_search(s, tx);
                } else {
                    tx.focus(chat::SEARCH_FOCUS_KEY, false);
                }
                return true;
            }
            (',', false) => {
                toggle_settings(s);
                return true;
            }
            (digit @ '1'..='9', false) if !s.quick_switcher_open => {
                let n = digit as usize - '1' as usize;
                let order = sidebar::visible_chat_indices(s);
                if let Some(&i) = order.get(n) {
                    let target = s.chats[i].id.clone();
                    s.select_chat(target);
                }
                return true;
            }
            ('i', true) if !s.quick_switcher_open => {
                if s.active_chat.is_some() {
                    let is_group = s.is_active_chat_group();
                    chat::toggle_info_drawer(s, is_group);
                }
                return true;
            }
            _ => {}
        }
    }

    if primary && !m.alt && !s.quick_switcher_open {
        let delta = match ev.key {
            Key::Tab if m.shift => -1,
            Key::Tab => 1,
            Key::PageUp => -1,
            Key::PageDown => 1,
            _ => 0,
        };
        if delta != 0 {
            step_active_chat(s, delta);
            return true;
        }
    }

    if m.alt && !primary && !s.quick_switcher_open {
        match ev.key {
            Key::Up => {
                step_active_chat(s, -1);
                return true;
            }
            Key::Down => {
                step_active_chat(s, 1);
                return true;
            }
            _ => {}
        }
    }

    if s.quick_switcher_open && !primary && !m.alt {
        match ev.key {
            Key::Up => {
                search::switcher_move_and_scroll(s, -1, tx);
                return true;
            }
            Key::Down => {
                search::switcher_move_and_scroll(s, 1, tx);
                return true;
            }
            Key::Enter => {
                let i = s.quick_switcher_index;
                search::switcher_choose(s, i);
                return true;
            }
            _ => {}
        }
    }

    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::{ChatId, ChatKind, ChatSummary};
    use crate::ui::state::VoiceRecordingAction;
    use rune::{Env, Mods, Runtime};

    #[test]
    fn sidebar_width_respects_preference_and_keeps_room_for_chat() {
        assert_eq!(sidebar_width(None, 1000.0), 300.0);
        assert_eq!(sidebar_width(None, 2000.0), 380.0);
        assert_eq!(sidebar_width(Some(450), 1400.0), 450.0);
        assert_eq!(sidebar_width(Some(100), 1400.0), SIDEBAR_MIN_WIDTH);
        assert_eq!(sidebar_width(Some(9000), 3000.0), SIDEBAR_MAX_WIDTH);
        assert_eq!(
            sidebar_width(Some(500), 800.0),
            800.0 - NAV_RAIL_WIDTH - 2.0 - MIN_INLINE_CHAT_WIDTH
        );
        assert_eq!(sidebar_width(Some(500), 400.0), SIDEBAR_MIN_WIDTH);
    }

    #[test]
    fn drawer_width_respects_preference_and_keeps_room_for_chat() {
        let with = |drawer_width| AppSettings {
            sidebar_width: Some(300),
            drawer_width,
            ..AppSettings::default()
        };
        assert_eq!(drawer_width(&with(None), 1600.0), info_drawer::DRAWER_WIDTH);
        assert_eq!(drawer_width(&with(Some(450)), 1600.0), 450.0);
        assert_eq!(drawer_width(&with(Some(100)), 1600.0), DRAWER_MIN_WIDTH);
        assert_eq!(drawer_width(&with(Some(9000)), 3000.0), DRAWER_MAX_WIDTH);
        assert_eq!(
            drawer_width(&with(Some(500)), 1100.0),
            1100.0 - NAV_RAIL_WIDTH - 1.0 - 300.0 - 2.0 - MIN_INLINE_CHAT_WIDTH
        );
        assert_eq!(drawer_width(&with(Some(500)), 700.0), 500.0);
        assert_eq!(drawer_width(&with(Some(500)), 200.0), 200.0);
    }

    #[test]
    fn rail_layout_math_preserves_chat_width_at_tiling_minimum() {
        assert_eq!(NAV_RAIL_WIDTH, 52.0);
        assert_eq!(sidebar_width(None, 760.0), 300.0);
        assert_eq!(
            sidebar_width(Some(500), 760.0),
            760.0 - NAV_RAIL_WIDTH - 2.0 - MIN_INLINE_CHAT_WIDTH
        );
        assert!(!is_drawer_inline(Some(300), 760.0));
        assert!(is_drawer_inline(Some(300), 1400.0));
        assert_eq!(
            drawer_width(
                &AppSettings {
                    sidebar_width: Some(300),
                    ..AppSettings::default()
                },
                1400.0
            ),
            info_drawer::DRAWER_WIDTH
        );
        let mut s = linked();
        s.active_chat = Some(ChatId::new("1@s.whatsapp.net"));
        s.has_more.insert(ChatId::new("1@s.whatsapp.net"), false);
        let mut rt = Runtime::new(s, root_view, (760.0, 520.0), Env::new(true, 1.0));
        rt.on_key = Some(handle_global_key);
        rt.frame(0.0);
        let rail = rt
            .elements()
            .into_iter()
            .find(|e| e.key.as_deref() == Some("nav-rail"))
            .expect("nav rail");
        assert_eq!(rail.rect[2], NAV_RAIL_WIDTH);
        let chat = rt
            .elements()
            .into_iter()
            .find(|e| e.key.as_deref() == Some("chat-pane"))
            .expect("chat pane");
        assert!(
            chat.rect[2] >= MIN_INLINE_CHAT_WIDTH,
            "chat pane crushed to {} px",
            chat.rect[2]
        );
    }

    #[test]
    fn nav_rail_switches_sections_and_toggles_overlays_and_profile() {
        use crate::bridge::UiCommand;
        use crate::domain::ChatFilter;
        use crate::ui::state::NavSection;
        let mut s = linked();
        s.chats[0].unread_count = 4;
        let mut rt = runtime(s);
        for key in [
            "nav-rail",
            "nav-chats",
            "nav-calls",
            "nav-status",
            "nav-channels",
            "nav-communities",
            "nav-starred",
            "nav-archived",
            "nav-settings",
            "nav-profile",
        ] {
            assert!(has(&rt, key), "missing {key}");
        }
        assert!(has(&rt, "sidebar"));
        click(&mut rt, "nav-calls");
        assert_eq!(rt.state.nav_section, NavSection::Calls);
        assert!(has(&rt, "calls-sidebar"));
        assert!(has(&rt, "calls-detail"));
        assert!(
            rt.state
                .dispatched_commands
                .contains(&UiCommand::LoadCallLogs)
        );
        click(&mut rt, "nav-chats");
        assert_eq!(rt.state.nav_section, NavSection::Chats);
        assert!(has(&rt, "sidebar"));
        click(&mut rt, "nav-archived");
        assert_eq!(rt.state.filter, ChatFilter::Archived);
        assert!(rt.state.dispatched_commands.contains(&UiCommand::LoadChats {
            filter: ChatFilter::Archived,
        }));
        click(&mut rt, "nav-chats");
        assert_eq!(rt.state.filter, ChatFilter::All);
        assert!(rt.state.dispatched_commands.contains(&UiCommand::LoadChats {
            filter: ChatFilter::All,
        }));
        click(&mut rt, "nav-channels");
        assert_eq!(rt.state.nav_section, NavSection::Channels);
        assert!(has(&rt, "channels-sidebar"));
        assert!(
            rt.state
                .dispatched_commands
                .contains(&UiCommand::LoadChannels)
        );
        click(&mut rt, "nav-status");
        assert!(has(&rt, "status-sidebar"));
        assert!(has(&rt, "status-center"));
        click(&mut rt, "nav-communities");
        assert_eq!(rt.state.nav_section, NavSection::Communities);
        assert!(has(&rt, "communities-sidebar"));
        assert!(has(&rt, "community-empty"));
        assert!(
            rt.state
                .dispatched_commands
                .contains(&UiCommand::LoadCommunities)
        );
        click(&mut rt, "nav-starred");
        assert!(rt.state.starred_open && has(&rt, "starred-dialog"));
        key(&mut rt, Key::Escape, Mods::default());
        assert!(!rt.state.starred_open);
        click(&mut rt, "nav-settings");
        assert!(rt.state.settings_open && has(&rt, "settings-content"));
        key(&mut rt, Key::Escape, Mods::default());
        assert!(!rt.state.settings_open);
        rt.state.dispatched_commands.clear();
        click(&mut rt, "nav-profile");
        assert!(rt.state.own_profile_open && has(&rt, "profile-dialog"));
        assert!(
            rt.state
                .dispatched_commands
                .contains(&UiCommand::LoadOwnProfile)
        );
        key(&mut rt, Key::Escape, Mods::default());
        assert!(!rt.state.own_profile_open);
        assert!(!has(&rt, "profile-dialog"));
    }

    #[test]
    fn profile_dialog_renders_fields_and_dispatches_saves() {
        use crate::bridge::UiCommand;
        use crate::domain::OwnProfile;
        let mut s = linked();
        let own_id = crate::domain::UserId::new("15550000000@s.whatsapp.net");
        s.own_user_id = Some(own_id.clone());
        s.own_profile = Some(OwnProfile {
            user_id: Some(own_id),
            push_name: "Alex Rivera".into(),
            about: Some("Building calm software".into()),
            about_emoji: Some("✨".into()),
            about_expires_at: None,
            username: Some("alexrivera".into()),
            phone: Some("15550000000".into()),
            avatar_path: None,
        });
        let mut rt = runtime(s);
        rt.update(|s, _| s.open_own_profile());
        settle(&mut rt);
        for key in [
            "profile-dialog",
            "profile-avatar",
            "profile-change-photo",
            "profile-remove-photo",
            "profile-name-input",
            "profile-name-save",
            "profile-about-input",
            "profile-emoji-input",
            "profile-duration",
            "profile-about-save",
            "profile-about-clear",
            "profile-phone",
            "profile-username",
        ] {
            assert!(has(&rt, key), "missing {key}");
        }
        rt.state.dispatched_commands.clear();
        rt.update(|s, _| {
            s.own_profile_name_input = rune::TextEdit::new("  Alex Updated  ");
        });
        settle(&mut rt);
        click(&mut rt, "profile-name-save");
        assert_eq!(
            rt.state.dispatched_commands.last(),
            Some(&UiCommand::SetOwnPushName {
                name: "Alex Updated".into(),
            })
        );
        rt.update(|s, _| {
            s.own_profile_about_input = rune::TextEdit::new("New status");
            s.own_profile_emoji_input = rune::TextEdit::new("🔥");
        });
        settle(&mut rt);
        click(&mut rt, "profile-duration/segment1");
        assert_eq!(
            rt.state.own_profile_duration,
            crate::domain::TextStatusDuration::Hours24
        );
        click(&mut rt, "profile-about-save");
        assert_eq!(
            rt.state.dispatched_commands.last(),
            Some(&UiCommand::SetOwnTextStatus {
                text: "New status".into(),
                emoji: Some("🔥".into()),
                duration_secs: Some(86_400),
            })
        );
        click(&mut rt, "profile-about-clear");
        assert_eq!(
            rt.state.dispatched_commands.last(),
            Some(&UiCommand::ClearOwnTextStatus)
        );
        key(&mut rt, Key::Escape, Mods::default());
        assert!(!rt.state.own_profile_open);
    }

    fn chat(id: &str, title: &str) -> ChatSummary {
        ChatSummary {
            id: ChatId::new(id),
            kind: ChatKind::Direct,
            title: title.into(),
            avatar_path: None,
            initials: title[..1].into(),
            last_message_preview: "hi".into(),
            last_sender: None,
            last_media: None,
            last_message_ts: 1_700_000_000,
            last_message_outgoing: false,
            last_receipt: None,
            unread_count: 0,
            pinned: false,
            muted_until: None,
            archived: false,
            typing_users: Vec::new(),
            ephemeral_expiration: 0,
            pinned_message_id: None,
            pinned_until: None,
            favorite: false,
            locked: false,
            label_ids: Vec::new(),
        }
    }

    fn linked() -> AppUiState {
        let mut s = AppUiState {
            connection: ConnectionState::Connected,
            ..AppUiState::default()
        };
        s.chats = vec![
            chat("1@s.whatsapp.net", "Ada"),
            chat("2@s.whatsapp.net", "Bob"),
        ];
        s
    }

    fn key(rt: &mut Runtime<AppUiState>, key: Key, mods: Mods) {
        rt.key(KeyEvent { key, mods });
        rt.frame(1.0 / 60.0);
    }

    fn ctrl() -> Mods {
        Mods {
            cmd: true,
            ctrl: true,
            ..Mods::default()
        }
    }

    fn runtime(s: AppUiState) -> Runtime<AppUiState> {
        let mut rt = Runtime::new(s, root_view, (1200.0, 800.0), Env::new(true, 1.0));
        rt.on_key = Some(handle_global_key);
        rt.frame(0.0);
        rt
    }

    fn has(rt: &Runtime<AppUiState>, k: &str) -> bool {
        rt.elements().iter().any(|e| e.key.as_deref() == Some(k))
    }

    #[test]
    fn message_pin_keep_and_disappearing_controls_dispatch_commands() {
        use crate::bridge::UiCommand;
        use crate::domain::{MessageId, MessageItem, MessageKind, ReceiptState, UserId};
        let mut s = linked();
        let chat_id = ChatId::new("1@s.whatsapp.net");
        s.active_chat = Some(chat_id.clone());
        s.has_more.insert(chat_id.clone(), false);
        s.messages.insert(
            chat_id.clone(),
            vec![MessageItem {
                id: MessageId::new("m1"),
                chat_id: chat_id.clone(),
                sender_id: UserId::new(chat_id.as_str()),
                sender_name: "Ada".into(),
                outgoing: false,
                timestamp: 1_000,
                kind: MessageKind::Text("hello".into()),
                reply_to: None,
                reactions: Vec::new(),
                receipt: ReceiptState::Read,
                edited: false,
                deleted: false,
                starred: false,
                forwarded: false,
                mentions: Vec::new(),
                view_once: false,
                view_once_opened: false,
                kept: false,
                ephemeral_expiration: 86_400,
                link_preview: None,
            }],
        );
        s.context_menu = Some(crate::ui::state::ContextMenuState {
            target: crate::ui::state::ContextMenuTarget::Message {
                chat_id: chat_id.clone(),
                message_id: MessageId::new("m1"),
            },
            at: rune::PointerPress { x: 100.0, y: 100.0 },
        });
        let mut rt = runtime(s);
        click_suffix(&mut rt, "ctx-pin-message");
        assert!(has(&rt, "pin-message-dialog-dialog"));
        click(&mut rt, "pin-duration-24h");
        assert!(rt.state.dispatched_commands.contains(&UiCommand::PinMessage {
            chat: chat_id.clone(),
            message_id: MessageId::new("m1"),
            duration_secs: 86_400,
        }));
        assert_eq!(
            rt.state.chats[0].pinned_message_id,
            Some(MessageId::new("m1"))
        );
        assert!(has(&rt, "chat/pinned"));

        rt.update(|s, _| {
            s.context_menu = Some(crate::ui::state::ContextMenuState {
                target: crate::ui::state::ContextMenuTarget::Message {
                    chat_id: ChatId::new("1@s.whatsapp.net"),
                    message_id: MessageId::new("m1"),
                },
                at: rune::PointerPress { x: 100.0, y: 100.0 },
            });
        });
        settle(&mut rt);
        click_suffix(&mut rt, "ctx-keep");
        assert!(rt.state.dispatched_commands.contains(&UiCommand::KeepMessage {
            chat: chat_id.clone(),
            message_id: MessageId::new("m1"),
            keep: true,
        }));
        assert!(rt.state.message(&chat_id, &MessageId::new("m1")).unwrap().kept);

        rt.update(|s, _| {
            s.info_drawer_open = true;
        });
        settle(&mut rt);
        assert!(has(&rt, "info-disappearing"));
        click(&mut rt, "info-ephemeral-7d");
        assert!(rt.state.dispatched_commands.contains(
            &UiCommand::SetDisappearingTimer {
                chat: chat_id.clone(),
                duration_secs: 604_800,
            }
        ));
        assert_eq!(
            rt.state.chats[0].ephemeral_expiration,
            604_800
        );
    }

    fn settle(rt: &mut Runtime<AppUiState>) {
        for _ in 0..20 {
            rt.frame(1.0 / 60.0);
        }
    }

    fn click(rt: &mut Runtime<AppUiState>, key: &str) {
        rt.click(key);
        settle(rt);
    }

    fn click_suffix(rt: &mut Runtime<AppUiState>, suffix: &str) {
        let key = rt
            .elements()
            .into_iter()
            .filter(|e| !e.exiting)
            .filter_map(|e| e.key)
            .find(|k| k.ends_with(suffix))
            .unwrap_or_else(|| panic!("no element ending in {suffix}"));
        click(rt, &key);
    }

    #[test]
    fn dropped_files_stage_and_submit_media_to_the_active_chat() {
        let mut s = linked();
        s.active_chat = Some(ChatId::new("1@s.whatsapp.net"));
        send_dropped_files(&mut s, &["a.png".into(), "b.pdf".into(), "c.mkv".into()]);
        assert!(s.dispatched_commands.is_empty());
        assert_eq!(s.pending_attachments.len(), 3);
        s.composer_draft = rune::TextEdit::new("check these");
        assert!(composer::submit_composer(&mut s));
        assert!(s.pending_attachments.is_empty());
        let kinds: Vec<_> = s
            .dispatched_commands
            .iter()
            .filter_map(|c| match c {
                crate::bridge::UiCommand::SendMedia { kind, .. } => Some(*kind),
                _ => None,
            })
            .collect();
        use crate::bridge::OutgoingMediaKind::*;
        assert_eq!(kinds, [Image, Document, Video]);
        let captions: Vec<_> = s
            .dispatched_commands
            .iter()
            .filter_map(|c| match c {
                crate::bridge::UiCommand::SendMedia { caption, .. } => Some(caption.clone()),
                _ => None,
            })
            .collect();
        assert_eq!(captions, [Some("check these".into()), None, None]);
    }

    #[test]
    fn narrow_window_overlays_info_drawer_without_crushing_chat() {
        let mut s = linked();
        s.active_chat = Some(ChatId::new("1@s.whatsapp.net"));
        s.info_drawer_open = true;
        let mut rt = Runtime::new(s, root_view, (760.0, 520.0), Env::new(true, 1.0));
        rt.on_key = Some(handle_global_key);
        rt.frame(0.0);

        assert!(has(&rt, "info-drawer-overlay"));
        assert!(has(&rt, "info-drawer"));
        let chat_pane = rt
            .elements()
            .into_iter()
            .find(|e| e.key.as_deref() == Some("chat-pane"))
            .expect("chat pane");
        assert!(
            chat_pane.rect[2] >= 360.0,
            "chat pane crushed to {} px",
            chat_pane.rect[2]
        );
    }

    #[test]
    fn escape_dismisses_creation_dialogs_and_attach_menu() {
        let mut s = linked();
        s.active_chat = Some(ChatId::new("1@s.whatsapp.net"));
        s.attach_menu_open = true;
        assert!(close_topmost_overlay(&mut s));
        assert!(!s.attach_menu_open);

        rich_cards::open_poll_dialog(&mut s);
        assert!(s.create_poll_dialog.is_some());
        assert!(close_topmost_overlay(&mut s));
        assert!(s.create_poll_dialog.is_none());

        rich_cards::open_event_dialog(&mut s);
        assert!(s.create_event_dialog.is_some());
        assert!(close_topmost_overlay(&mut s));
        assert!(s.create_event_dialog.is_none());

        rich_cards::open_contact_dialog(&mut s);
        assert!(s.create_contact_dialog.is_some());
        assert!(close_topmost_overlay(&mut s));
        assert!(s.create_contact_dialog.is_none());
    }

    #[test]
    fn escape_closes_group_admin_dialogs_menus_and_confirmation() {
        use crate::domain::UserId;
        use crate::ui::state::{
            AddParticipantsDialogState, CreateGroupDialogState, JoinGroupDialogState,
        };
        let mut s = linked();
        let group = ChatId::new("120363025@g.us");
        s.create_group_dialog = Some(CreateGroupDialogState {
            name: rune::TextEdit::default(),
            query: rune::TextEdit::default(),
            avatar_path: None,
            selected: std::collections::HashSet::new(),
        });
        assert!(close_topmost_overlay(&mut s));
        assert!(s.create_group_dialog.is_none());

        s.join_group_dialog = Some(JoinGroupDialogState {
            input: rune::TextEdit::default(),
        });
        assert!(close_topmost_overlay(&mut s));
        assert!(s.join_group_dialog.is_none());

        s.add_participants_dialog = Some(AddParticipantsDialogState {
            chat: group.clone(),
            query: rune::TextEdit::default(),
            selected: std::collections::HashSet::new(),
        });
        assert!(close_topmost_overlay(&mut s));
        assert!(s.add_participants_dialog.is_none());

        s.participant_menu = Some((group.clone(), UserId::new("1@s.whatsapp.net")));
        assert!(close_topmost_overlay(&mut s));
        assert!(s.participant_menu.is_none());

        s.confirm_leave_group = Some(group);
        assert!(close_topmost_overlay(&mut s));
        assert!(s.confirm_leave_group.is_none());
        assert!(!s.has_blocking_modal());
    }

    #[test]
    fn command_key_shortcuts_and_modal_guards_and_escape_priority() {
        let mut rt = runtime(linked());
        key(&mut rt, Key::Command('k'), ctrl());
        assert!(rt.state.quick_switcher_open);
        key(&mut rt, Key::Escape, Mods::default());
        assert!(!rt.state.quick_switcher_open);

        rt.update(|s, _| {
            s.active_chat = Some(ChatId::new("1@s.whatsapp.net"));
            s.settings_open = true;
            s.confirm_logout = true;
        });
        rt.frame(0.0);
        key(&mut rt, Key::Command('f'), ctrl());
        key(&mut rt, Key::Command('k'), ctrl());
        assert!(!rt.state.chat_search.open);
        assert!(!rt.state.quick_switcher_open);

        rt.update(|s, tx| {
            let esc = KeyEvent {
                key: Key::Escape,
                mods: Mods::default(),
            };
            assert!(handle_global_key(s, &esc, tx));
            assert!(!s.confirm_logout);
            assert!(s.settings_open);
            assert!(handle_global_key(s, &esc, tx));
            assert!(!s.settings_open);
        });
        rt.frame(0.0);

        rt.update(|s, _| {
            s.recording_voice = true;
        });
        rt.frame(0.0);
        key(&mut rt, Key::Escape, Mods::default());
        assert!(!rt.state.recording_voice);
        assert_eq!(
            rt.state.voice_recording_action,
            VoiceRecordingAction::Cancel
        );

        rt.update(|s, _| {
            composer::stage_attachment(s, std::path::PathBuf::from("pic.png"), false);
            s.editing_message = Some((
                ChatId::new("1@s.whatsapp.net"),
                crate::domain::MessageId::new("m1"),
            ));
            s.stashed_draft_for_edit = Some("draft".into());
        });
        assert!(close_topmost_overlay(&mut rt.state));
        assert!(rt.state.editing_message.is_none());
        assert_eq!(rt.state.composer_draft.text, "draft");
        assert_eq!(rt.state.pending_attachments.len(), 1);
        assert!(close_topmost_overlay(&mut rt.state));
        assert!(rt.state.pending_attachments.is_empty());
    }

    fn status_group(
        id: &str,
        name: &str,
        viewed: [bool; 2],
        muted: bool,
    ) -> crate::domain::StatusAuthorGroup {
        use crate::domain::{StatusAuthorGroup, StatusContent, StatusItem, UserId};
        let author = UserId::new(id);
        let items = viewed
            .iter()
            .enumerate()
            .map(|(index, viewed)| StatusItem {
                id: crate::domain::MessageId::new(format!("{id}-{index}")),
                author: author.clone(),
                author_name: name.into(),
                wire_author: Some(id.into()),
                outgoing: false,
                timestamp: 1_700_000_000 + index as i64 * 60,
                content: StatusContent::Text {
                    text: format!("Status {index}"),
                    background_argb: 0xFF1E6E4F,
                    font: 0,
                },
                viewed: *viewed,
                raw_proto: None,
            })
            .collect::<Vec<_>>();
        let unviewed_count = items.iter().filter(|item| !item.viewed).count();
        let latest_timestamp = items
            .iter()
            .map(|item| item.timestamp)
            .max()
            .unwrap_or(0);
        StatusAuthorGroup {
            author,
            author_name: name.into(),
            avatar_path: None,
            is_own: false,
            muted,
            items,
            latest_timestamp,
            unviewed_count,
        }
    }

    #[test]
    fn status_viewer_navigates_reacts_replies_mutes_and_escape_closes() {
        use crate::bridge::UiCommand;
        use crate::domain::{MessageId, UserId};
        let mut s = linked();
        s.statuses = vec![
            status_group("1@s.whatsapp.net", "Ada", [false, false], false),
            status_group("2@s.whatsapp.net", "Bob", [true, true], false),
        ];
        s.statuses_loaded = true;
        let mut rt = runtime(s);
        assert!(has(&rt, "nav-status-dot"));
        click(&mut rt, "nav-status");
        assert!(has(&rt, "status-sidebar"));
        assert!(has(&rt, "status-center"));
        assert!(has(&rt, "status-section-recent"));
        assert!(has(&rt, "status-section-viewed"));
        assert!(has(&rt, "status-row-1@s.whatsapp.net"));
        assert!(has(&rt, "status-row-2@s.whatsapp.net"));
        assert!(has(&rt, "status-own"));
        click(&mut rt, "status-row-1@s.whatsapp.net");
        assert!(has(&rt, "status-viewer"));
        assert!(has(&rt, "status-progress"));
        assert_eq!(rt.state.status_viewer.as_ref().unwrap().item_index, 0);
        assert!(rt.state.dispatched_commands.contains(&UiCommand::MarkStatusViewed {
            id: MessageId::new("1@s.whatsapp.net-0"),
            author: UserId::new("1@s.whatsapp.net"),
        }));
        key(&mut rt, Key::Right, Mods::default());
        assert_eq!(rt.state.status_viewer.as_ref().unwrap().item_index, 1);
        assert!(rt.state.dispatched_commands.contains(&UiCommand::MarkStatusViewed {
            id: MessageId::new("1@s.whatsapp.net-1"),
            author: UserId::new("1@s.whatsapp.net"),
        }));
        assert_eq!(rt.state.statuses[0].unviewed_count, 0);
        assert!(!has(&rt, "nav-status-dot"));
        click(&mut rt, "status-react-1");
        assert!(rt.state.dispatched_commands.contains(&UiCommand::ReactToStatus {
            id: MessageId::new("1@s.whatsapp.net-1"),
            author: UserId::new("1@s.whatsapp.net"),
            emoji: "😂".into(),
        }));
        rt.update(|s, _| {
            s.status_viewer.as_mut().unwrap().reply_input = rune::TextEdit::new("Nice one");
        });
        settle(&mut rt);
        click(&mut rt, "status-reply-send");
        assert!(rt.state.dispatched_commands.contains(&UiCommand::ReplyToStatus {
            id: MessageId::new("1@s.whatsapp.net-1"),
            author: UserId::new("1@s.whatsapp.net"),
            text: "Nice one".into(),
        }));
        click(&mut rt, "status-mute-toggle");
        assert!(rt.state.dispatched_commands.contains(&UiCommand::SetStatusMuted {
            user: UserId::new("1@s.whatsapp.net"),
            muted: true,
        }));
        assert!(rt.state.statuses[0].muted);
        click(&mut rt, "status-pause-toggle");
        assert!(rt.state.status_viewer.as_ref().unwrap().paused);
        click(&mut rt, "status-pause-toggle");
        assert!(!rt.state.status_viewer.as_ref().unwrap().paused);
        key(&mut rt, Key::Right, Mods::default());
        assert_eq!(
            rt.state.status_viewer.as_ref().unwrap().author,
            UserId::new("2@s.whatsapp.net")
        );
        key(&mut rt, Key::Left, Mods::default());
        assert_eq!(
            rt.state.status_viewer.as_ref().unwrap().author,
            UserId::new("1@s.whatsapp.net")
        );
        assert_eq!(rt.state.status_viewer.as_ref().unwrap().item_index, 1);
        key(&mut rt, Key::Escape, Mods::default());
        assert!(rt.state.status_viewer.is_none());
        assert!(!has(&rt, "status-viewer"));
    }

    #[test]
    fn status_post_dialog_dispatches_text_and_media_posts_and_escape_closes() {
        use crate::bridge::UiCommand;
        use crate::ui::status::STATUS_COLORS;
        let mut rt = runtime(linked());
        click(&mut rt, "nav-status");
        click(&mut rt, "status-center-post");
        assert!(has(&rt, "status-post-dialog"));
        for key in [
            "status-tab-text",
            "status-tab-media",
            "status-post-text",
            "status-color-0",
            "status-color-7",
            "status-font-0",
            "status-font-4",
            "status-post-submit",
        ] {
            assert!(has(&rt, key), "missing {key}");
        }
        rt.update(|s, _| {
            s.status_post_dialog.as_mut().unwrap().text_input = rune::TextEdit::new("Hello world");
        });
        settle(&mut rt);
        click(&mut rt, "status-color-2");
        click(&mut rt, "status-font-1");
        click(&mut rt, "status-post-submit");
        assert!(rt.state.status_post_dialog.is_none());
        assert!(rt.state.dispatched_commands.contains(&UiCommand::PostTextStatus {
            text: "Hello world".into(),
            background_argb: STATUS_COLORS[2],
            font: 6,
        }));

        rt.state.dispatched_commands.clear();
        click(&mut rt, "status-center-post");
        click(&mut rt, "status-tab-media");
        assert!(has(&rt, "status-choose-media"));
        assert!(has(&rt, "status-media-filename"));
        assert!(has(&rt, "status-caption-input"));
        rt.update(|s, _| {
            let dialog = s.status_post_dialog.as_mut().unwrap();
            dialog.media_path = Some(std::path::PathBuf::from("/tmp/photo.jpg"));
            dialog.caption_input = rune::TextEdit::new("A caption");
        });
        settle(&mut rt);
        click(&mut rt, "status-post-submit");
        assert!(rt.state.status_post_dialog.is_none());
        assert!(rt.state.dispatched_commands.contains(&UiCommand::PostMediaStatus {
            path: std::path::PathBuf::from("/tmp/photo.jpg"),
            caption: Some("A caption".into()),
        }));

        rt.state.dispatched_commands.clear();
        click(&mut rt, "status-center-post");
        click(&mut rt, "status-post-submit");
        assert!(rt.state.status_post_dialog.is_some());
        assert!(rt.state.dispatched_commands.is_empty());
        key(&mut rt, Key::Escape, Mods::default());
        assert!(rt.state.status_post_dialog.is_none());
    }

    #[test]
    fn escape_closes_channel_dialogs_and_confirmations() {
        let mut s = linked();
        crate::ui::channels::open_join_channel_dialog(&mut s);
        assert!(s.channel_join_dialog.is_some());
        assert!(close_topmost_overlay(&mut s));
        assert!(s.channel_join_dialog.is_none());

        crate::ui::channels::open_create_channel_dialog(&mut s);
        assert!(s.channel_editor_dialog.is_some());
        assert!(close_topmost_overlay(&mut s));
        assert!(s.channel_editor_dialog.is_none());

        s.selected_channel = Some(ChatId::new("120363000000000001@newsletter"));
        crate::ui::channels::open_channel_poll_dialog(&mut s);
        assert!(s.channel_poll_dialog.is_some());
        assert!(close_topmost_overlay(&mut s));
        assert!(s.channel_poll_dialog.is_none());

        let channel = ChatId::new("120363000000000001@newsletter");
        s.confirm_leave_channel = Some(channel.clone());
        assert!(close_topmost_overlay(&mut s));
        assert!(s.confirm_leave_channel.is_none());
        assert!(!s.has_blocking_modal());

        s.confirm_delete_channel = Some(channel);
        assert!(close_topmost_overlay(&mut s));
        assert!(s.confirm_delete_channel.is_none());
        assert!(!s.has_blocking_modal());
    }

    #[test]
    fn video_lightbox_space_toggles_and_escape_stops_playback() {
        use crate::domain::{
            MediaMeta, MediaStatus, MessageId, MessageItem, MessageKind, ReceiptState, UserId,
        };
        use crate::media::DecodedFrame;
        use crate::ui::state::VideoLightboxState;
        let mut s = linked();
        let chat_id = ChatId::new("1@s.whatsapp.net");
        s.active_chat = Some(chat_id.clone());
        s.has_more.insert(chat_id.clone(), false);
        let path = std::path::PathBuf::from("clip.mp4");
        let msg = MessageItem {
            id: MessageId::new("vid"),
            chat_id: chat_id.clone(),
            sender_id: UserId::new(chat_id.as_str()),
            sender_name: "Ada".into(),
            outgoing: false,
            timestamp: 1_000,
            kind: MessageKind::Video {
                media: MediaMeta {
                    mime_type: "video/mp4".into(),
                    local_path: Some(path.clone()),
                    status: MediaStatus::Ready,
                    ..MediaMeta::default()
                },
                caption: Some("Clip".into()),
                duration_secs: Some(2),
                gif_playback: false,
            },
            reply_to: None,
            reactions: Vec::new(),
            receipt: ReceiptState::Read,
            edited: false,
            deleted: false,
            starred: false,
            forwarded: false,
            mentions: Vec::new(),
            view_once: false,
            view_once_opened: false,
            kept: false,
            ephemeral_expiration: 0,
            link_preview: None,
        };
        s.messages.insert(chat_id.clone(), vec![msg.clone()]);
        let frame = DecodedFrame {
            width: 2,
            height: 2,
            rgba: vec![200; 16],
            delay_secs: 0.5,
        };
        s.video_playback
            .load_decoded(
                chat_id.clone(),
                msg.id.clone(),
                path.clone(),
                false,
                vec![frame.clone(), frame],
                None,
            )
            .unwrap();
        s.video_playback.set_muted(false);
        s.video_playback.play();
        s.open_video_lightbox(VideoLightboxState::for_message(&msg, path));
        let mut rt = runtime(s);
        assert!(has(&rt, "video-lightbox"));
        assert!(has(&rt, "video-lb-toggle"));
        assert!(has(&rt, "video-lb-seek"));
        assert!(has(&rt, "video-lb-mute"));
        assert!(has(&rt, "video-lb-save"));
        assert!(has(&rt, "video-lb-open"));
        assert!(has(&rt, "video-lb-close"));
        assert!(rt.state.video_playback.is_playing());
        key(&mut rt, Key::Text(" ".into()), Mods::default());
        assert!(!rt.state.video_playback.is_playing());
        key(&mut rt, Key::Text(" ".into()), Mods::default());
        assert!(rt.state.video_playback.is_playing());
        key(&mut rt, Key::Escape, Mods::default());
        assert!(rt.state.video_lightbox.is_none());
        assert!(!has(&rt, "video-lightbox"));
        assert_eq!(rt.state.video_playback.status(), None);
    }
}
