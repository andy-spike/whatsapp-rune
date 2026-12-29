use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};

use rune::tok::TextStyle;
use rune::{Color, Cursor, El, Icon, SurfaceFit, col, el, icon, oklch, row, text};

use rune_kit::headless;

use crate::bridge::UiCommand;
use crate::domain::{
    ChatId, ChatKind, ChatSummary, ContactInfo, Mention, MessageItem, UserId, full_avatar_path,
};
use crate::theme::WhatsAppTheme;
use crate::ui::format::{MentionLabel, PERSON_ICON, phone_display, render_formatted_text};
use crate::ui::state::{AppUiState, LightboxState};
use crate::ui::typo;

const ROW_BODY: TextStyle = typo::BODY;
const ROW_NOTE: TextStyle = typo::CAPTION;
const FILE_EXISTS_TTL: Duration = Duration::from_secs(2);
const FILE_EXISTS_CACHE_MAX: usize = 512;

thread_local! {
    static FILE_EXISTS_CACHE: RefCell<HashMap<PathBuf, (bool, Instant)>> =
        RefCell::new(HashMap::new());
    static SCROLL_ACTIVITY_AT: Cell<Option<Instant>> = const { Cell::new(None) };
}

pub(crate) fn note_scroll_activity() {
    SCROLL_ACTIVITY_AT.with(|cell| cell.set(Some(Instant::now())));
}

pub(crate) fn scroll_activity_at() -> Option<Instant> {
    SCROLL_ACTIVITY_AT.with(Cell::get)
}

pub(crate) fn path_is_file_cached(path: &Path) -> bool {
    FILE_EXISTS_CACHE.with(|cache| {
        let now = Instant::now();
        {
            let entries = cache.borrow();
            if let Some(&(exists, checked_at)) = entries.get(path)
                && now.duration_since(checked_at) < FILE_EXISTS_TTL
            {
                return exists;
            }
        }
        let exists = path.is_file();
        let mut entries = cache.borrow_mut();
        if entries.len() >= FILE_EXISTS_CACHE_MAX {
            entries.clear();
        }
        entries.insert(path.to_path_buf(), (exists, now));
        exists
    })
}

pub(crate) fn fnv1a(seed: &str) -> u64 {
    seed.bytes().fold(0xcbf2_9ce4_8422_2325, |h, b| {
        (h ^ u64::from(b)).wrapping_mul(0x0100_0193)
    })
}

pub(crate) fn status_badge(t: &WhatsAppTheme, label: &'static str) -> El {
    row()
        .h(20.0)
        .px(7.0)
        .radius(10.0)
        .center()
        .fill(t.warning.alpha(if t.dark { 0.14 } else { 0.16 }))
        .border(1.0, t.warning.alpha(0.35))
        .child(text(label).font(typo::LABEL).color(t.text))
}

pub(crate) fn initials_of(title: &str) -> String {
    title
        .split_whitespace()
        .filter_map(|w| w.chars().next())
        .take(2)
        .collect::<String>()
        .to_uppercase()
}

pub fn identity_color(t: &WhatsAppTheme, id: &str) -> Color {
    const HUES: [f32; 10] = [
        20.0, 48.0, 85.0, 140.0, 175.0, 205.0, 240.0, 275.0, 310.0, 340.0,
    ];
    let hue = HUES[(fnv1a(id) % HUES.len() as u64) as usize];
    match (t.dark, t.increase_contrast) {
        (true, true) => oklch(0.92, 0.08, hue),
        (true, false) => oklch(0.85, 0.11, hue),
        (false, true) => oklch(0.34, 0.15, hue),
        (false, false) => oklch(0.44, 0.15, hue),
    }
}

fn warm_phone_formatter() {
    static WARM: std::sync::Once = std::sync::Once::new();
    WARM.call_once(|| {
        let _ = std::thread::Builder::new()
            .name("warm-phone-format".into())
            .spawn(|| {
                let _ = phone_display("+447911123456");
            });
    });
}

pub(crate) fn photo_avatar(
    s: &AppUiState,
    t: &WhatsAppTheme,
    id: &str,
    initials: &str,
    avatar_path: Option<&Path>,
    size: f32,
    scale: f32,
) -> El {
    warm_phone_formatter();
    let hue = (fnv1a(id) % 360) as f32;
    let (fill, ink) = if t.dark {
        (oklch(0.40, 0.08, hue), oklch(0.93, 0.03, hue))
    } else {
        (oklch(0.88, 0.06, hue), oklch(0.36, 0.09, hue))
    };
    let face = if initials.chars().any(char::is_alphabetic) {
        text(
            initials
                .chars()
                .take(2)
                .flat_map(char::to_uppercase)
                .collect::<String>(),
        )
        .font(TextStyle::new((size * 0.36).round(), 600.0))
        .color(ink)
    } else {
        icon(&PERSON_ICON, (size * 0.56).round()).color(ink)
    };
    let mut avatar = el()
        .size(size, size)
        .radius(size / 2.0)
        .clip_rounded(size / 2.0)
        .center()
        .fill(fill)
        .a11y_hidden()
        .child(face);
    if let (Some(cache), Some(path)) = (s.runtime.image_cache.as_ref(), avatar_path) {
        let image = cache.file_scaled(path, size, scale);
        s.pin_image(&image);
        if image.error().is_none() {
            avatar = avatar.child(
                el().absolute(0.0, 0.0)
                    .size(size, size)
                    .pixels_fit(image.pixels(), SurfaceFit::Fill),
            );
        }
    }
    avatar
}

