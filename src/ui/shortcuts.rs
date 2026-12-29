use rune::{Key, KeyEvent, Tx};

use crate::domain::MUTED_FOREVER;
use crate::ui::state::{AppUiState, ComposerEvent, ComposerPickerTab, NavSection, SettingsEvent};
use crate::ui::{chat, contacts, group_admin, media, search, sidebar, status};


#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShortcutContext {
    Global,
    Composer,
    Overlay,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShortcutKey {
    Char(char),
    Tab,
    PageUp,
    PageDown,
    Up,
    Down,
    Left,
    Right,
    Escape,
    Enter,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ShortcutBinding {
    pub key: ShortcutKey,
    pub primary: bool,
    pub alt: bool,
    pub shift: bool,
}

const fn primary_char(c: char) -> ShortcutBinding {
    ShortcutBinding {
        key: ShortcutKey::Char(c),
        primary: true,
        alt: false,
        shift: false,
    }
}

const fn primary_shift_char(c: char) -> ShortcutBinding {
    ShortcutBinding {
        key: ShortcutKey::Char(c),
        primary: true,
        alt: false,
        shift: true,
    }
}

const fn ctrl_alt_char(c: char) -> ShortcutBinding {
    ShortcutBinding {
        key: ShortcutKey::Char(c),
        primary: true,
        alt: true,
        shift: false,
    }
}

const fn ctrl_alt_shift_char(c: char) -> ShortcutBinding {
    ShortcutBinding {
        key: ShortcutKey::Char(c),
        primary: true,
        alt: true,
        shift: true,
    }
}

const fn alt_char(c: char) -> ShortcutBinding {
    ShortcutBinding {
        key: ShortcutKey::Char(c),
        primary: false,
        alt: true,
        shift: false,
    }
}

const fn binding(key: ShortcutKey, primary: bool, alt: bool, shift: bool) -> ShortcutBinding {
    ShortcutBinding {
        key,
        primary,
        alt,
        shift,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShortcutAction {
    QuickSwitcher,
    NewChat,
    NewGroup,
    SearchChats,
    SearchInChat,
    Profile,
    Settings,
    Mute,
    Archive,
    Pin,
    MarkUnread,
    DeleteChat,
    NextChat,
    PrevChat,
    EmojiPanel,
    GifPanel,
    StickerPanel,
    LockNow,
    ContactInfo,
    JumpToChat,
    CloseOverlay,
    FormatText,
    SendMessage,
    NewLine,
    LightboxPrev,
    LightboxNext,
}

pub struct ShortcutSpec {
    pub label: &'static str,
    pub keys: &'static str,
    pub context: ShortcutContext,
    pub bindings: &'static [ShortcutBinding],
    pub action: ShortcutAction,
}

const CHAR_DIGITS: [ShortcutBinding; 9] = [
    primary_char('1'),
    primary_char('2'),
    primary_char('3'),
    primary_char('4'),
    primary_char('5'),
    primary_char('6'),
    primary_char('7'),
    primary_char('8'),
    primary_char('9'),
];

pub const SHORTCUTS: &[ShortcutSpec] = &[
    ShortcutSpec {
        label: "New chat",
        keys: "Ctrl+N / Ctrl+Alt+N",
        context: ShortcutContext::Global,
        bindings: &[primary_char('n'), ctrl_alt_char('n')],
        action: ShortcutAction::NewChat,
    },
    ShortcutSpec {
        label: "New group",
        keys: "Ctrl+Alt+Shift+N",
        context: ShortcutContext::Global,
        bindings: &[ctrl_alt_shift_char('n')],
        action: ShortcutAction::NewGroup,
    },
    ShortcutSpec {
        label: "Search chats and messages",
        keys: "Alt+K",
        context: ShortcutContext::Global,
        bindings: &[alt_char('k')],
        action: ShortcutAction::SearchChats,
    },
    ShortcutSpec {
        label: "Search in chat",
        keys: "Ctrl+F / Ctrl+Alt+Shift+F",
        context: ShortcutContext::Global,
        bindings: &[primary_char('f'), ctrl_alt_shift_char('f')],
        action: ShortcutAction::SearchInChat,
    },
    ShortcutSpec {
        label: "Quick switcher",
        keys: "Ctrl+K",
        context: ShortcutContext::Global,
        bindings: &[primary_char('k')],
        action: ShortcutAction::QuickSwitcher,
    },
    ShortcutSpec {
        label: "Profile and About",
        keys: "Ctrl+Alt+P",
        context: ShortcutContext::Global,
        bindings: &[ctrl_alt_char('p')],
        action: ShortcutAction::Profile,
    },
    ShortcutSpec {
        label: "Settings",
        keys: "Ctrl+, / Ctrl+Alt+,",
        context: ShortcutContext::Global,
        bindings: &[primary_char(','), ctrl_alt_char(',')],
        action: ShortcutAction::Settings,
    },
    ShortcutSpec {
        label: "Mute or unmute chat",
        keys: "Ctrl+Alt+Shift+M",
        context: ShortcutContext::Global,
        bindings: &[ctrl_alt_shift_char('m')],
        action: ShortcutAction::Mute,
    },
    ShortcutSpec {
        label: "Archive or unarchive chat",
        keys: "Ctrl+Alt+Shift+E",
        context: ShortcutContext::Global,
        bindings: &[ctrl_alt_shift_char('e')],
        action: ShortcutAction::Archive,
    },
    ShortcutSpec {
        label: "Pin or unpin chat",
        keys: "Ctrl+Alt+Shift+P",
        context: ShortcutContext::Global,
        bindings: &[ctrl_alt_shift_char('p')],
        action: ShortcutAction::Pin,
    },
    ShortcutSpec {
        label: "Mark as unread or read",
        keys: "Ctrl+Alt+Shift+U",
        context: ShortcutContext::Global,
        bindings: &[ctrl_alt_shift_char('u')],
        action: ShortcutAction::MarkUnread,
    },
    ShortcutSpec {
        label: "Delete chat",
        keys: "Ctrl+Alt+Shift+D",
        context: ShortcutContext::Global,
        bindings: &[ctrl_alt_shift_char('d')],
        action: ShortcutAction::DeleteChat,
    },
    ShortcutSpec {
        label: "Next chat",
        keys: "Ctrl+Tab / Ctrl+PageDown / Alt+↓",
        context: ShortcutContext::Global,
        bindings: &[
            binding(ShortcutKey::Tab, true, false, false),
            binding(ShortcutKey::PageDown, true, false, false),
            binding(ShortcutKey::Down, false, true, false),
        ],
        action: ShortcutAction::NextChat,
    },
    ShortcutSpec {
        label: "Previous chat",
        keys: "Ctrl+Shift+Tab / Ctrl+PageUp / Alt+↑",
        context: ShortcutContext::Global,
        bindings: &[
            binding(ShortcutKey::Tab, true, false, true),
            binding(ShortcutKey::PageUp, true, false, false),
            binding(ShortcutKey::Up, false, true, false),
        ],
        action: ShortcutAction::PrevChat,
    },
    ShortcutSpec {
        label: "Emoji panel",
        keys: "Ctrl+Alt+E",
        context: ShortcutContext::Global,
        bindings: &[ctrl_alt_char('e')],
        action: ShortcutAction::EmojiPanel,
    },
    ShortcutSpec {
        label: "GIF panel",
        keys: "Ctrl+Alt+G",
        context: ShortcutContext::Global,
        bindings: &[ctrl_alt_char('g')],
        action: ShortcutAction::GifPanel,
    },
    ShortcutSpec {
        label: "Sticker panel",
        keys: "Ctrl+Alt+S",
        context: ShortcutContext::Global,
        bindings: &[ctrl_alt_char('s')],
        action: ShortcutAction::StickerPanel,
    },
    ShortcutSpec {
        label: "Lock screen",
        keys: "Ctrl+Alt+L",
        context: ShortcutContext::Global,
        bindings: &[ctrl_alt_char('l')],
        action: ShortcutAction::LockNow,
    },
    ShortcutSpec {
        label: "Contact info",
        keys: "Ctrl+Shift+I",
        context: ShortcutContext::Global,
        bindings: &[primary_shift_char('i')],
        action: ShortcutAction::ContactInfo,
    },
    ShortcutSpec {
        label: "Jump to chat",
        keys: "Ctrl+1 … 9",
        context: ShortcutContext::Global,
        bindings: &CHAR_DIGITS,
        action: ShortcutAction::JumpToChat,
    },
    ShortcutSpec {
        label: "Close overlay or exit multi-select",
        keys: "Esc",
        context: ShortcutContext::Global,
        bindings: &[binding(ShortcutKey::Escape, false, false, false)],
        action: ShortcutAction::CloseOverlay,
    },
    ShortcutSpec {
        label: "Format text",
        keys: "Ctrl+B / I / Shift+X / E",
        context: ShortcutContext::Composer,
        bindings: &[
            primary_char('b'),
            primary_char('i'),
            primary_shift_char('x'),
            primary_char('e'),
        ],
        action: ShortcutAction::FormatText,
    },
    ShortcutSpec {
        label: "Send message",
        keys: "Enter",
        context: ShortcutContext::Composer,
        bindings: &[binding(ShortcutKey::Enter, false, false, false)],
        action: ShortcutAction::SendMessage,
    },
    ShortcutSpec {
        label: "Insert a new line",
        keys: "Shift+Enter",
        context: ShortcutContext::Composer,
        bindings: &[binding(ShortcutKey::Enter, false, false, true)],
        action: ShortcutAction::NewLine,
    },
    ShortcutSpec {
        label: "Browse the Lightbox gallery",
        keys: "← / →",
        context: ShortcutContext::Overlay,
        bindings: &[
            binding(ShortcutKey::Left, false, false, false),
            binding(ShortcutKey::Right, false, false, false),
        ],
        action: ShortcutAction::LightboxPrev,
    },
];

pub fn pressed_char(ev: &KeyEvent) -> Option<char> {
    match &ev.key {
        Key::Command(c) => Some(c.to_ascii_lowercase()),
        Key::Text(text) if !ev.mods.alt || ev.mods.cmd || ev.mods.ctrl => {
            let mut chars = text.chars();
            let first = chars.next()?;
            chars.next().is_none().then(|| first.to_ascii_lowercase())
        }
        _ => None,
    }
}

pub fn binding_matches(ev: &KeyEvent, binding: &ShortcutBinding) -> bool {
    let primary = ev.mods.cmd || ev.mods.ctrl;
    if primary != binding.primary || ev.mods.alt != binding.alt || ev.mods.shift != binding.shift {
        return false;
    }
    match (binding.key, &ev.key) {
        (ShortcutKey::Char(expected), _) => {
            pressed_char(ev).is_some_and(|ch| ch == expected.to_ascii_lowercase())
        }
        (ShortcutKey::Tab, Key::Tab) => true,
        (ShortcutKey::PageUp, Key::PageUp) => true,
        (ShortcutKey::PageDown, Key::PageDown) => true,
        (ShortcutKey::Up, Key::Up) => true,
        (ShortcutKey::Down, Key::Down) => true,
        (ShortcutKey::Left, Key::Left) => true,
        (ShortcutKey::Right, Key::Right) => true,
        (ShortcutKey::Escape, Key::Escape) => true,
        (ShortcutKey::Enter, Key::Enter) => true,
        _ => false,
    }
}

pub fn spec_matches(ev: &KeyEvent, spec: &ShortcutSpec) -> bool {
    spec.bindings
        .iter()
        .any(|binding| binding_matches(ev, binding))
}

pub fn match_global(ev: &KeyEvent) -> Option<ShortcutAction> {
    SHORTCUTS
        .iter()
        .filter(|spec| spec.context == ShortcutContext::Global)
        .find(|spec| spec_matches(ev, spec))
        .map(|spec| spec.action)
}

pub fn composer_format_marker(ev: &KeyEvent) -> Option<char> {
    let spec = SHORTCUTS.iter().find(|spec| {
        spec.context == ShortcutContext::Composer && spec.action == ShortcutAction::FormatText
    })?;
    let binding = spec.bindings.iter().find(|binding| binding_matches(ev, binding))?;
    match binding.key {
        ShortcutKey::Char('b') => Some('*'),
        ShortcutKey::Char('i') => Some('_'),
        ShortcutKey::Char('e') => Some('`'),
        ShortcutKey::Char('x') => Some('~'),
        _ => None,
    }
}

fn open_picker_panel(s: &mut AppUiState, tx: &mut Tx, tab: ComposerPickerTab) -> bool {
    if !s.active_chat_accessible() || s.search.quick_switcher.is_open() {
        return false;
    }
    if s.composer.emoji_picker.is_open() && s.composer.composer_picker_tab == tab {
        s.composer_step(ComposerEvent::CloseEmojiPicker);
    } else {
        if !s.composer.emoji_picker.is_open() {
            s.composer_step(ComposerEvent::ToggleEmojiPicker { now: tx.clock() });
        }
        s.composer_step(ComposerEvent::SelectPickerTab(tab));
    }
    true
}

fn toggle_active_chat_mute(s: &mut AppUiState) -> bool {
    if !s.active_chat_accessible() {
        return false;
    }
    let Some((id, muted)) = s
        .active_chat_summary()
        .map(|chat| (chat.id.clone(), chat.is_muted(crate::ui::format::now_ts())))
    else {
        return false;
    };
    if muted {
        s.set_muted(&id, None);
    } else {
        s.set_muted(&id, Some(MUTED_FOREVER));
    }
    true
}

fn execute_shortcut(
    s: &mut AppUiState,
    action: ShortcutAction,
    ev: &KeyEvent,
    tx: &mut Tx,
) -> bool {
    
    match action {
        ShortcutAction::QuickSwitcher => {
            crate::ui::root::toggle_switcher(s);
            true
        }
        ShortcutAction::NewChat => {
            contacts::open_new_chat(s);
            true
        }
        ShortcutAction::NewGroup => {
            group_admin::open_create_group(s);
            true
        }
        ShortcutAction::SearchChats => {
            s.chat_list.nav_section = NavSection::Chats;
            tx.focus(chat::SEARCH_FOCUS_KEY, true);
            true
        }
        ShortcutAction::SearchInChat => {
            if s.search.quick_switcher.is_open() {
                return false;
            }
            if s.active_chat_accessible() {
                chat::open_chat_search(s, tx);
            } else {
                s.chat_list.nav_section = NavSection::Chats;
                tx.focus(chat::SEARCH_FOCUS_KEY, true);
            }
            true
        }
        ShortcutAction::Profile => {
            s.open_own_profile();
            true
        }
        ShortcutAction::Settings => {
            crate::ui::root::toggle_settings(s);
            true
        }
        ShortcutAction::Mute => toggle_active_chat_mute(s),
        ShortcutAction::Archive => {
            if !s.active_chat_accessible() {
                return false;
            }
            let Some((id, archived)) = s
                .active_chat_summary()
                .map(|chat| (chat.id.clone(), chat.archived))
            else {
                return false;
            };
            s.set_archived(&id, !archived);
            true
        }
        ShortcutAction::Pin => {
            if !s.active_chat_accessible() {
                return false;
            }
            let Some((id, pinned)) = s
                .active_chat_summary()
                .map(|chat| (chat.id.clone(), chat.pinned))
            else {
                return false;
            };
            s.set_pinned(&id, !pinned);
            true
        }
        ShortcutAction::MarkUnread => {
            if !s.active_chat_accessible() {
                return false;
            }
            let Some((id, unread)) = s.active_chat_summary().map(|chat| {
                (
                    chat.id.clone(),
                    chat.unread_count > 0
                        || s.chat_list.manually_marked_unread.contains(&chat.id),
                )
            }) else {
                return false;
            };
            if unread {
                s.mark_chat_read(&id);
            } else {
                s.mark_chat_unread(&id);
            }
            true
        }
        ShortcutAction::DeleteChat => {
            if !s.active_chat_accessible() {
                return false;
            }
            let Some(id) = s.chat.active_chat.id_cloned() else {
                return false;
            };
            s.settings_step(SettingsEvent::RequestDeleteChat(id));
            true
        }
        ShortcutAction::NextChat => {
            if s.search.quick_switcher.is_open() {
                return false;
            }
            crate::ui::root::step_active_chat(s, 1);
            true
        }
        ShortcutAction::PrevChat => {
            if s.search.quick_switcher.is_open() {
                return false;
            }
            crate::ui::root::step_active_chat(s, -1);
            true
        }
        ShortcutAction::EmojiPanel => {
            open_picker_panel(s, tx, ComposerPickerTab::Emoji)
        }
        ShortcutAction::GifPanel => {
            open_picker_panel(s, tx, ComposerPickerTab::Gifs)
        }
        ShortcutAction::StickerPanel => {
            open_picker_panel(s, tx, ComposerPickerTab::Stickers)
        }
        ShortcutAction::LockNow => {
            if s.app_lock_configured() {
                s.app_lock_lock_now();
                true
            } else {
                false
            }
        }
        ShortcutAction::ContactInfo => {
            if s.search.quick_switcher.is_open() {
                return false;
            }
            if s.active_chat_accessible() {
                let is_group = s.is_active_chat_group();
                chat::toggle_info_drawer(s, is_group);
            }
            true
        }
        ShortcutAction::JumpToChat => {
            if s.search.quick_switcher.is_open() {
                return false;
            }
            let Some(digit) = pressed_char(ev) else {
                return false;
            };
            let Some(n) = digit.to_digit(10).and_then(|d| d.checked_sub(1)) else {
                return false;
            };
            let order = sidebar::visible_chat_indices_rc(s);
            if let Some(&i) = order.get(n as usize) {
                let target = s.chat_list.chats[i].id.clone();
                s.select_chat(target);
            }
            true
        }
        ShortcutAction::CloseOverlay
        | ShortcutAction::FormatText
        | ShortcutAction::SendMessage
        | ShortcutAction::NewLine
        | ShortcutAction::LightboxPrev
        | ShortcutAction::LightboxNext => false,
    }
}

pub(crate) fn route_global_key(s: &mut AppUiState, ev: &KeyEvent, tx: &mut Tx) -> bool {
    let m = ev.mods;
    let primary = m.cmd || m.ctrl;

    if let Some(action) = match_global(ev) {
        match action {
            ShortcutAction::LockNow => {
                if s.app_lock_configured() {
                    s.app_lock_lock_now();
                    return true;
                }
                return false;
            }
            ShortcutAction::CloseOverlay => {
                if ev.key != Key::Escape || primary {
                } else if crate::ui::root::close_topmost_overlay(s) {
                    if !s.has_blocking_modal() {
                        s.request_focus_composer();
                    }
                    return true;
                } else {
                    return false;
                }
            }
            _ => {}
        }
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

    if let Some(action) = match_global(ev)
        && execute_shortcut(s, action, ev, tx)
    {
        return true;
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
