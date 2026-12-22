use super::*;

pub(super) fn quick_actions(s: &AppUiState, t: &WhatsAppTheme, chat_id: &ChatId) -> El {
    let summary = s.active_chat_summary();
    let muted = summary.is_some_and(|c| c.is_muted(now_ts()));
    let pinned = summary.is_some_and(|c| c.pinned);
    let archived = summary.is_some_and(|c| c.archived);
    let favorite = summary.is_some_and(|c| c.favorite);
    let locked = summary.is_some_and(|c| c.locked);
    let version = version_of(|h| {
        hash_theme(t, h);
        chat_id.hash(h);
        muted.hash(h);
        pinned.hash(h);
        archived.hash(h);
        favorite.hash(h);
        locked.hash(h);
    });
    rune::memo("info-actions", version, || {
        quick_actions_body(s, t, chat_id)
    })
}

fn quick_actions_body(s: &AppUiState, t: &WhatsAppTheme, chat_id: &ChatId) -> El {
    let summary = s.active_chat_summary();
    let muted = summary.is_some_and(|c| c.is_muted(now_ts()));
    let pinned = summary.is_some_and(|c| c.pinned);
    let archived = summary.is_some_and(|c| c.archived);
    let favorite = summary.is_some_and(|c| c.favorite);
    let locked = summary.is_some_and(|c| c.locked);

    let (a, b, c, d, e) = (
        chat_id.clone(),
        chat_id.clone(),
        chat_id.clone(),
        chat_id.clone(),
        chat_id.clone(),
    );
    section(t, "info-actions")
        .gap(14.0)
        .child(setting_row(
            t,
            "info-mute",
            "Mute notifications",
            None,
            Toggle::new(muted).on_toggle(move |s: &mut AppUiState| {
                set_muted(s, &a, if muted { None } else { Some(MUTED_FOREVER) })
            }),
        ))
        .child(setting_row(
            t,
            "info-pin",
            "Pin chat",
            None,
            Toggle::new(pinned).on_toggle(move |s: &mut AppUiState| set_pinned(s, &b, !pinned)),
        ))
        .child(setting_row(
            t,
            "info-archive",
            "Archive chat",
            None,
            Toggle::new(archived)
                .on_toggle(move |s: &mut AppUiState| set_archived(s, &c, !archived)),
        ))
        .child(setting_row(
            t,
            "info-favorite",
            "Favorite chat",
            None,
            Toggle::new(favorite)
                .on_toggle(move |s: &mut AppUiState| set_favorite(s, &d, !favorite)),
        ))
        .child(setting_row(
            t,
            "info-lock",
            "Lock chat",
            None,
            Toggle::new(locked).on_toggle(move |s: &mut AppUiState| set_locked(s, &e, !locked)),
        ))
}

pub(super) const EPHEMERAL_OPTIONS: [(&str, &str, u32); 4] = [
    ("Off", "info-ephemeral-off", 0),
    ("24 hours", "info-ephemeral-24h", 86_400),
    ("7 days", "info-ephemeral-7d", 604_800),
    ("90 days", "info-ephemeral-90d", 7_776_000),
];

pub(super) fn disappearing(s: &AppUiState, t: &WhatsAppTheme, chat_id: &ChatId) -> El {
    let current = s
        .active_chat_summary()
        .map_or(0, |summary| summary.ephemeral_expiration);
    let version = version_of(|h| {
        hash_theme(t, h);
        chat_id.hash(h);
        current.hash(h);
    });
    rune::memo("info-disappearing", version, || {
        disappearing_body(s, t, chat_id)
    })
}

fn disappearing_body(s: &AppUiState, t: &WhatsAppTheme, chat_id: &ChatId) -> El {
    let current = s
        .active_chat_summary()
        .map_or(0, |summary| summary.ephemeral_expiration);
    let mut options = row().w_full().gap(6.0).flex_wrap();
    for (label, key, secs) in EPHEMERAL_OPTIONS {
        let selected = current == secs;
        let chat = chat_id.clone();
        let ink = if selected { t.accent } else { t.text_secondary };
        let button = el()
            .key(key)
            .h(28.0)
            .px(10.0)
            .center_y()
            .radius(14.0)
            .fill(if selected {
                t.accent.alpha(0.14)
            } else {
                t.text.alpha(0.05)
            })
            .role("radio")
            .label(label)
            .a11y_selected(selected)
            .focusable(true)
            .press_on_return()
            .cursor(Cursor::Pointer)
            .hover(t.tok.hover)
            .press(t.tok.press)
            .child(text(label).font(LABEL).color(ink))
            .on_press(move |s: &mut AppUiState| {
                if let Some(summary) = s.chat_mut(&chat) {
                    summary.ephemeral_expiration = secs;
                }
                s.dispatch(UiCommand::SetDisappearingTimer {
                    chat: chat.clone(),
                    duration_secs: secs,
                });
            });
        options = options.child(button);
    }
    section(t, "info-disappearing")
        .gap(10.0)
        .child(text("Disappearing messages").font(BODY).color(t.text))
        .child(
            text("New messages disappear after the selected time")
                .font(META)
                .color(t.text_secondary)
                .wrap()
                .w_full(),
        )
        .child(options)
}

