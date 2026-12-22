use rune::{Cursor, El, ScrollSpec, col, el, icon, row, text};
use crate::ui::widgets::A11yActions;
use rune_kit::{Button, ButtonVariant, Dialog, ScrollBar, TextInput, glyphs};

use crate::domain::PrivacyListLoadState;
use crate::theme::WhatsAppTheme;
use crate::ui::contacts::filtered_contacts;
use crate::ui::format::phone_display;
use crate::ui::state::AppUiState;
use crate::ui::typo;
use crate::ui::widgets::{initials_of, photo_avatar};

pub(super) fn privacy_exceptions_overlay(
    s: &AppUiState,
    t: &WhatsAppTheme,
    layer: &mut Vec<El>,
) {
    let Some(dialog) = s.settings_ui.privacy_exceptions_dialog.as_ref() else {
        return;
    };
    let k = &t.kit;
    let label = dialog.kind.label();
    let load = s.settings_ui.privacy.exception_load(dialog.kind);
    let loaded = load == PrivacyListLoadState::Loaded;
    let footer = row()
        .w_full()
        .justify_end()
        .gap(8.0)
        .child(
            Button::new("Cancel")
                .variant(ButtonVariant::Ghost)
                .on_press(|s: &mut AppUiState| s.close_privacy_exceptions())
                .build(k).with_a11y_actions()
                .key("privacy-exceptions-cancel"),
        )
        .child(
            Button::new("Save")
                .variant(ButtonVariant::Submit)
                .disabled(!loaded)
                .on_press(|s: &mut AppUiState| s.save_privacy_exceptions())
                .build(k).with_a11y_actions()
                .key("privacy-exceptions-save"),
        );
    let body = match load {
        PrivacyListLoadState::Loaded => {
            let query = TextInput::new(&dialog.query)
                .placeholder("Search contacts")
                .label("Search contacts")
                .clear_button()
                .plain()
                .text_style(typo::BODY)
                .width(None)
                .on_edit_opt(|s: &mut AppUiState| {
                    s.settings_ui
                        .privacy_exceptions_dialog
                        .as_mut()
                        .map(|dialog| &mut dialog.query)
                })
                .build(k).with_a11y_actions()
                .key("privacy-exceptions-search");
            let contacts =
                filtered_contacts(&s.contacts.contact_directory, &dialog.query.text);
            let mut list = col().key("privacy-exceptions-list").w_full().gap(2.0);
            if contacts.is_empty() {
                list = list.child(
                    text("No contacts found")
                        .font(typo::UI)
                        .color(t.text_secondary)
                        .w_full()
                        .py(20.0)
                        .align(rune::Align::Center),
                );
            }
            for contact in contacts {
                let selected = dialog.selected.contains(&contact.id);
                let name = phone_display(&contact.display_name());
                let initials = initials_of(&name);
                let user = contact.id.clone();
                list = list.child(
                    row()
                        .key(format!("privacy-exceptions-contact-{}", contact.id))
                        .role("checkbox")
                        .label(name.clone())
                        .checked(selected)
                        .focusable(true)
                        .press_on_return()
                        .cursor(Cursor::Pointer)
                        .w_full()
                        .h(46.0)
                        .px(8.0)
                        .gap(10.0)
                        .center_y()
                        .radius(8.0)
                        .hover(t.tok.hover)
                        .press(t.tok.press)
                        .on_press(move |s: &mut AppUiState| {
                            s.toggle_privacy_exception(&user);
                        })
                        .child(
                            el().size(18.0, 18.0)
                                .radius(5.0)
                                .border(
                                    1.5,
                                    if selected {
                                        t.accent
                                    } else {
                                        t.text.alpha(0.28)
                                    },
                                )
                                .fill(if selected {
                                    t.accent
                                } else {
                                    t.accent.alpha(0.0)
                                })
                                .center()
                                .child(
                                    icon(&glyphs::CHECK, 12.0)
                                        .color(t.on_accent)
                                        .opacity(if selected { 1.0 } else { 0.0 }),
                                ),
                        )
                        .child(photo_avatar(
                            s,
                            t,
                            contact.id.as_str(),
                            &initials,
                            contact.avatar_path.as_deref(),
                            32.0,
                            2.0,
                        ))
                        .child(
                            text(name)
                                .font(typo::BODY)
                                .color(t.text)
                                .grow(1.0)
                                .shrink()
                                .min_w(0.0)
                                .truncate(),
                        ),
                );
            }
            col()
                .w_full()
                .gap(10.0)
                .child(
                    text(format!(
                        "Choose who can't see your {}",
                        label.to_lowercase()
                    ))
                    .key("privacy-exceptions-hint")
                    .font(typo::UI)
                    .color(t.text_secondary)
                    .wrap()
                    .w_full(),
                )
                .child(query)
                .child(
                    col()
                        .w_full()
                        .h(260.0)
                        .min_h(0.0)
                        .scroll(ScrollSpec::default()).on_scroll_offset(|_| crate::ui::widgets::note_scroll_activity())
                        .child(list)
                        .scroll_bar(k),
                )
        }
        PrivacyListLoadState::Failed => {
            let kind = dialog.kind;
            col()
                .w_full()
                .gap(12.0)
                .py(18.0)
                .child(
                    text("Couldn't load this list")
                        .key("privacy-exceptions-failed")
                        .font(typo::UI_STRONG)
                        .color(t.text)
                        .w_full()
                        .align(rune::Align::Center),
                )
                .child(
                    text("Check your connection and try again. You can't save changes until the list loads.")
                        .font(typo::CAPTION)
                        .color(t.text_secondary)
                        .wrap()
                        .w_full()
                        .align(rune::Align::Center),
                )
                .child(
                    row().w_full().justify_center().child(
                        Button::new("Retry")
                            .variant(ButtonVariant::Outline)
                            .on_press(move |s: &mut AppUiState| {
                                s.retry_privacy_exceptions(kind);
                            })
                            .build(k).with_a11y_actions()
                            .key("privacy-exceptions-retry"),
                    ),
                )
        }
        PrivacyListLoadState::Loading | PrivacyListLoadState::NotLoaded => col()
            .w_full()
            .gap(10.0)
            .py(24.0)
            .child(
                text("Loading exceptions…")
                    .key("privacy-exceptions-loading")
                    .font(typo::UI)
                    .color(t.text_secondary)
                    .w_full()
                    .align(rune::Align::Center),
            ),
    };
    Dialog::new(
        "privacy-exceptions",
        format!("{label} exceptions"),
    )
    .open(true)
    .width(440.0)
    .fit()
    .body_padded(true)
    .child(body)
    .footer(footer)
    .on_close(|s: &mut AppUiState| s.close_privacy_exceptions())
    .build(k, layer);
}
