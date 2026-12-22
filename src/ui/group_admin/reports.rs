use super::*;

pub fn reports_section(
    s: &AppUiState,
    t: &WhatsAppTheme,
    chat: &ChatId,
    group: &GroupInfo,
) -> Option<El> {
    if !is_group_admin(s, group) || !group.allow_admin_reports {
        return None;
    }
    let k = &t.kit;
    let refresh_chat = chat.clone();
    let mut card = panel(t, "group-reported").child(
        row()
            .key("group-reported-header")
            .w_full()
            .gap(8.0)
            .center_y()
            .child(
                text("Reported messages")
                    .font(typo::SECTION)
                    .color(t.text_secondary)
                    .grow(1.0),
            )
            .child(
                Button::new("Refresh")
                    .variant(ButtonVariant::Ghost)
                    .on_press(move |s: &mut AppUiState| {
                        s.groups.reported_messages_loaded.remove(&refresh_chat);
                        s.dispatch(UiCommand::FetchReportedMessages {
                            chat: refresh_chat.clone(),
                        });
                    })
                    .build(k)
                    .key("group-reported-refresh"),
            ),
    );
    match s.groups.reported_messages.get(chat) {
        Some(reports) if reports.is_empty() => {
            card = card.child(
                text("No reported messages")
                    .key("group-reported-empty")
                    .font(typo::CAPTION)
                    .color(t.text_secondary),
            );
        }
        Some(reports) => {
            for (index, report) in reports.iter().enumerate() {
                let preview = report
                    .preview
                    .clone()
                    .unwrap_or_else(|| "Message not stored on this device".to_owned());
                let reporters = if report.reporters.is_empty() {
                    "Reported".to_owned()
                } else {
                    format!("Reported by {}", report.reporters.join(", "))
                };
                let open_chat = chat.clone();
                let open_id = MessageId::new(report.message_id.clone());
                card = card.child(
                    row()
                        .key(format!("group-reported-row-{index}"))
                        .role("button")
                        .label(format!("Open reported message: {preview}"))
                        .focusable(true)
                        .press_on_return()
                        .cursor(Cursor::Pointer)
                        .w_full()
                        .gap(8.0)
                        .px(6.0)
                        .py(6.0)
                        .radius(8.0)
                        .hover(t.tok.hover)
                        .press(t.tok.press)
                        .on_press(move |s: &mut AppUiState| {
                            if s.chat.active_chat.id() != Some(&open_chat) {
                                s.select_chat(open_chat.clone());
                            }
                            s.request_reveal(open_chat.clone(), open_id.clone());
                        })
                        .child(
                            col()
                                .grow(1.0)
                                .shrink()
                                .min_w(0.0)
                                .gap(1.0)
                                .child(
                                    text(preview)
                                        .font(typo::BODY)
                                        .color(t.text)
                                        .truncate(),
                                )
                                .child(
                                    text(reporters)
                                        .font(typo::META)
                                        .color(t.text_secondary)
                                        .truncate(),
                                ),
                        ),
                );
            }
        }
        None => {
            let loaded = s.groups.reported_messages_loaded.contains(chat);
            card = card.child(
                text(if loaded {
                    "No reported messages"
                } else {
                    "Tap Refresh to load reported messages"
                })
                .key("group-reported-hint")
                .font(typo::CAPTION)
                .color(t.text_secondary),
            );
        }
    }
    Some(card)
}
