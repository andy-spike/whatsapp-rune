use super::*;

fn truncate_chars(input: &str, max: usize) -> String {
    if input.chars().count() <= max {
        return input.to_owned();
    }
    let mut out: String = input.chars().take(max.saturating_sub(1)).collect();
    out.push('…');
    out
}

pub fn link_domain(url: &str) -> String {
    let rest = url.split_once("://").map_or(url, |(_, rest)| rest);
    let host = rest
        .split(['/', '?', '#'])
        .next()
        .unwrap_or(rest)
        .rsplit('@')
        .next()
        .unwrap_or(rest);
    let host = host.split(':').next().unwrap_or(host);
    let host = host.trim_start_matches("www.");
    if host.is_empty() {
        url.to_owned()
    } else {
        host.to_owned()
    }
}

fn urls_match(a: &str, b: &str) -> bool {
    let clean = |value: &str| {
        value
            .trim()
            .trim_end_matches(['.', ',', ';', ':', '!', '?', ')', ']', '}'])
            .to_ascii_lowercase()
    };
    clean(a) == clean(b)
}

fn link_snippet(message: &MessageItem) -> String {
    let raw = message
        .kind
        .searchable_text()
        .unwrap_or_else(|| message.kind.preview());
    let collapsed = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    truncate_chars(&collapsed, 220)
}

pub fn collect_gallery_links(messages: &[MessageItem]) -> Vec<GalleryLink> {
    let mut out = Vec::new();
    for message in messages {
        if message.deleted {
            continue;
        }
        let urls = message_urls(message);
        for url in urls {
            let preview = message.link_preview.as_ref().filter(|preview| {
                urls_match(&preview.url, &url)
                    || preview
                        .canonical_url
                        .as_deref()
                        .is_some_and(|canonical| urls_match(canonical, &url))
            });
            let title = preview
                .and_then(|preview| preview.title.clone())
                .map(|title| title.trim().to_owned())
                .filter(|title| !title.is_empty());
            let domain = link_domain(&url);
            out.push(GalleryLink {
                message_id: message.id.clone(),
                snippet: link_snippet(message),
                timestamp: message.timestamp,
                sender: sender_label(message),
                domain,
                title,
                url,
            });
        }
    }
    out
}

pub(super) fn links_list(
    s: &AppUiState,
    t: &WhatsAppTheme,
    chat: &ChatId,
    messages: &[MessageItem],
    now: i64,
) -> El {
    let links = collect_gallery_links(messages);
    if links.is_empty() {
        return empty_panel(
            t,
            "gallery-links-empty",
            "No links yet",
            "Links shared in this chat will appear here.",
        );
    }
    let mut list = col()
        .key("gallery-links")
        .w_full()
        .px(GALLERY_PAD)
        .py(8.0)
        .gap(2.0);
    for (index, link) in links.iter().enumerate() {
        list = list.child(link_row(s, t, chat, link, index, now));
    }
    list
}

fn link_row(
    s: &AppUiState,
    t: &WhatsAppTheme,
    chat: &ChatId,
    link: &GalleryLink,
    index: usize,
    now: i64,
) -> El {
    let url = link.url.clone();
    let title = link.title.clone().unwrap_or_else(|| link.domain.clone());
    let mut top = row()
        .w_full()
        .gap(6.0)
        .center_y()
        .child(icon(&LINK_ICON, 14.0).color(t.link))
        .child(
            text(title)
                .font(typo::UI_STRONG)
                .color(t.text)
                .grow(1.0)
                .shrink()
                .min_w(0.0)
                .truncate(),
        );
    if link.title.is_some() {
        top = top.child(
            text(link.domain.clone())
                .font(typo::META)
                .color(t.link)
                .shrink(),
        );
    }
    let main = col()
        .key(format!("gallery-link-{}-{index}", link.message_id))
        .role("link")
        .label(link.url.clone())
        .help(link.url.clone())
        .focusable(true)
        .press_on_return()
        .press_on_down()
        .cursor(Cursor::Pointer)
        .grow(1.0)
        .shrink()
        .min_w(0.0)
        .gap(2.0)
        .on_press(move |_s: &mut AppUiState| open_link(&url))
        .child(top);
    let mut body = main.child(
        text(link.url.clone())
            .font(typo::META)
            .color(t.link)
            .truncate(),
    );
    if !link.snippet.is_empty() {
        body = body.child(
            text(link.snippet.clone())
                .font(typo::CAPTION)
                .color(t.text_secondary)
                .wrap_anywhere()
                .max_lines(2)
                .w_full(),
        );
    }
    body = body.child(
        text(format!("{} · {}", link.sender, {
            let date = format_date_divider(link.timestamp, now);
            let time = format_time(link.timestamp);
            format!("{date} · {time}")
        }))
        .font(typo::META)
        .color(t.text_secondary)
        .truncate(),
    );
    let selected = s
        .media
        .gallery
        .state()
        .is_some_and(|gallery| gallery.is_selected(chat, &link.message_id));
    let select_chat = chat.clone();
    let select_id = link.message_id.clone();
    let select = selection_checkbox(
        format!("gallery-link-select-{}-{index}", link.message_id),
        selected,
        "Select link message",
        t,
        false,
        move |s: &mut AppUiState| {
            s.toggle_gallery_selection(&select_chat, &select_id);
        },
    );
    row()
        .key(format!("gallery-link-row-{index}"))
        .w_full()
        .py(8.0)
        .px(4.0)
        .gap(8.0)
        .center_y()
        .radius(8.0)
        .hover(t.tok.hover)
        .child(select)
        .child(body)
        .child(jump_button(
            t,
            format!("gallery-link-jump-{}-{index}", link.message_id),
            chat.clone(),
            link.message_id.clone(),
        ))
}