pub(super) fn action_row(
    t: &WhatsAppTheme,
    key: &str,
    glyph: &'static rune::Icon,
    label: &str,
    danger: bool,
    on_press: impl Fn(&mut AppUiState) + 'static,
) -> El {
    let ink = if danger { t.danger } else { t.text_secondary };
    row()
        .key(key)
        .role("button")
        .label(label.to_owned())
        .focusable(true)
        .press_on_return()
        .press_on_down()
        .cursor(Cursor::Pointer)
        .w_full()
        .py(8.0)
        .px(6.0)
        .gap(12.0)
        .center_y()
        .radius(8.0)
        .hover(t.tok.hover)
        .press(t.tok.press)
        .on_press(on_press)
        .child(icon(glyph, 18.0).color(ink))
        .child(
            text(label.to_owned())
                .font(BODY)
                .color(if danger { t.danger } else { t.text })
                .grow(1.0)
                .shrink()
                .min_w(0.0),
        )
}

pub(super) fn chat_actions(t: &WhatsAppTheme, chat_id: &ChatId) -> El {
    let version = version_of(|h| {
        hash_theme(t, h);
        chat_id.hash(h);
    });
    rune::memo("info-chat-actions", version, || {
        chat_actions_body(t, chat_id)
    })
}

fn chat_actions_body(t: &WhatsAppTheme, chat_id: &ChatId) -> El {
    let starred_chat = chat_id.clone();
    let labels_chat = chat_id.clone();
    let export_chat = chat_id.clone();
    let clear_chat = chat_id.clone();
    section(t, "info-chat-actions")
        .gap(2.0)
        .child(action_row(
            t,
            "info-starred",
            &glyphs::STAR_FILLED,
            "Starred messages",
            false,
            move |s| {
                crate::ui::starred::open_starred(s, Some(starred_chat.clone()));
            },
        ))
        .child(action_row(
            t,
            "info-labels",
            &LABELS,
            "Labels…",
            false,
            move |s| {
                open_chat_labels(s, labels_chat.clone());
            },
        ))
        .child(action_row(
            t,
            "info-export-chat",
            &glyphs::FILE,
            "Export chat",
            false,
            move |s| {
                crate::ui::export::request_export_chat(s, export_chat.clone());
            },
        ))
        .child(action_row(
            t,
            "info-clear-chat",
            &glyphs::CIRCLE_X,
            "Clear chat",
            true,
            move |s| {
                s.request_clear_chat(clear_chat.clone());
            },
        ))
}

pub(super) fn current_contact_name(
    s: &AppUiState,
    chat_id: &ChatId,
    contact: Option<&ContactInfo>,
) -> String {
    contact
        .and_then(|c| c.name.clone())
        .or_else(|| contact.and_then(|c| c.push_name.clone()))
        .or_else(|| s.active_chat_summary().map(|c| c.title.clone()))
        .map(|name| phone_display(&name))
        .unwrap_or_else(|| {
            format_jid_phone(chat_id.as_str()).unwrap_or_else(|| chat_id.to_string())
        })
}

pub(super) fn save_contact_name(s: &mut AppUiState, chat_id: &ChatId) {
    let full_name = s.contacts.contact_name_input.text.trim().to_owned();
    if full_name.is_empty() {
        s.push_toast("Enter a contact name", true);
        return;
    }
    let first_name = crate::domain::first_name(&full_name).to_owned();
    let _ = s.contacts.contact_editing.step(EditEvent::Stop);
    s.contacts.contact_name_input = rune::TextEdit::default();
    s.dispatch(UiCommand::SaveContact {
        user: UserId::new(chat_id.0.clone()),
        full_name,
        first_name,
    });
}

pub(super) fn contact_actions(
    s: &AppUiState,
    t: &WhatsAppTheme,
    chat_id: &ChatId,
    contact: Option<&ContactInfo>,
) -> El {
    let editing = s.contacts.contact_editing.is_editing();
    let blocked = s
        .contacts
        .blocklist
        .contains(&UserId::new(chat_id.0.clone()));
    let version = version_of(|h| {
        hash_theme(t, h);
        chat_id.hash(h);
        editing.hash(h);
        blocked.hash(h);
        if editing {
            s.contacts.contact_name_input.hash(h);
        } else {
            if let Some(contact) = contact {
                contact.name.hash(h);
                contact.push_name.hash(h);
            }
            if let Some(summary) = s.active_chat_summary() {
                summary.title.hash(h);
            }
        }
    });
    rune::memo("info-contact-actions", version, || {
        contact_actions_body(s, t, chat_id, contact)
    })
}

