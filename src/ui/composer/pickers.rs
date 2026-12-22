use rune::{Color, El, Tx, col, el, icon, row, text};
use rune_kit::{Button, ButtonVariant};

use crate::domain::StickerEntry;
use crate::theme::WhatsAppTheme;
use crate::ui::format::{STICKER_ICON, VIDEO_ICON};
use crate::ui::state::{AppUiState, ComposerEvent, ComposerPickerTab};
use crate::ui::typo;

use super::actions::{
    open_gif_dialog, open_sticker_dialog, recent_gif_paths, send_sticker, stage_gif_attachment,
};
use super::emoji::{EmojiPickerTarget, emoji_picker_content};
use super::{
    GIF_ATTACH_KEY, PICKER_TAB_EMOJI_KEY, PICKER_TAB_GIFS_KEY, PICKER_TAB_STICKERS_KEY, SMALL,
    SMALL_STRONG, STICKER_IMPORT_KEY,
};

pub(super) fn composer_picker(s: &AppUiState, t: &WhatsAppTheme) -> El {
    let body = match s.composer.composer_picker_tab {
        ComposerPickerTab::Emoji => emoji_picker_content(s, t, EmojiPickerTarget::Composer),
        ComposerPickerTab::Stickers => stickers_picker_body(s, t),
        ComposerPickerTab::Gifs => gifs_picker_body(s, t),
    };
    col()
        .key("composer/emoji-body")
        .instant_changes()
        .w_full()
        .h(380.0)
        .gap(6.0)
        .child(composer_picker_tabs(s, t))
        .child(body)
}

fn composer_picker_tab(
    key: &'static str,
    label: &'static str,
    selected: bool,
    tab: ComposerPickerTab,
    t: &WhatsAppTheme,
) -> El {
    let mut chip = el()
        .key(key)
        .h(32.0)
        .px(12.0)
        .center_y()
        .radius(8.0)
        .role("tab")
        .a11y_selected(selected)
        .label(label)
        .focusable(true)
        .press_on_return()
        .cursor(rune::Cursor::Pointer)
        .hover(t.tok.hover)
        .press(t.tok.press)
        .on_press(move |s: &mut AppUiState| s.select_composer_picker_tab(tab));
    if selected {
        chip = chip.fill(t.accent.alpha(0.14));
    }
    chip.child(text(label).font(SMALL_STRONG).color(if selected {
        t.accent
    } else {
        t.text_secondary
    }))
}

fn composer_picker_tabs(s: &AppUiState, t: &WhatsAppTheme) -> El {
    row()
        .w_full()
        .px(8.0)
        .pt(8.0)
        .gap(4.0)
        .child(composer_picker_tab(
            PICKER_TAB_EMOJI_KEY,
            "Emoji",
            s.composer.composer_picker_tab == ComposerPickerTab::Emoji,
            ComposerPickerTab::Emoji,
            t,
        ))
        .child(composer_picker_tab(
            PICKER_TAB_STICKERS_KEY,
            "Stickers",
            s.composer.composer_picker_tab == ComposerPickerTab::Stickers,
            ComposerPickerTab::Stickers,
            t,
        ))
        .child(composer_picker_tab(
            PICKER_TAB_GIFS_KEY,
            "GIFs",
            s.composer.composer_picker_tab == ComposerPickerTab::Gifs,
            ComposerPickerTab::Gifs,
            t,
        ))
}

fn picker_heading(label: &str, t: &WhatsAppTheme) -> El {
    text(label.to_owned())
        .font(SMALL_STRONG)
        .color(t.text_secondary)
        .px(6.0)
        .pt(4.0)
}

fn stickers_picker_body(s: &AppUiState, t: &WhatsAppTheme) -> El {
    let mut favorites: Vec<&StickerEntry> = s
        .composer
        .stickers
        .iter()
        .filter(|entry| entry.favorite && !entry.path.as_os_str().is_empty())
        .collect();
    let mut recents: Vec<&StickerEntry> = s
        .composer
        .stickers
        .iter()
        .filter(|entry| entry.recent && !entry.favorite && !entry.path.as_os_str().is_empty())
        .collect();
    favorites.sort_by(|a, b| {
        b.last_used
            .cmp(&a.last_used)
            .then_with(|| a.filehash.cmp(&b.filehash))
    });
    recents.sort_by(|a, b| {
        b.last_used
            .cmp(&a.last_used)
            .then_with(|| a.filehash.cmp(&b.filehash))
    });
    let mut content = col().w_full().gap(4.0).px(6.0).pb(8.0);
    if favorites.is_empty() && recents.is_empty() {
        content = content
            .child(
                text(if s.composer.stickers_load.is_loaded() {
                    "No stickers yet"
                } else {
                    "Loading stickers…"
                })
                .font(SMALL_STRONG)
                .color(t.text)
                .w_full()
                .center()
                .pt(28.0),
            )
            .child(
                text("Favorite a sticker or import a .webp file")
                    .font(SMALL)
                    .color(t.text_secondary)
                    .w_full()
                    .center(),
            );
    } else {
        if !favorites.is_empty() {
            content = content
                .child(picker_heading("Favorites", t))
                .child(sticker_grid(s, &favorites, t));
        }
        if !recents.is_empty() {
            content = content
                .child(picker_heading("Recent", t))
                .child(sticker_grid(s, &recents, t));
        }
    }
    let import = el().key(STICKER_IMPORT_KEY).child(
        Button::new("Import sticker (.webp)")
            .variant(ButtonVariant::Ghost)
            .on_press(|s: &mut AppUiState, tx: &mut Tx| open_sticker_dialog(s, tx))
            .build(&t.kit),
    );
    col()
        .key("composer/stickers-panel")
        .w_full()
        .grow(1.0)
        .shrink()
        .min_h(0.0)
        .gap(6.0)
        .child(
            col()
                .key("composer/stickers-scroll")
                .w_full()
                .grow(1.0)
                .shrink()
                .min_w(0.0)
                .min_h(0.0)
                .scroll(rune::ScrollSpec::default()).on_scroll_offset(|_| crate::ui::widgets::note_scroll_activity())
                .child(content),
        )
        .child(row().w_full().px(10.0).pb(8.0).child(import))
}

