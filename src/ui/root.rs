use rune::{Anim, Cx, El, Key, KeyEvent, Tx, col, el, row};
use rune_kit::{IconButton, IconButtonVariant};

use crate::domain::{AppSettings, AuthPrompt, ConnectionState};
use crate::theme::WhatsAppTheme;
use crate::ui::nav_rail;
pub use crate::ui::nav_rail::NAV_RAIL_WIDTH;
use crate::ui::state::{
    AppUiState, CallEvent, CallViewMode, ComposerEvent, NavSection, SettingsEvent,
};
use crate::ui::{
    active_call, camera, calls, channels, chat, communities, composer, contacts, export, gallery,
    global_media, group_admin, info_drawer, labels, linking, media, media_actions, menus, profile,
    rich_cards, search, settings, sidebar, starred, status, storage, video_player,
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
pub(crate) const SHELL_HOST_KEY: &str = "shell-host";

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
        .pin(
            Some(NAV_RAIL_WIDTH + 1.0 + current - 4.0),
            Some(0.0),
            None,
            Some(0.0),
        )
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
    s.chat_list.chats.is_empty()
        && (matches!(
            s.session.connection,
            ConnectionState::Unlinked | ConnectionState::Linking
        ) || !matches!(s.session.auth, AuthPrompt::None))
}

pub fn root_view(s: &AppUiState, cx: &mut Cx<AppUiState>) -> El {
    crate::ui::typo::apply_system_text_scale(cx);
    let t = WhatsAppTheme::resolve_env(
        s.settings.theme,
        cx.system_dark(),
        cx.system_increased_contrast(),
    );
    let mut layer = Vec::new();

    let body = if shows_linking(s) {
        linking_screen(s, t, cx)
    } else {
        shell(s, t, cx, &mut layer)
    };

    settings::settings_overlay(s, t, &mut layer);
    camera::camera_overlay(s, t, &mut layer);
    export::export_overlay(s, t, &mut layer);
    menus::overlays_view(s, t, cx, &mut layer);
    storage::storage_overlay(s, t, &mut layer);
    search::quick_switcher_overlay(s, t, &mut layer);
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
    status::status_viewers_overlay(s, t, &mut layer);
    active_call::active_call_overlay(s, t, &mut layer);
    active_call::overlays(s, t, &mut layer);
    let mut toast_layer = Vec::new();
    menus::toast_overlay(s, t, &mut toast_layer);
    let mut incoming_layer = Vec::new();
    calls::incoming_call_alert_overlay(s, t, &mut incoming_layer);

    let mut host = col()
        .key(SHELL_HOST_KEY)
        .w_full()
        .h_full()
        .min_h(0.0)
        .child(body);
    for overlay in layer {
        host = host.child(scope_modals(overlay));
    }

    let mut root = col()
        .key("root")
        .w_full()
        .h_full()
        .min_h(0.0)
        .fill(t.chat_bg)
        .instant_changes()
        .hover_motion_within(Anim::INSTANT, Anim::INSTANT)
        .child(host);
    for overlay in incoming_layer {
        root = root.child(scope_modals(overlay));
    }
    root.children(toast_layer)
}

fn scope_modals(el: El) -> El {
    let mut el = el.modal_scope(SHELL_HOST_KEY);
    let children = std::mem::take(&mut el.children);
    el.children = children.into_iter().map(scope_modals).collect();
    el
}

pub(crate) fn close_transient_popovers(s: &mut AppUiState) {
    s.dialogs.context_menu.close();
    s.dialogs.pin_picker_for.close();
    s.groups.participant_menu.close();
    if s.composer.attach_menu.is_open() {
        s.composer_step(ComposerEvent::CloseAttachMenu);
    }
    if s.composer.emoji_picker.is_open() {
        s.composer_step(ComposerEvent::CloseEmojiPicker);
    }
    if s.composer.reaction.has_picker() {
        s.close_reaction_picker();
    }
    if s.composer.reaction.has_details() {
        s.close_reaction_details();
    }
}