fn contact_actions_body(
    s: &AppUiState,
    t: &WhatsAppTheme,
    chat_id: &ChatId,
    contact: Option<&ContactInfo>,
) -> El {
    let mut card = section(t, "info-contact-actions").gap(4.0);
    if s.contacts.contact_editing.is_editing() {
        let submit_chat = chat_id.clone();
        let input = TextInput::new(&s.contacts.contact_name_input)
            .placeholder("Contact name")
            .label("Contact name")
            .plain()
            .text_style(typo::BODY)
            .width(None)
            .on_edit(|s: &mut AppUiState| &mut s.contacts.contact_name_input)
            .on_submit(move |s: &mut AppUiState, _tx| save_contact_name(s, &submit_chat))
            .build(&t.kit)
            .key("info-contact-name");
        let buttons = row()
            .w_full()
            .gap(8.0)
            .child(el().grow(1.0))
            .child(
                el().key("info-contact-cancel").child(
                    Button::new("Cancel")
                        .variant(ButtonVariant::Ghost)
                        .on_press(|s: &mut AppUiState| {
                            let _ = s.contacts.contact_editing.step(EditEvent::Stop);
                            s.contacts.contact_name_input = rune::TextEdit::default();
                        })
                        .build(&t.kit),
                ),
            )
            .child(
                el().key("info-contact-save").child(
                    Button::new("Save")
                        .variant(ButtonVariant::Submit)
                        .disabled(s.contacts.contact_name_input.text.trim().is_empty())
                        .on_press({
                            let save_chat = chat_id.clone();
                            move |s: &mut AppUiState| {
                                save_contact_name(s, &save_chat);
                            }
                        })
                        .build(&t.kit),
                ),
            );
        card = card.child(input).child(buttons);
        return card;
    }

    let current = current_contact_name(s, chat_id, contact);
    let edit_name = current.clone();
    card = card.child(action_row(
        t,
        "info-contact-edit",
        &crate::ui::format::EDIT_ICON,
        "Edit contact name",
        false,
        move |s| {
            let _ = s.contacts.contact_editing.step(EditEvent::Start);
            s.contacts.contact_name_input = rune::TextEdit::new(edit_name.clone());
            s.contacts.contact_name_input.focused = true;
        },
    ));
    if chat_id.as_str().ends_with("@s.whatsapp.net") {
        let remove_user = UserId::new(chat_id.0.clone());
        card = card.child(action_row(
            t,
            "info-remove-contact",
            &crate::ui::media::TRASH_ICON,
            "Remove contact",
            true,
            move |s| {
                let _ = s.contacts.contact_editing.step(EditEvent::Stop);
                s.contacts.contact_name_input = rune::TextEdit::default();
                s.dispatch(UiCommand::RemoveContact {
                    user: remove_user.clone(),
                });
            },
        ));
    }
    let verify_user = UserId::new(chat_id.0.clone());
    let verify_name = current.clone();
    card = card.child(
        row()
            .key("info-verify-security")
            .role("button")
            .label("Encryption: Verify security code")
            .focusable(true)
            .press_on_return()
            .press_on_down()
            .cursor(Cursor::Pointer)
            .w_full()
            .py(8.0)
            .px(6.0)
            .gap(12.0)
            .center_y()
            .radius(8.0)
            .hover(t.tok.hover)
            .press(t.tok.press)
            .on_press(move |s: &mut AppUiState| {
                gallery::open_security_code(s, verify_user.clone(), verify_name.clone());
            })
            .child(icon(&glyphs::LOCK, 18.0).color(t.text_secondary))
            .child(
                col()
                    .grow(1.0)
                    .shrink()
                    .min_w(0.0)
                    .gap(1.0)
                    .child(text("Encryption").font(BODY).color(t.text))
                    .child(
                        text("Verify security code")
                            .font(META)
                            .color(t.text_secondary),
                    ),
            ),
    );
    let user = UserId::new(chat_id.0.clone());
    let blocked = s.contacts.blocklist.contains(&user);
    let block_user = user.clone();
    card = card.child(action_row(
        t,
        "info-block",
        &crate::ui::media::TRASH_ICON,
        if blocked {
            "Unblock contact"
        } else {
            "Block contact"
        },
        !blocked,
        move |s| {
            if blocked {
                s.unblock_contact(block_user.clone());
            } else {
                s.request_block_contact(block_user.clone());
            }
        },
    ));
    let report_chat = chat_id.clone();
    let report_name = current;
    card = card.child(action_row(
        t,
        "info-report",
        &glyphs::WARNING,
        "Report spam",
        true,
        move |s| {
            s.open_report_dialog(report_chat.clone(), None, report_name.clone());
        },
    ));
    card
}