pub(crate) fn previewable_avatar(
    avatar: El,
    chat: &ChatId,
    avatar_path: Option<&Path>,
    title: &str,
) -> El {
    let Some(preview) = avatar_path.filter(|p| path_is_file_cached(p)) else {
        return avatar;
    };
    let (chat, preview, name) = (chat.clone(), preview.to_path_buf(), title.to_owned());
    avatar
        .role("button")
        .label("View profile photo")
        .focusable(true)
        .press_on_return()
        .cursor(Cursor::Pointer)
        .on_press(move |s: &mut AppUiState| {
            let full = full_avatar_path(&preview);
            if !full.is_file() {
                s.dispatch(UiCommand::FetchFullAvatar { chat: chat.clone() });
            }
            s.open_lightbox(LightboxState {
                chat_id: chat.clone(),
                message_id: None,
                path: full,
                fallback: Some(preview.clone()),
                title: Some(name.clone()),
                subtitle: None,
                caption: None,
                natural: Some([640, 640]),
                preview: None,
                view_once: false,
            });
        })
}

pub(crate) fn chat_avatar(
    s: &AppUiState,
    chat: &ChatSummary,
    t: &WhatsAppTheme,
    size: f32,
    scale: f32,
) -> El {
    let fallback = if chat.initials.trim().is_empty() {
        match chat.kind {
            ChatKind::Group => "#",
            ChatKind::Direct => "?",
        }
    } else {
        chat.initials.as_str()
    };
    photo_avatar(
        s,
        t,
        chat.id.as_str(),
        fallback,
        chat.avatar_path.as_deref(),
        size,
        scale,
    )
}

pub(crate) trait A11yActions {
    fn with_a11y_actions(self) -> El;
}

fn fix_action_buttons(el: El) -> El {
    let mut el = if el.key_ref() == Some("action") {
        el.focusable(true).press_on_return()
    } else {
        el
    };
    let children = std::mem::take(&mut el.children);
    el.children = children.into_iter().map(fix_action_buttons).collect();
    el
}

impl A11yActions for El {
    fn with_a11y_actions(self) -> El {
        fix_action_buttons(self)
    }
}

pub(crate) fn icon_disc(
    key: impl Into<String>,
    size: f32,
    label: impl Into<String>,
    glyph: &'static Icon,
    icon_size: f32,
    ink: Color,
) -> El {
    el().key(key.into())
        .size(size, size)
        .radius(size / 2.0)
        .center()
        .role("button")
        .label(label.into())
        .focusable(true)
        .press_on_return()
        .cursor(Cursor::Pointer)
        .child(icon(glyph, icon_size).color(ink))
}

pub(crate) fn formatted_body(t: &WhatsAppTheme, body: &str, mentions: &[MentionLabel]) -> El {
    formatted_body_trailing(t, body, mentions, None)
}

pub(crate) fn formatted_body_trailing(
    t: &WhatsAppTheme,
    body: &str,
    mentions: &[MentionLabel],
    trailing: Option<El>,
) -> El {
    render_formatted_text(
        body,
        t.text,
        t.link,
        t.text.alpha(0.09),
        mentions,
        t.link,
        trailing,
    )
    .selection_color(t.selection)
}

pub(crate) fn mention_labels(s: &AppUiState, msg: &MessageItem) -> Vec<MentionLabel> {
    mention_labels_for(s, &msg.chat_id, &msg.mentions)
}

pub(crate) fn mention_labels_for(
    s: &AppUiState,
    chat: &ChatId,
    mentions: &[Mention],
) -> Vec<MentionLabel> {
    if mentions.is_empty() {
        return Vec::new();
    }
    mentions
        .iter()
        .map(|m| MentionLabel {
            token: m.token.clone(),
            label: m.user.as_ref().map_or_else(
                || m.token.clone(),
                |user| mention_name(s, chat, user, m.wire.as_deref(), &m.token),
            ),
            target: m
                .user
                .as_ref()
                .filter(|user| s.chat_by_str(user.as_str()).is_some())
                .map(|user| user.0.clone()),
        })
        .collect()
}