fn linking_screen(s: &AppUiState, t: &WhatsAppTheme, cx: &mut Cx<AppUiState>) -> El {
    let gear = IconButton::new(&sidebar::GEAR)
        .variant(IconButtonVariant::GhostMuted)
        .label("Settings")
        .help("Settings")
        .pressed(s.settings_ui.is_open())
        .on_press(|s: &mut AppUiState| {
            if !s.settings_ui.is_open() {
                close_transient_popovers(s);
            }
            s.settings_step(SettingsEvent::ToggleOpen);
        })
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
    let center_key = match s.chat_list.nav_section {
        NavSection::Calls => "calls-center",
        NavSection::Channels => "channel-center",
        NavSection::Media => "media-center",
        _ => DROP_ZONE_KEY,
    };
    let center_content = match s.chat_list.nav_section {
        NavSection::Communities => communities::community_detail_view(s, t, cx),
        NavSection::Status => status::status_center_view(s, t),
        NavSection::Channels => channels::channel_feed_view(s, t, cx),
        NavSection::Calls => calls::call_detail_view(s, t, cx),
        NavSection::Media => global_media::global_media_view(s, t, cx),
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
    if s.chat.active_chat.is_some() && s.chat_list.nav_section == NavSection::Chats {
        center =
            center.on_drop_files(|s: &mut AppUiState, paths, _tx| send_dropped_files(s, paths));
    }

    let (win_w, _) = cx.window_size();
    let preferred = s.settings.sidebar_width;
    let side_w = sidebar_width(preferred, win_w);
    let sidebar_content = match s.chat_list.nav_section {
        NavSection::Chats => sidebar::sidebar_view(s, t, cx),
        NavSection::Communities => communities::communities_sidebar_view(s, t, cx),
        NavSection::Status => status::status_sidebar_view(s, t, cx),
        NavSection::Channels => channels::channels_sidebar_view(s, t, cx),
        NavSection::Calls => calls::calls_sidebar_view(s, t, cx),
        NavSection::Media => global_media::media_sidebar_view(s, t),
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
    if s.chat.active_chat.is_none() {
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
    if s.settings_ui.is_open() {
        settings::close(s);
    } else {
        close_transient_popovers(s);
        search::close_switcher(s);
        s.settings_step(SettingsEvent::Open);
    }
}

fn toggle_switcher(s: &mut AppUiState) {
    if s.search.quick_switcher.is_open() {
        search::close_switcher(s);
    } else {
        if s.settings_ui.is_open() {
            settings::close(s);
        }
        sidebar::open_quick_switcher(s);
    }
}

pub fn close_topmost_overlay(s: &mut AppUiState) -> bool {
    if s.calls.active.is_fullscreen() {
        s.calls_step(CallEvent::SetViewMode(CallViewMode::Expanded));
    } else if s.settings_ui.privacy_exceptions_dialog.is_some() {
        s.close_privacy_exceptions();
    } else if s.status.status_viewers_dialog.is_some() {
        s.close_status_viewers();
    } else if s.status.status_viewer.is_some() {
        status::close_viewer(s);
    } else if s.status.status_post_dialog.is_some() {
        status::close_post_status(s);
    } else if s.calls.incoming.is_ringing() {
        s.silence_incoming_call();
    } else if s.calls.confirm_clear.is_open() {
        s.cancel_clear_call_logs();
    } else if s.calls.link_dialog.is_open() {
        active_call::close_call_link_dialog(s);
    } else if communities::close_topmost_overlay(s) {
        return true;
    } else if s.profile.panel.is_open() {
        profile::close(s);
    } else if s.labels.passcode_dialog.is_some() {
        labels::close_passcode_dialog(s);
    } else if s.labels.chat_labels_dialog.is_some() {
        labels::close_chat_labels(s);
    } else if s.labels.message_labels_dialog.is_some() {
        labels::close_message_labels(s);
    } else if s.labels.manage.is_open() {
        labels::close_manage_labels(s);
    } else if s.composer.create_poll_dialog.is_some() {
        rich_cards::close_poll_dialog(s);
    } else if s.composer.create_event_dialog.is_some() {
        rich_cards::close_event_dialog(s);
    } else if s.composer.create_contact_dialog.is_some() {
        rich_cards::close_contact_dialog(s);
    } else if s.composer.create_location_dialog.is_some() {
        rich_cards::close_location_dialog(s);
    } else if s.camera.is_open() {
        camera::close_camera(s);
    } else if s.export.is_open() {
        s.cancel_export_dialog();
    } else if s.storage.is_confirming() {
        s.storage_cancel_confirm();
    } else if s.storage.is_open() {
        s.close_storage();
    } else if s.media_view.confirm_delete.is_open()
        || s.media
            .gallery
            .state()
            .is_some_and(|gallery| gallery.confirm_delete.is_open())
    {
        if s.media_view.confirm_delete.is_open() {
            s.media_view_step(crate::ui::state::GlobalMediaEvent::CancelDelete);
        }
        if s.media
            .gallery
            .state()
            .is_some_and(|gallery| gallery.confirm_delete.is_open())
        {
            s.cancel_gallery_delete();
        }
    } else if !media_actions::selected_messages(s).is_empty() {
        if s.media_view.is_open() && !s.media_view.selected.is_empty() {
            s.media_view_step(crate::ui::state::GlobalMediaEvent::ClearSelection);
        }
        if s.media.gallery.is_open() {
            s.clear_gallery_selection();
        }
    } else if s.chat_list.nav_section == NavSection::Media {
        s.go_to_chats();
    } else if s.scheduled.schedule_dialog.is_some() {
        rich_cards::close_schedule_dialog(s);
    } else if s.scheduled.list_dialog.is_some() {
        rich_cards::close_scheduled_list(s);
    } else if s.contacts.security_code.is_some() {
        gallery::close_security_code(s);
    } else if s.dialogs.report_dialog.is_some() {
        s.close_report_dialog();
    } else if s.contacts.confirm_block_user.is_some() {
        s.cancel_block_contact();
    } else if s.groups.confirm_leave_group.is_some() {
        group_admin::close_leave_group(s);
    } else if s.groups.confirm_remove_participant.is_some() {
        group_admin::close_remove_participant(s);
    } else if s.groups.create_group_dialog.is_some() {
        group_admin::close_create_group(s);
    } else if s.groups.join_group_dialog.is_some() {
        group_admin::close_join_group(s);
    } else if s.groups.add_participants_dialog.is_some() {
        group_admin::close_add_participants(s);
    } else if s.channels.channel_info_dialog.is_some() {
        channels::close_channel_info(s);
    } else if s.channels.channel_join_dialog.is_some() {
        channels::close_join_channel_dialog(s);
    } else if s.channels.channel_editor_dialog.is_some() {
        channels::close_channel_editor(s);
    } else if s.channels.channel_poll_dialog.is_some() {
        channels::close_channel_poll_dialog(s);
    } else if s.channels.confirm_leave_channel.is_some() {
        channels::close_leave_channel(s);
    } else if s.channels.confirm_delete_channel.is_some() {
        channels::close_delete_channel(s);
    } else if s.groups.participant_menu.is_some() {
        s.groups.participant_menu.close();
    } else if s.media.video_lightbox.is_open() {
        video_player::close_video_lightbox(s);
    } else if s.media.lightbox.is_open() {
        media::close_lightbox(s);
    } else if s.media.gallery.is_open() {
        gallery::close_gallery(s);
    } else if s.composer.attach_menu.is_open() {
        s.composer_step(ComposerEvent::CloseAttachMenu);
    } else if s.contacts.new_chat_phase.is_open() {
        contacts::close_new_chat(s);
    } else if s.starred.is_open() {
        starred::close_starred(s);
    } else if s.settings_ui.confirm_clear_chat.is_open() {
        s.cancel_clear_chat();
    } else if s.settings_ui.confirm_delete_chat.is_open() {
        s.settings_step(SettingsEvent::CancelDeleteChat);
    } else if s.settings_ui.confirm_delete_for_everyone.is_open() {
        s.settings_step(SettingsEvent::CancelDeleteForEveryone);
    } else if s.settings_ui.confirm_bulk_delete_for_everyone.is_open() {
        s.settings_step(SettingsEvent::CancelBulkDelete);
    } else if s.dialogs.message_info.is_some() {
        s.close_message_info();
    } else if s.dialogs.pin_picker_for.is_some() {
        s.dialogs.pin_picker_for.close();
    } else if s.dialogs.context_menu.is_some() {
        s.dialogs.context_menu.close();
    } else if s.composer.reaction.has_details() {
        s.close_reaction_details();
    } else if s.composer.reaction.has_picker() {
        s.close_reaction_picker();
    } else if s.dialogs.forward_dialog.is_some() {
        s.dialogs.forward_dialog.close();
    } else if s.search.quick_switcher.is_open() {
        search::close_switcher(s);
    } else if s.settings_ui.confirm_logout.is_open() {
        s.settings_step(SettingsEvent::CancelLogout);
    } else if s.settings_ui.is_open() {
        settings::close(s);
    } else if s.composer.emoji_picker.is_open() {
        s.composer_step(ComposerEvent::CloseEmojiPicker);
    } else if s.cancel_voice_recording(true) {
        return true;
    } else if s.search.chat_search.is_open() {
        chat::close_chat_search(s);
    } else if s.chat.info_drawer.is_open() {
        info_drawer::close_info_drawer(s);
    } else if s.chat.selection.is_active() {
        s.cancel_message_selection();
    } else if s.chat_list.filter == crate::domain::ChatFilter::Locked
        && !s.locked_chats_accessible()
    {
        sidebar::set_filter(s, crate::domain::ChatFilter::All);
    } else if s.calls.active.is_active() && s.calls.active.is_expanded() {
        s.calls_step(CallEvent::SetExpanded(false));
    } else {
        return composer::cancel_banner(s);
    }
    true
}

fn step_active_chat(s: &mut AppUiState, delta: isize) {
    let order = sidebar::visible_chat_indices_rc(s);
    if order.is_empty() {
        return;
    }
    let current = s.chat.active_chat.as_ref().and_then(|active| {
        order
            .iter()
            .position(|&i| &s.chat_list.chats[i].id == active)
    });
    let next = match current {
        Some(pos) => (pos as isize + delta).clamp(0, order.len() as isize - 1) as usize,
        None => 0,
    };
    let target = s.chat_list.chats[order[next]].id.clone();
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
                s.request_focus_composer();
            }
            return true;
        }
        return false;
    }

    if s.status.status_viewer.is_some() && !primary && !m.alt {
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

    if s.media.lightbox.is_open() && !primary && !m.alt {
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

    if s.media.video_lightbox.is_open() && !primary && !m.alt {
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
            ('f', false) if !s.search.quick_switcher.is_open() => {
                if s.chat.active_chat.is_some() {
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
            (digit @ '1'..='9', false) if !s.search.quick_switcher.is_open() => {
                let n = digit as usize - '1' as usize;
                let order = sidebar::visible_chat_indices_rc(s);
                if let Some(&i) = order.get(n) {
                    let target = s.chat_list.chats[i].id.clone();
                    s.select_chat(target);
                }
                return true;
            }
            ('i', true) if !s.search.quick_switcher.is_open() => {
                if s.chat.active_chat.is_some() {
                    let is_group = s.is_active_chat_group();
                    chat::toggle_info_drawer(s, is_group);
                }
                return true;
            }
            _ => {}
        }
    }

    if primary && !m.alt && !s.search.quick_switcher.is_open() {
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

    if m.alt && !primary && !s.search.quick_switcher.is_open() {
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

    if s.search.quick_switcher.is_open() && !primary && !m.alt {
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
                let i = s.search.quick_switcher.index;
                search::switcher_choose(s, i);
                return true;
            }
            _ => {}
        }
    }

    false
}
