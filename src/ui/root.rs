//! Root composition: linking screen or the three-pane desktop shell, plus every overlay, and the
//! window-wide keyboard shortcuts.

use rune::{Cx, El, Key, KeyEvent, Tx, col, el, row};
use rune_kit::{IconButton, IconButtonVariant};

use crate::bridge::UiCommand;
use crate::domain::{AuthPrompt, ChatKind, ConnectionState};
use crate::theme::WhatsAppTheme;
use crate::ui::state::AppUiState;
use crate::ui::{chat, info_drawer, linking, media, menus, search, settings, sidebar};

/// Sidebar width in points; the chat pane takes the rest.
pub const SIDEBAR_WIDTH: f32 = 380.0;
pub const DROP_ZONE_KEY: &str = "chat-drop-zone";

/// Whether the QR / phone-pairing screen replaces the shell.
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

    menus::overlays_view(s, &t, cx, &mut layer);
    search::quick_switcher_overlay(s, &t, &mut layer);
    settings::settings_overlay(s, &t, &mut layer);
    media::lightbox_overlay(s, &t, &mut layer);

    col()
        .key("root")
        .w_full()
        .h_full()
        .min_h(0.0)
        .fill(t.chat_bg)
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

    let mut shell = row()
        .key("shell")
        .w_full()
        .h_full()
        .grow(1.0)
        .min_h(0.0)
        .child(
            el().key("sidebar-pane")
                .w(SIDEBAR_WIDTH)
                .h_full()
                .min_h(0.0)
                .child(sidebar::sidebar_view(s, t, cx)),
        )
        .child(el().w(1.0).h_full().fill(t.separator))
        .child(center);
    if let Some(drawer) = info_drawer::info_drawer_view(s, t) {
        shell = shell.child(drawer);
    }
    shell
}

/// Sends each dropped file to the active chat; the pending reply quotes the first one.
pub fn send_dropped_files(s: &mut AppUiState, paths: &[std::path::PathBuf]) {
    let Some(chat) = s.active_chat.clone() else {
        return;
    };
    let mut reply_to = s.reply_to.take().map(|q| q.message_id);
    for (path, kind) in crate::desktop::classify_dropped_files(paths) {
        s.dispatch(UiCommand::SendMedia {
            chat: chat.clone(),
            path,
            kind,
            caption: None,
            reply_to: reply_to.take(),
        });
    }
}

fn toggle_settings(s: &mut AppUiState) {
    if s.settings_open {
        settings::close(s);
    } else {
        // One modal at a time: settings replaces the switcher.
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

/// Closes the topmost open overlay. False when nothing was open.
pub fn close_topmost_overlay(s: &mut AppUiState) -> bool {
    if s.lightbox.is_some() {
        media::close_lightbox(s);
    } else if s.context_menu.is_some() {
        s.context_menu = None;
    } else if s.reaction_picker_for.is_some() {
        s.reaction_picker_for = None;
    } else if s.forward_dialog.is_some() {
        s.forward_dialog = None;
    } else if s.quick_switcher_open {
        search::close_switcher(s);
    } else if s.settings_open {
        settings::close(s);
    } else if s.emoji_picker_open {
        s.emoji_picker_open = false;
    } else if s.info_drawer_open {
        s.info_drawer_open = false;
    } else {
        return false;
    }
    true
}

/// Window-wide shortcuts, run before any element sees the key (`App::on_key_capture`).
/// Returns true when the key was taken.
pub fn handle_global_key(s: &mut AppUiState, ev: &KeyEvent, _tx: &mut Tx) -> bool {
    let m = ev.mods;
    let primary = m.cmd || m.ctrl;
    if let Key::Text(c) = &ev.key
        && primary
        && !m.alt
    {
        let c = c.to_ascii_lowercase();
        match (c.as_str(), m.shift) {
            ("k", false) => {
                toggle_switcher(s);
                return true;
            }
            (",", false) => {
                toggle_settings(s);
                return true;
            }
            ("i", true) => {
                if s.active_chat.is_some() {
                    let is_group = s
                        .active_chat_summary()
                        .is_some_and(|c| c.kind == ChatKind::Group);
                    chat::toggle_info_drawer(s, is_group);
                }
                return true;
            }
            _ => {}
        }
    }

    if s.quick_switcher_open && !primary && !m.alt {
        match ev.key {
            Key::Up => {
                search::switcher_move(s, -1);
                return true;
            }
            Key::Down => {
                search::switcher_move(s, 1);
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

    if ev.key == Key::Escape && !primary {
        return close_topmost_overlay(s);
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::{ChatId, ChatSummary};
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
        // Headless runtimes have no capture phase; `on_key` hears the same keys here.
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

        // Escape closes the topmost overlay first (context menu over the open info drawer).
        rt.update(|s, _| {
            s.settings_open = false;
            s.info_drawer_open = true;
            s.emoji_picker_open = true;
        });
        assert!(close_topmost_overlay(&mut rt.state));
        assert!(!rt.state.emoji_picker_open && rt.state.info_drawer_open);
        assert!(close_topmost_overlay(&mut rt.state));
        assert!(!rt.state.info_drawer_open);
        // Nothing open: Escape falls through.
        assert!(!close_topmost_overlay(&mut rt.state));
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
    fn dropped_files_send_media_to_the_active_chat() {
        let mut s = linked();
        s.active_chat = Some(ChatId::new("1@s.whatsapp.net"));
        send_dropped_files(
            &mut s,
            &["a.png".into(), "b.pdf".into(), "c.mkv".into()],
        );
        let kinds: Vec<_> = s
            .dispatched_commands
            .iter()
            .filter_map(|c| match c {
                UiCommand::SendMedia { kind, .. } => Some(*kind),
                _ => None,
            })
            .collect();
        use crate::bridge::OutgoingMediaKind::*;
        assert_eq!(kinds, [Image, Document, Video]);
    }
}