fn mention_name(
    s: &AppUiState,
    chat: &ChatId,
    user: &UserId,
    wire: Option<&str>,
    token: &str,
) -> String {
    let name = s
        .groups
        .group_info
        .get(chat)
        .and_then(|g| {
            g.participants
                .iter()
                .find(|p| &p.id == user || wire.is_some_and(|wire| p.wire.as_deref() == Some(wire)))
        })
        .and_then(|p| p.name.clone())
        .filter(|n| !n.is_empty())
        .or_else(|| s.contacts.items.get(user).map(ContactInfo::display_name))
        .or_else(|| s.chat_by_str(user.as_str()).map(|c| c.title.clone()))
        .unwrap_or_else(|| match user.as_str().split_once('@') {
            Some((digits, "s.whatsapp.net")) => format!("+{digits}"),
            _ => token.to_owned(),
        });
    phone_display(&name)
}

pub(crate) fn format_chat_preview(s: &AppUiState, chat: &ChatSummary) -> String {
    if chat.last_mentions.is_empty() {
        return chat.last_message_preview.clone();
    }
    crate::ui::format::label_mentions(
        &chat.last_message_preview,
        &mention_labels_for(s, &chat.id, &chat.last_mentions),
    )
}

pub(crate) fn row_surface(t: &WhatsAppTheme, selected: bool) -> (Color, Color) {
    if selected {
        (t.row_selected, t.row_selected)
    } else {
        (Color::default(), t.tok.hover)
    }
}

const TOGGLE_W: f32 = 36.0;
const TOGGLE_H: f32 = 20.0;
const TOGGLE_HIT_W: f32 = 40.0;
const TOGGLE_HIT_H: f32 = 24.0;
const TOGGLE_KNOB: f32 = 14.0;

type ToggleAction = Rc<dyn Fn(&mut AppUiState)>;

pub(crate) struct Toggle {
    on: bool,
    disabled: bool,
    action: Option<ToggleAction>,
}

impl Toggle {
    pub(crate) fn new(on: bool) -> Self {
        Self {
            on,
            disabled: false,
            action: None,
        }
    }

    pub(crate) fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    pub(crate) fn on_toggle(mut self, f: impl Fn(&mut AppUiState) + 'static) -> Self {
        self.action = Some(Rc::new(f));
        self
    }

    fn build(self, t: &WhatsAppTheme, label: &str) -> El {
        let inset = (TOGGLE_H - TOGGLE_KNOB) / 2.0;
        let (track, knob, x) = if self.on {
            (t.accent, t.on_accent, TOGGLE_W - inset - TOGGLE_KNOB)
        } else {
            (t.toggle_off, t.toggle_knob, inset)
        };
        let visual = el()
            .size(TOGGLE_W, TOGGLE_H)
            .radius(TOGGLE_H / 2.0)
            .fill(track)
            .opacity(if self.disabled { 0.4 } else { 1.0 })
            .child(
                el().key("knob")
                    .size(TOGGLE_KNOB, TOGGLE_KNOB)
                    .radius(TOGGLE_KNOB / 2.0)
                    .absolute(x, inset)
                    .fill(knob),
            );
        let ring = if t.increase_contrast { 3.0 } else { 2.0 };
        let root = el()
            .size(TOGGLE_HIT_W, TOGGLE_HIT_H)
            .radius(TOGGLE_HIT_H / 2.0)
            .center()
            .cursor(if self.disabled {
                Cursor::Default
            } else {
                Cursor::Pointer
            })
            .focus_ring(ring, 2.0, t.accent)
            .child(visual);
        let mut switch = headless::Switch::new(self.on, root)
            .label(label)
            .disabled(self.disabled);
        if let Some(action) = self.action {
            switch = switch.on_toggle(move |s: &mut AppUiState| action(s));
        }
        switch.build()
    }
}

pub(crate) fn setting_row(
    t: &WhatsAppTheme,
    key: &str,
    label: &str,
    description: Option<&str>,
    toggle: Toggle,
) -> El {
    let mut copy = col()
        .grow(1.0)
        .shrink()
        .min_w(0.0)
        .gap(2.0)
        .a11y_hidden()
        .child(
            text(label.to_owned())
                .font(ROW_BODY)
                .color(t.text)
                .wrap()
                .w_full(),
        );
    if let Some(d) = description {
        copy = copy.child(
            text(d.to_owned())
                .font(ROW_NOTE)
                .color(t.text_secondary)
                .wrap()
                .w_full(),
        );
    }
    row()
        .w_full()
        .gap(16.0)
        .center_y()
        .child(copy)
        .child(toggle.build(t, label).key(key))
}

pub(crate) fn open_external(s: &mut AppUiState, path: &Path) {
    if let Err(error) = crate::media::open_externally(path) {
        s.push_toast(format!("Couldn't open the file: {error}"), true);
    }
}