fn sticker_grid(s: &AppUiState, entries: &[&StickerEntry], t: &WhatsAppTheme) -> El {
    let mut grid = row().w_full().flex_wrap().gap(6.0).px(4.0);
    for entry in entries {
        let preview = crate::ui::media::load_image_scaled(s, &entry.path, 70.0, 2.0)
            .filter(|image| image.size().is_some());
        let mut tile = el()
            .key(format!("sticker-tile/{}", entry.filehash))
            .size(74.0, 74.0)
            .radius(10.0)
            .clip_rounded(10.0)
            .center()
            .fill(t.tok.card)
            .border(1.0, t.separator)
            .hover(t.tok.hover)
            .press(t.tok.press)
            .cursor(rune::Cursor::Pointer)
            .role("button")
            .label("Send sticker")
            .focusable(true)
            .press_on_return();
        tile = match preview {
            Some(image) => tile.child(
                el().absolute(0.0, 0.0)
                    .w_full()
                    .h_full()
                    .pixels_fit(image.pixels(), rune::SurfaceFit::Fit),
            ),
            None => tile.child(icon(&STICKER_ICON, 28.0).color(t.text_secondary)),
        };
        let owned = (*entry).clone();
        grid = grid.child(tile.on_press(move |s: &mut AppUiState| {
            send_sticker(s, &owned);
        }));
    }
    grid
}

fn gifs_picker_body(s: &AppUiState, t: &WhatsAppTheme) -> El {
    let gifs = recent_gif_paths(s);
    let mut content = col().w_full().gap(6.0).px(6.0).pb(8.0);
    if gifs.is_empty() {
        content = content
            .child(
                text("No GIFs yet")
                    .font(SMALL_STRONG)
                    .color(t.text)
                    .w_full()
                    .center()
                    .pt(28.0),
            )
            .child(
                text("Attach a .gif or .mp4 to send it as a GIF")
                    .font(SMALL)
                    .color(t.text_secondary)
                    .w_full()
                    .center(),
            );
    } else {
        let mut grid = row().w_full().flex_wrap().gap(6.0).px(4.0);
        for path in gifs.iter().take(12) {
            let preview = crate::ui::media::load_image_scaled(s, path, 150.0, 2.0)
                .filter(|image| image.size().is_some());
            let mut tile = el()
                .key(format!("gif-tile/{}", path.display()))
                .size(150.0, 96.0)
                .radius(8.0)
                .clip_rounded(8.0)
                .center()
                .fill(Color::BLACK.alpha(if t.dark { 0.35 } else { 0.12 }))
                .border(1.0, t.separator)
                .hover(t.tok.hover)
                .press(t.tok.press)
                .cursor(rune::Cursor::Pointer)
                .role("button")
                .label("Attach GIF")
                .focusable(true)
                .press_on_return();
            tile = match preview {
                Some(image) => tile.child(
                    el().absolute(0.0, 0.0)
                        .w_full()
                        .h_full()
                        .pixels_fit(image.pixels(), rune::SurfaceFit::Fill),
                ),
                None => tile.child(
                    col()
                        .gap(4.0)
                        .items_center()
                        .child(icon(&VIDEO_ICON, 24.0).color(t.text_secondary))
                        .child(text("GIF").font(typo::BADGE).color(t.text_secondary)),
                ),
            };
            let chosen = path.clone();
            grid = grid.child(tile.on_press(move |s: &mut AppUiState| {
                if stage_gif_attachment(s, chosen.clone(), false) {
                    s.composer_step(ComposerEvent::CloseEmojiPicker);
                    s.request_focus_composer();
                }
            }));
        }
        content = content.child(picker_heading("Recent GIFs", t)).child(grid);
    }
    let attach = el().key(GIF_ATTACH_KEY).child(
        Button::new("Attach GIF (.gif / .mp4)")
            .variant(ButtonVariant::Ghost)
            .on_press(|s: &mut AppUiState, tx: &mut Tx| open_gif_dialog(s, tx))
            .build(&t.kit),
    );
    col()
        .key("composer/gifs-panel")
        .w_full()
        .grow(1.0)
        .shrink()
        .min_h(0.0)
        .gap(6.0)
        .child(
            col()
                .key("composer/gifs-scroll")
                .w_full()
                .grow(1.0)
                .shrink()
                .min_w(0.0)
                .min_h(0.0)
                .scroll(rune::ScrollSpec::default()).on_scroll_offset(|_| crate::ui::widgets::note_scroll_activity())
                .child(content),
        )
        .child(row().w_full().px(10.0).pb(8.0).child(attach))
}
