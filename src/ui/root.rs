use rune::{Anim, Cx, El, Key, KeyEvent, Tx, col, el, row};
use rune_kit::{IconButton, IconButtonVariant};

use crate::domain::{AuthPrompt, ConnectionState};
use crate::theme::WhatsAppTheme;
use crate::ui::state::AppUiState;
use crate::ui::{chat, composer, info_drawer, linking, media, menus, search, settings, sidebar};

pub const SIDEBAR_MIN_WIDTH: f32 = 300.0;
pub const SIDEBAR_MAX_WIDTH: f32 = 380.0;
pub const MIN_INLINE_CHAT_WIDTH: f32 = 360.0;
pub const DROP_ZONE_KEY: &str = "chat-drop-zone";

pub fn sidebar_width(win_w: f32) -> f32 {
    (win_w * 0.3).clamp(SIDEBAR_MIN_WIDTH, SIDEBAR_MAX_WIDTH)
}

pub fn is_drawer_inline(win_w: f32) -> bool {
    win_w >= sidebar_width(win_w) + info_drawer::DRAWER_WIDTH + 2.0 + MIN_INLINE_CHAT_WIDTH
}

pub fn shows_linking(s: &AppUiState) -> bool {
    s.chats.is_empty()
        && (matches!(s.connection, ConnectionState::Unlinked | ConnectionState::Linking)
            || !matches!(s.auth, AuthPrompt::None))
}

