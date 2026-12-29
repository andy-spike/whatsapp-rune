use super::*;

use rune::{El, ScrollSpec, col, el, icon, row, text};
use rune_kit::{Button, ButtonVariant, Dialog, IconButton, IconButtonVariant, TextInput, glyphs};

use crate::domain::ContactInfo;
use crate::ui::widgets::A11yActions;

const FAVORITES_PANEL_KEY: &str = "calls-favorites-dialog";

fn filtered_contacts<'a>(s: &'a AppUiState, query: &str) -> Vec<&'a ContactInfo> {
    let needle = query.trim().to_lowercase();
    let mut contacts: Vec<&ContactInfo> = s
        .contacts
        .items
        .values()
        .filter(|contact| !s.is_chat_locked_hidden(&ChatId::new(contact.id.as_str())))
        .filter(|contact| {
            needle.is_empty()
                || contact.display_name().to_lowercase().contains(&needle)
                || contact
                    .phone
                    .as_deref()
                    .is_some_and(|phone| phone.to_lowercase().contains(&needle))
                || contact.id.as_str().to_lowercase().contains(&needle)
        })
        .collect();
    contacts.sort_by(|a, b| {
        let (a_name, b_name) = (a.display_name().to_lowercase(), b.display_name().to_lowercase());
        a_name.cmp(&b_name).then_with(|| a.id.cmp(&b.id))
    });
    contacts
}

pub(super) fn favorites_section(s: &AppUiState, t: &WhatsAppTheme) -> El {
    let mut favorites: Vec<&ContactInfo> = s
        .settings
        .call_favorite_contacts
        .iter()
        .filter_map(|id| s.contacts.items.get(&UserId::new(id.clone())))
        .filter(|contact| !s.is_chat_locked_hidden(&ChatId::new(contact.id.as_str())))
        .collect();
    favorites.sort_by(|a, b| {
        a.display_name()
            .to_lowercase()
            .cmp(&b.display_name().to_lowercase())
    });
    let header = row()
        .key("calls-favorites-header")
        .w_full()
        .px(12.0)
        .pt(8.0)
        .pb(4.0)
        .gap(6.0)
        .center_y()
        .child(
            text("Favorites")
                .font(typo::SECTION)
                .color(t.text_secondary)
                .grow(1.0)
                .shrink()
                .min_w(0.0),
        )
        .child(
            Button::new("Manage")
                .variant(ButtonVariant::Ghost)
                .on_press(|s: &mut AppUiState| s.open_call_favorites())
                .build(&t.kit)
                .key("calls-favorites-manage"),
        );
    let mut section = col().key("calls-favorites").w_full().gap(2.0).child(header);
    if favorites.is_empty() {
        section = section.child(
            text("Add favorite contacts for quick calling")
                .key("calls-favorites-empty")
                .font(typo::CAPTION)
                .color(t.text_secondary)
                .wrap()
                .w_full()
                .px(12.0)
                .pb(8.0),
        );
        return section;
    }
    for contact in favorites {
        let user = contact.id.clone();
        let name = contact.display_name();
        let initials = initials_of(&name);
        let voice_chat = ChatId::new(user.as_str());
        let video_chat = voice_chat.clone();
        let remove_user = user.clone();
        let voice_label = format!("Call {name}");
        let video_label = format!("Video call {name}");
        let remove_label = format!("Remove {name} from favorites");
        let row_el = row()
            .key(format!("call-favorite-{}", user.as_str()))
            .w_full()
            .px(12.0)
            .py(5.0)
            .gap(8.0)
            .center_y()
            .child(photo_avatar(
                s,
                t,
                user.as_str(),
                &initials,
                contact.avatar_path.as_deref(),
                34.0,
                2.0,
            ))
            .child(
                text(name.clone())
                    .font(typo::ROW_TITLE)
                    .color(t.text)
                    .grow(1.0)
                    .shrink()
                    .min_w(0.0)
                    .truncate(),
            )
            .child(
                IconButton::new(&crate::ui::active_call::VOICE_CALL_ICON)
                    .variant(IconButtonVariant::GhostMuted)
                    .label(voice_label.clone())
                    .help(voice_label)
                    .on_press(move |s: &mut AppUiState| {
                        s.dispatch(UiCommand::StartVoiceCall {
                            chat: voice_chat.clone(),
                        });
                    })
                    .build(&t.kit)
                    .key(format!("call-favorite-voice-{}", user.as_str())),
            )
            .child(
                IconButton::new(&crate::ui::active_call::VIDEO_CALL_ICON)
                    .variant(IconButtonVariant::GhostMuted)
                    .label(video_label.clone())
                    .help(video_label)
                    .on_press(move |s: &mut AppUiState| {
                        s.dispatch(UiCommand::StartVideoCall {
                            chat: video_chat.clone(),
                        });
                    })
                    .build(&t.kit)
                    .key(format!("call-favorite-video-{}", user.as_str())),
            )
            .child(
                IconButton::new(&glyphs::CLOSE)
                    .variant(IconButtonVariant::GhostMuted)
                    .label(remove_label.clone())
                    .help(remove_label)
                    .on_press(move |s: &mut AppUiState| {
                        s.toggle_call_favorite(&remove_user);
                    })
                    .build(&t.kit)
                    .key(format!("call-favorite-remove-{}", user.as_str())),
            );
        section = section.child(row_el);
    }
    section
}

