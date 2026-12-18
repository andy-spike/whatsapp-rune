use super::*;

pub(super) fn locked_header(s: &AppUiState, t: &WhatsAppTheme) -> El {
    let k = &t.kit;
    let back = IconButton::new(&BACK_ICON)
        .variant(IconButtonVariant::GhostMuted)
        .label("Back to chats")
        .help("Back to chats")
        .on_press(|s: &mut AppUiState, tx: &mut Tx| {
            tx.instant();
            set_filter(s, ChatFilter::All);
        })
        .build(k);
    let mut header = row()
        .key("locked-header")
        .w_full()
        .h(52.0)
        .pl(12.0)
        .pr(12.0)
        .gap(8.0)
        .center_y()
        .child(el().key("locked-back").child(back))
        .child(
            text("Locked chats")
                .font(typo::HEADING)
                .color(t.text)
                .grow(1.0),
        )
        .child(
            el().key("locked-passcode").child(
                Button::new("Passcode…")
                    .variant(ButtonVariant::Ghost)
                    .on_press(open_passcode_dialog)
                    .build(k),
            ),
        );
    if s.has_chat_lock_passcode() {
        header = header.child(
            el().key("locked-lock-again").child(
                Button::new("Lock again")
                    .variant(ButtonVariant::Outline)
                    .on_press(|s: &mut AppUiState| {
                        s.lock_chat_access();
                    })
                    .build(k),
            ),
        );
    }
    header
}

pub(super) fn locked_gate(s: &AppUiState, t: &WhatsAppTheme) -> El {
    let k = &t.kit;
    let input = TextInput::new(&s.labels.lock_gate_input)
        .placeholder("Passcode")
        .label("Locked chats passcode")
        .secure()
        .plain()
        .text_style(typo::UI)
        .width(None)
        .on_edit(|s: &mut AppUiState| &mut s.labels.lock_gate_input)
        .on_submit(|s: &mut AppUiState, _tx| unlock_locked_chats(s))
        .build(k);
    let mut content = col()
        .key("locked-gate")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .px(24.0)
        .py(32.0)
        .gap(12.0)
        .items_center()
        .child(
            el().size(52.0, 52.0)
                .radius(26.0)
                .center()
                .fill(t.accent.alpha(0.14))
                .child(icon(&LOCK, 24.0).color(t.accent_ink)),
        )
        .child(text("Locked chats").font(typo::HEADING).color(t.text))
        .child(
            text("Enter your passcode to view locked chats on this computer.")
                .font(typo::UI)
                .color(t.text_secondary)
                .wrap()
                .align(rune::Align::Center),
        )
        .child(el().key("locked-gate-input").w_full().child(input));
    if let Some(error) = s.labels.lock_access.error() {
        content = content.child(
            text(error.to_owned())
                .key("locked-gate-error")
                .font(typo::CAPTION)
                .color(t.danger),
        );
    }
    content
        .child(
            el().key("locked-gate-unlock").child(
                Button::new("Unlock")
                    .variant(ButtonVariant::Submit)
                    .on_press(unlock_locked_chats)
                    .build(k),
            ),
        )
        .child(
            el().key("locked-gate-back").child(
                Button::new("Back to chats")
                    .variant(ButtonVariant::Ghost)
                    .on_press(|s: &mut AppUiState| set_filter(s, ChatFilter::All))
                    .build(k),
            ),
        )
}

pub(super) fn archived_header(t: &WhatsAppTheme) -> El {
    let back = IconButton::new(&BACK_ICON)
        .variant(IconButtonVariant::GhostMuted)
        .label("Back to chats")
        .help("Back to chats")
        .on_press(|s: &mut AppUiState, tx: &mut Tx| {
            tx.instant();
            set_filter(s, ChatFilter::All);
        })
        .build(&t.kit);
    row()
        .key("archived-header")
        .w_full()
        .h(52.0)
        .pl(18.0)
        .pr(16.0)
        .gap(12.0)
        .center_y()
        .child(el().key("archived-back").w(AVATAR).center().child(back))
        .child(text("Archived").font(typo::HEADING).color(t.text))
}

pub(super) fn locked_entry(s: &AppUiState, t: &WhatsAppTheme) -> Option<El> {
    if s.chat_list.filter != ChatFilter::All {
        return None;
    }
    let locked = s.chat_list.chats.iter().filter(|c| c.locked).count();
    if locked == 0 {
        return None;
    }
    let line = row()
        .w_full()
        .h(50.0)
        .px(8.0)
        .gap(12.0)
        .center_y()
        .radius(10.0)
        .hover(t.tok.hover)
        .press(t.tok.press)
        .child(
            el().size(AVATAR, 26.0)
                .center()
                .child(icon(&LOCK, 22.0).color(t.accent)),
        )
        .child(
            text(format!("Locked chats ({locked})"))
                .font(typo::ROW_TITLE)
                .color(t.text)
                .grow(1.0)
                .shrink()
                .min_w(0.0),
        );
    Some(
        el().key("locked-entry")
            .role("button")
            .label(format!("Locked chats, {locked} locked"))
            .focusable(true)
            .press_on_return()
            .press_on_down()
            .cursor(rune::Cursor::Pointer)
            .w_full()
            .h(56.0)
            .px(10.0)
            .center_y()
            .child(line)
            .on_press(|s: &mut AppUiState, tx: &mut Tx| {
                tx.instant();
                set_filter(s, ChatFilter::Locked);
            }),
    )
}

pub(super) fn archived_entry(s: &AppUiState, t: &WhatsAppTheme) -> Option<El> {
    if s.chat_list.filter != ChatFilter::All {
        return None;
    }
    let archived = s
        .chat_list
        .chats
        .iter()
        .filter(|c| c.archived && !c.locked)
        .count();
    if archived == 0 {
        return None;
    }
    let unread = s
        .chat_list
        .chats
        .iter()
        .filter(|c| c.archived && !c.locked && c.unread_count > 0)
        .count();
    let mut line = row()
        .w_full()
        .h(50.0)
        .px(8.0)
        .gap(12.0)
        .center_y()
        .radius(10.0)
        .hover(t.tok.hover)
        .press(t.tok.press)
        .child(
            el().size(AVATAR, 26.0)
                .center()
                .child(icon(&ARCHIVE_ICON, 24.0).color(t.accent)),
        )
        .child(
            text("Archived")
                .font(typo::ROW_TITLE)
                .color(t.text)
                .grow(1.0)
                .shrink()
                .min_w(0.0),
        );
    if unread > 0 {
        line = line.child(
            el().h(20.0).min_w(20.0).px(6.0).center().child(
                text(unread.to_string())
                    .font(typo::META_STRONG)
                    .color(t.accent),
            ),
        );
    }
    Some(
        el().key("archived-entry")
            .role("button")
            .label(if unread > 0 {
                format!("Archived, {unread} unread")
            } else {
                "Archived".to_owned()
            })
            .focusable(true)
            .press_on_return()
            .press_on_down()
            .cursor(rune::Cursor::Pointer)
            .w_full()
            .h(56.0)
            .px(10.0)
            .center_y()
            .child(line)
            .on_press(|s: &mut AppUiState, tx: &mut Tx| {
                tx.instant();
                set_filter(s, ChatFilter::Archived);
            }),
    )
}