pub fn root_view(s: &AppUiState, cx: &mut Cx<AppUiState>) -> El {
    let t = WhatsAppTheme::resolve(s.settings.theme, cx.system_dark());
    let mut layer = Vec::new();

    let body = if shows_linking(s) {
        linking_screen(s, &t, cx)
    } else {
        shell(s, &t, cx, &mut layer)
    };

    settings::settings_overlay(s, &t, &mut layer);
    search::quick_switcher_overlay(s, &t, &mut layer);
    menus::overlays_view(s, &t, cx, &mut layer);
    media::lightbox_overlay(s, &t, &mut layer);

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
    let mut center = col()
        .key(DROP_ZONE_KEY)
        .grow(1.0)
        .shrink()
        .min_w(0.0)
        .h_full()
        .min_h(0.0)
        .child(chat::chat_pane_view(s, t, cx, layer));
    if s.active_chat.is_some() {
        center = center.on_drop_files(|s: &mut AppUiState, paths, _tx| send_dropped_files(s, paths));
    }

    let (win_w, _) = cx.window_size();
    let mut shell = row()
        .key("shell")
        .w_full()
        .h_full()
        .grow(1.0)
        .min_h(0.0)
        .child(
            el().key("sidebar-pane")
                .w(sidebar_width(win_w))
                .h_full()
                .min_h(0.0)
                .child(sidebar::sidebar_view(s, t, cx)),
        )
        .child(el().w(1.0).h_full().fill(t.separator))
        .child(center);
    let drawer_inline = is_drawer_inline(win_w);
    if let Some(drawer) = info_drawer::info_drawer_view(s, t) {
        if drawer_inline {
            shell = shell.child(drawer);
        } else {
            layer.push(
                el().key("info-drawer-scrim")
                    .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
                    .fill(rune::Color::BLACK.alpha(0.28))
                    .on_background_press(|s: &mut AppUiState| s.info_drawer_open = false),
            );
            layer.push(
                el().key("info-drawer-overlay")
                    .pin(None, Some(0.0), Some(0.0), Some(0.0))
                    .h_full()
                    .shadow(6.0, 24.0, rune::Color::BLACK.alpha(0.30))
                    .child(drawer),
            );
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
    if s.lightbox.is_some() {
        media::close_lightbox(s);
    } else if s.confirm_delete_chat.is_some() {
        s.confirm_delete_chat = None;
    } else if s.confirm_delete_for_everyone.is_some() {
        s.confirm_delete_for_everyone = None;
    } else if s.context_menu.is_some() {
        s.context_menu = None;
    } else if s.reaction_picker_for.is_some() {
        s.reaction_picker_for = None;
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
        s.info_drawer_open = false;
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

    fn chat(id: &str, title: &str) -> ChatSummary {
        ChatSummary {
            id: ChatId::new(id),
            kind: ChatKind::Direct,
            title: title.into(),
            avatar_path: None,
            initials: title[..1].into(),
            last_message_preview: "hi".into(),
            last_message_ts: 1_700_000_000,
            last_message_outgoing: false,
            last_receipt: None,
            unread_count: 0,
            pinned: false,
            muted_until: None,
            archived: false,
            typing_users: Vec::new(),
        }
    }

    fn linked() -> AppUiState {
        let mut s = AppUiState {
            connection: ConnectionState::Connected,
            ..AppUiState::default()
        };
        s.chats = vec![chat("1@s.whatsapp.net", "Ada"), chat("2@s.whatsapp.net", "Bob")];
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
    fn unlinked_shows_linking_and_linked_shows_shell() {
        let rt = runtime(AppUiState::default());
        assert!(has(&rt, "linking"));
        assert!(has(&rt, "linking-settings"));
        assert!(!has(&rt, "shell"));

        let rt = runtime(linked());
        assert!(has(&rt, "shell"));
        assert!(has(&rt, "sidebar"));
        assert!(has(&rt, "chat-empty"));
    }

    #[test]
    fn shortcuts_toggle_overlays_and_escape_closes_topmost() {
        let mut rt = runtime(linked());
        key(&mut rt, Key::Text("k".into()), ctrl());
        assert!(rt.state.quick_switcher_open);
        key(&mut rt, Key::Text(",".into()), ctrl());
        assert!(rt.state.settings_open);
        assert!(!rt.state.quick_switcher_open);

        rt.update(|s, _| {
            s.settings_open = false;
            s.info_drawer_open = true;
            s.emoji_picker_open = true;
        });
        assert!(close_topmost_overlay(&mut rt.state));
        assert!(!rt.state.emoji_picker_open && rt.state.info_drawer_open);
        assert!(close_topmost_overlay(&mut rt.state));
        assert!(!rt.state.info_drawer_open);
        assert!(!close_topmost_overlay(&mut rt.state));
    }

    #[test]
    fn ctrl_tab_and_ctrl_digit_switch_chats() {
        let mut rt = runtime(linked());
        let ada = ChatId::new("1@s.whatsapp.net");
        let bob = ChatId::new("2@s.whatsapp.net");
        key(&mut rt, Key::Text("2".into()), ctrl());
        assert_eq!(rt.state.active_chat, Some(bob.clone()));
        key(&mut rt, Key::Tab, Mods { shift: true, ..ctrl() });
        assert_eq!(rt.state.active_chat, Some(ada.clone()));
        key(&mut rt, Key::Tab, ctrl());
        assert_eq!(rt.state.active_chat, Some(bob));
        key(&mut rt, Key::PageUp, ctrl());
        assert_eq!(rt.state.active_chat, Some(ada));
        key(&mut rt, Key::Text("9".into()), ctrl());
        assert_eq!(rt.state.active_chat, Some(ChatId::new("1@s.whatsapp.net")));
    }

    #[test]
    fn switcher_arrows_and_enter_open_a_chat() {
        let mut rt = runtime(linked());
        key(&mut rt, Key::Text("k".into()), ctrl());
        key(&mut rt, Key::Down, Mods::default());
        assert_eq!(rt.state.quick_switcher_index, 1);
        key(&mut rt, Key::Enter, Mods::default());
        assert!(!rt.state.quick_switcher_open);
        assert!(rt.state.active_chat.is_some());

        let shift_ctrl = Mods {
            shift: true,
            ..ctrl()
        };
        key(&mut rt, Key::Text("I".into()), shift_ctrl);
        assert!(rt.state.info_drawer_open);
        assert!(has(&rt, "info-drawer"));
        key(&mut rt, Key::Escape, Mods::default());
        assert!(!rt.state.info_drawer_open);
    }

    #[test]
    fn dropped_files_stage_and_submit_media_to_the_active_chat() {
        let mut s = linked();
        s.active_chat = Some(ChatId::new("1@s.whatsapp.net"));
        send_dropped_files(
            &mut s,
            &["a.png".into(), "b.pdf".into(), "c.mkv".into()],
        );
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
}