pub fn favorites_overlay(s: &AppUiState, t: &WhatsAppTheme, layer: &mut Vec<El>) {
    let Some(dialog) = s.calls.favorites_dialog.as_ref() else {
        return;
    };
    let k = &t.kit;
    let search = TextInput::new(&dialog.query)
        .placeholder("Search contacts")
        .label("Search contacts")
        .clear_button()
        .width(None)
        .on_edit(|s: &mut AppUiState| {
            if let Some(dialog) = s.calls.favorites_dialog.as_mut() {
                &mut dialog.query
            } else {
                &mut s.composer.composer_draft
            }
        })
        .build(k)
        .with_a11y_actions()
        .key("calls-favorites-search");
    let contacts = filtered_contacts(s, &dialog.query.text);
    let mut list = col()
        .key("calls-favorites-list")
        .w_full()
        .gap(2.0)
        .max_h(320.0)
        .scroll(ScrollSpec::default()).on_scroll_offset(|_| crate::ui::widgets::note_scroll_activity());
    if contacts.is_empty() {
        list = list.child(
            text("No contacts found")
                .font(typo::UI)
                .color(t.text_secondary)
                .w_full()
                .py(18.0)
                .align(rune::Align::Center),
        );
    }
    for contact in contacts {
        let user = contact.id.clone();
        let name = contact.display_name();
        let checked = s.settings.is_call_favorite(user.as_str());
        let initials = initials_of(&name);
        let mark = if checked {
            el().size(20.0, 20.0)
                .radius(10.0)
                .center()
                .a11y_hidden()
                .fill(t.accent)
                .child(icon(&glyphs::CHECK_SMALL, 14.0).color(t.on_accent))
        } else {
            el().size(20.0, 20.0)
                .radius(10.0)
                .center()
                .a11y_hidden()
                .border(1.5, t.text_secondary.alpha(0.7))
        };
        let fav_user = user.clone();
        list = list.child(
            row()
                .key(format!("calls-favorite-option-{}", user.as_str()))
                .role("checkbox")
                .label(name.clone())
                .checked(checked)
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
                    s.toggle_call_favorite(&fav_user);
                })
                .child(photo_avatar(
                    s,
                    t,
                    user.as_str(),
                    &initials,
                    contact.avatar_path.as_deref(),
                    32.0,
                    2.0,
                ))
                .child(
                    text(name)
                        .font(typo::UI)
                        .color(t.text)
                        .grow(1.0)
                        .shrink()
                        .min_w(0.0)
                        .truncate(),
                )
                .child(mark),
        );
    }
    let footer = row().w_full().gap(8.0).child(el().grow(1.0)).child(
        Button::new("Done")
            .variant(ButtonVariant::Submit)
            .on_press(|s: &mut AppUiState| s.close_call_favorites())
            .build(k)
            .key("calls-favorites-close"),
    );
    let body = col()
        .key(FAVORITES_PANEL_KEY)
        .w_full()
        .gap(10.0)
        .child(search)
        .child(
            text("Pick contacts you call often. They appear at the top of Calls.")
                .font(typo::CAPTION)
                .color(t.text_secondary)
                .wrap()
                .w_full(),
        )
        .child(list);
    Dialog::new("calls-favorites", "Favorite contacts")
        .open(true)
        .width(420.0)
        .fit()
        .body_padded(true)
        .child(body)
        .footer(footer)
        .on_close(|s: &mut AppUiState| s.close_call_favorites())
        .build(k, layer);
}
