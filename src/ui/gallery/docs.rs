use super::*;

pub fn file_extension_badge(file_name: &str) -> String {
    let ext = file_name.rsplit_once('.').map(|(_, ext)| ext).unwrap_or("");
    let badge: String = ext
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .take(5)
        .collect::<String>()
        .to_uppercase();
    if badge.is_empty() {
        "FILE".to_owned()
    } else {
        badge
    }
}

fn timestamp_meta(message: &MessageItem, now: i64) -> String {
    let date = format_date_divider(message.timestamp, now);
    let time = format_time(message.timestamp);
    let sender = sender_label(message);
    if sender.is_empty() {
        format!("{date} · {time}")
    } else {
        format!("{sender} · {date} · {time}")
    }
}

pub(super) fn docs_list(
    s: &AppUiState,
    t: &WhatsAppTheme,
    messages: &[MessageItem],
    now: i64,
) -> El {
    let docs: Vec<&MessageItem> = messages
        .iter()
        .filter(|message| {
            !message.deleted
                && !message.view_once
                && matches!(message.kind, MessageKind::Document { .. })
        })
        .collect();
    if docs.is_empty() {
        return empty_panel(
            t,
            "gallery-docs-empty",
            "No documents yet",
            "Documents shared in this chat will appear here.",
        );
    }
    let mut list = col()
        .key("gallery-docs")
        .w_full()
        .px(GALLERY_PAD)
        .py(8.0)
        .gap(2.0);
    for message in docs {
        list = list.child(doc_row(s, t, message, now));
    }
    list
}

fn doc_row(s: &AppUiState, t: &WhatsAppTheme, message: &MessageItem, now: i64) -> El {
    let MessageKind::Document {
        media,
        file_name,
        caption: _,
    } = &message.kind
    else {
        return el();
    };
    let badge = file_extension_badge(file_name);
    let ready = ready_local_path(s, media);
    let mut meta_parts = Vec::new();
    if let Some(size) = media.size_bytes {
        meta_parts.push(format_file_size(size));
    }
    meta_parts.push(timestamp_meta(message, now));
    let info = col()
        .grow(1.0)
        .shrink()
        .min_w(0.0)
        .gap(2.0)
        .child(
            text(file_name.clone())
                .font(typo::UI_STRONG)
                .color(t.text)
                .wrap_anywhere()
                .max_lines(2)
                .w_full(),
        )
        .child(
            text(meta_parts.join(" · "))
                .font(typo::META)
                .color(t.text_secondary)
                .truncate(),
        );
    let action = if let Some(path) = ready {
        el().key(format!("gallery-doc-action-{}", message.id))
            .role("button")
            .label(format!("Open {file_name}"))
            .focusable(true)
            .press_on_return()
            .cursor(Cursor::Pointer)
            .h(28.0)
            .px(10.0)
            .center()
            .radius(14.0)
            .border(1.0, t.separator)
            .hover(t.tok.hover)
            .press(t.tok.press)
            .child(text("Open").font(typo::LABEL).color(t.accent))
            .on_press(move |s: &mut AppUiState| open_external(s, &path))
    } else if media.status == MediaStatus::DeletedPermanently {
        el().key(format!("gallery-doc-action-{}", message.id))
            .h(28.0)
            .px(10.0)
            .center()
            .child(
                text("Media deleted")
                    .font(typo::LABEL)
                    .color(t.text_secondary),
            )
    } else if matches!(media.status, MediaStatus::Downloading(_)) {
        el().key(format!("gallery-doc-action-{}", message.id))
            .h(28.0)
            .px(10.0)
            .center()
            .radius(14.0)
            .border(1.0, t.separator)
            .child(
                text("Downloading…")
                    .font(typo::LABEL)
                    .color(t.text_secondary),
            )
    } else {
        let chat = message.chat_id.clone();
        let id = message.id.clone();
        let label = if media.status == MediaStatus::Deleted {
            "Download again"
        } else {
            "Download"
        };
        el().key(format!("gallery-doc-action-{}", message.id))
            .role("button")
            .label(format!("{label} {file_name}"))
            .focusable(true)
            .press_on_return()
            .cursor(Cursor::Pointer)
            .h(28.0)
            .px(10.0)
            .center()
            .radius(14.0)
            .border(1.0, t.separator)
            .hover(t.tok.hover)
            .press(t.tok.press)
            .child(text(label).font(typo::LABEL).color(t.accent))
            .on_press(move |s: &mut AppUiState| {
                let _ = s.request_gallery_download(&chat, &id);
            })
    };
    let selected = s
        .media
        .gallery
        .state()
        .is_some_and(|gallery| gallery.is_selected(&message.chat_id, &message.id));
    let select_chat = message.chat_id.clone();
    let select_id = message.id.clone();
    let select = selection_checkbox(
        format!("gallery-doc-select-{}", message.id),
        selected,
        &format!("Select {file_name}"),
        t,
        false,
        move |s: &mut AppUiState| {
            s.toggle_gallery_selection(&select_chat, &select_id);
        },
    );
    row()
        .key(format!("gallery-doc-{}", message.id))
        .w_full()
        .py(8.0)
        .px(4.0)
        .gap(10.0)
        .center_y()
        .radius(8.0)
        .hover(t.tok.hover)
        .child(select)
        .child(
            el().size(40.0, 40.0)
                .radius(8.0)
                .center()
                .fill(t.accent.alpha(0.12))
                .child(
                    text(badge)
                        .font(TextStyle::new(10.0, 700.0))
                        .color(t.accent_ink),
                ),
        )
        .child(info)
        .child(action)
        .child(jump_button(
            t,
            format!("gallery-doc-jump-{}", message.id),
            message.chat_id.clone(),
            message.id.clone(),
        ))
}
