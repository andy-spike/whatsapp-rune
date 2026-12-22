use super::*;

fn labels_hash(s: &AppUiState) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    for label in &s.labels.items {
        label.id.hash(&mut h);
        label.name.hash(&mut h);
        label.color.hash(&mut h);
    }
    h.finish()
}

pub fn visible_chat_indices_rc(s: &AppUiState) -> Rc<Vec<usize>> {
    let mut key_hasher = std::collections::hash_map::DefaultHasher::new();
    s.chat_list.chats_version.hash(&mut key_hasher);
    s.chat_list.chats.len().hash(&mut key_hasher);
    s.chat_list.filter.discriminant().hash(&mut key_hasher);
    if let ChatFilter::Label(id) = &s.chat_list.filter {
        id.hash(&mut key_hasher);
    }
    let key = key_hasher.finish();
    let cached = {
        let cache = s.chat_list.visible_cache.borrow();
        cache.as_ref().and_then(|(cached_key, order)| {
            (*cached_key == key).then(|| Rc::clone(order))
        })
    };
    if let Some(order) = cached {
        return order;
    }
    let mut order: Vec<usize> = (0..s.chat_list.chats.len())
        .filter(|&i| s.chat_list.filter.matches(&s.chat_list.chats[i]))
        .collect();
    if !order
        .is_sorted_by(|&a, &b| s.chat_list.chats[a].sort_key() <= s.chat_list.chats[b].sort_key())
    {
        order.sort_by(|&a, &b| {
            s.chat_list.chats[a]
                .sort_key()
                .cmp(&s.chat_list.chats[b].sort_key())
        });
    }
    let order = Rc::new(order);
    *s.chat_list.visible_cache.borrow_mut() = Some((key, Rc::clone(&order)));
    order
}

pub fn visible_chat_indices(s: &AppUiState) -> Vec<usize> {
    visible_chat_indices_rc(s).as_ref().clone()
}

pub(super) fn chat_list(s: &AppUiState, t: &WhatsAppTheme, scale: f32) -> El {
    let order = visible_chat_indices_rc(s);
    let archived = archived_entry(s, t);
    let locked = locked_entry(s, t);
    let label_id = match &s.chat_list.filter {
        ChatFilter::Label(id) => Some(id.clone()),
        _ => None,
    };
    let labeled_count = label_id
        .as_deref()
        .map_or(0, |id| s.label_messages.count_for(id));
    let labeled_row = label_id
        .clone()
        .filter(|_| labeled_count > 0)
        .map(|id| labeled_messages_entry(t, &id, labeled_count));
    if order.is_empty() && archived.is_none() && locked.is_none() && labeled_row.is_none() {
        if s.chat_list.chats.is_empty()
            && s.chat_list.filter == ChatFilter::All
            && matches!(
                s.session.connection,
                ConnectionState::Connecting | ConnectionState::Syncing { .. }
            )
        {
            return loading_chat_list(s, t);
        }
        return empty_state(s, t);
    }

    let labels_hash = labels_hash(s);
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    s.chat_list.chats_version.hash(&mut hasher);
    s.chat_list.filter.discriminant().hash(&mut hasher);
    if let ChatFilter::Label(id) = &s.chat_list.filter {
        id.hash(&mut hasher);
    }
    labeled_count.hash(&mut hasher);
    s.label_messages.label().hash(&mut hasher);
    labels_hash.hash(&mut hasher);
    let version = hasher.finish();

    let count = order.len();
    let theme: &'static WhatsAppTheme =
        WhatsAppTheme::cached_with_prefs(t.dark, t.increase_contrast);
    let key_order = Rc::clone(&order);
    let now = now_ts();

    let mut scroll = col()
        .key("chat-scroll")
        .w_full()
        .grow(1.0)
        .shrink()
        .min_h(0.0)
        .scroll(ScrollSpec::default()).on_scroll_offset(|_| crate::ui::widgets::note_scroll_activity())
        .children(locked)
        .children(archived);
    if let Some(row) = labeled_row {
        scroll = scroll.child(row);
    }
    scroll
        .child(
            col()
                .key("chat-rows")
                .w_full()
                .py(4.0)
                .growth(GrowthSpec::default())
                .virtual_rows_version(version)
                .virtual_rows(
                    count,
                    ROW_HEIGHT,
                    move |s: &AppUiState, i| -> Cow<'_, str> {
                        match key_order.get(i).and_then(|&idx| s.chat_list.chats.get(idx)) {
                            Some(chat) => Cow::Owned(chat_row_key(chat)),
                            None => Cow::Owned(format!("chat-missing-{i}")),
                        }
                    },
                    move |s: &AppUiState, i| match order
                        .get(i)
                        .and_then(|&idx| s.chat_list.chats.get(idx))
                    {
                        Some(chat) => {
                            let row_key = chat_row_key(chat);
                            let row_version =
                                chat_row_version(s, chat, theme, scale, now, labels_hash);
                            memo(row_key, row_version, || {
                                chat_row(s, chat, theme, scale, now)
                            })
                        }
                        None => el().h(ROW_HEIGHT),
                    },
                ),
        )
        .scroll_bar(&t.kit)
}

fn labeled_messages_entry(t: &WhatsAppTheme, label_id: &str, count: usize) -> El {
    let label = if count == 1 {
        "1 labeled message".to_owned()
    } else {
        format!("{count} labeled messages")
    };
    let id = label_id.to_owned();
    el().key("labeled-messages-entry")
        .role("button")
        .label(label.clone())
        .focusable(true)
        .press_on_return()
        .press_on_down()
        .cursor(rune::Cursor::Pointer)
        .w_full()
        .h(56.0)
        .px(10.0)
        .center_y()
        .child(
            row()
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
                        .child(icon(&LABELS, 22.0).color(t.accent)),
                )
                .child(
                    text(label)
                        .font(typo::ROW_TITLE)
                        .color(t.text)
                        .grow(1.0)
                        .shrink()
                        .min_w(0.0)
                        .truncate(),
                ),
        )
        .on_press(move |s: &mut AppUiState, tx: &mut Tx| {
            tx.instant();
            s.open_labeled_messages(id.clone());
        })
}

fn chat_row_version(
    s: &AppUiState,
    chat: &ChatSummary,
    t: &WhatsAppTheme,
    scale: f32,
    now: i64,
    labels_hash: u64,
) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    chat.id.hash(&mut h);
    chat.title.hash(&mut h);
    chat.initials.hash(&mut h);
    chat.avatar_path.hash(&mut h);
    if chat.last_mentions.is_empty() {
        chat.last_message_preview.hash(&mut h);
    } else {
        format_chat_preview(s, chat).hash(&mut h);
    }
    chat.last_sender.hash(&mut h);
    chat.last_media.hash(&mut h);
    chat.last_message_ts.hash(&mut h);
    chat.last_message_outgoing.hash(&mut h);
    chat.last_receipt.hash(&mut h);
    chat.unread_count.hash(&mut h);
    chat.pinned.hash(&mut h);
    chat.is_muted(now).hash(&mut h);
    chat.favorite.hash(&mut h);
    chat.locked.hash(&mut h);
    chat.label_ids.hash(&mut h);
    labels_hash.hash(&mut h);
    chat.typing_users.hash(&mut h);
    let is_active = s.chat.active_chat.id() == Some(&chat.id);
    is_active.hash(&mut h);
    if is_active && !s.composer.is_editing() {
        s.composer.composer_draft.text.hash(&mut h);
    } else {
        s.composer.drafts.get(&chat.id).hash(&mut h);
    }
    t.dark.hash(&mut h);
    t.increase_contrast.hash(&mut h);
    scale.to_bits().hash(&mut h);
    s.runtime.image_cache.is_some().hash(&mut h);
    (now / 60).hash(&mut h);
    h.finish()
}

pub(crate) fn chat_row_key(chat: &ChatSummary) -> String {
    format!("chat-{}", chat.id)
}

fn loading_chat_list(s: &AppUiState, t: &WhatsAppTheme) -> El {
    let status = match &s.session.connection {
        ConnectionState::Connecting => "Connecting to your phone…".to_owned(),
        ConnectionState::Syncing { progress: None } => "Downloading recent chats…".to_owned(),
        ConnectionState::Syncing {
            progress: Some(progress),
        } => format!(
            "Downloading chats · {:.0}%",
            progress.clamp(0.0, 1.0) * 100.0
        ),
        _ => "Downloading recent chats…".to_owned(),
    };
    let sk = t.text.alpha(if t.dark { 0.10 } else { 0.08 });
    let widths = [
        (116.0, 168.0),
        (144.0, 136.0),
        (96.0, 184.0),
        (132.0, 124.0),
        (108.0, 160.0),
        (150.0, 142.0),
        (104.0, 130.0),
    ];
    let mut list = col()
        .key("chat-list-loading")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .clip_soft(0.0)
        .child(
            row()
                .w_full()
                .px(16.0)
                .py(12.0)
                .gap(10.0)
                .center_y()
                .role("status")
                .label(status.clone())
                .child(
                    el().a11y_hidden().child(
                        Loader::new()
                            .size(14.0)
                            .color(t.accent)
                            .essential(true)
                            .build(&t.kit),
                    ),
                )
                .child(text(status).font(typo::UI_STRONG).color(t.text_secondary)),
        );
    for (i, (name_w, msg_w)) in widths.into_iter().enumerate() {
        list = list.child(
            row()
                .key(format!("chat-skeleton-{i}"))
                .w_full()
                .h(ROW_HEIGHT)
                .px(14.0)
                .gap(12.0)
                .center_y()
                .child(Skeleton::new().circle(AVATAR).color(sk).build(&t.kit))
                .child(
                    col()
                        .grow(1.0)
                        .min_w(0.0)
                        .gap(9.0)
                        .child(
                            row()
                                .w_full()
                                .min_w(0.0)
                                .center_y()
                                .gap(8.0)
                                .child(
                                    el().w_full().min_w(0.0).max_w(name_w).child(
                                        Skeleton::new()
                                            .height(12.0)
                                            .radius(6.0)
                                            .color(sk)
                                            .build(&t.kit),
                                    ),
                                )
                                .child(el().grow(1.0))
                                .child(
                                    Skeleton::new()
                                        .size(30.0, 10.0)
                                        .radius(5.0)
                                        .color(sk)
                                        .build(&t.kit),
                                ),
                        )
                        .child(
                            el().w_full().min_w(0.0).max_w(msg_w).child(
                                Skeleton::new()
                                    .height(10.0)
                                    .radius(5.0)
                                    .color(sk)
                                    .build(&t.kit),
                            ),
                        ),
                ),
        );
    }
    list
}

fn empty_state(s: &AppUiState, t: &WhatsAppTheme) -> El {
    let (title, detail) = match (&s.session.connection, &s.chat_list.filter) {
        (ConnectionState::Syncing { .. } | ConnectionState::Connecting, ChatFilter::All) => (
            "Loading your chats",
            "Messages appear here as your phone syncs.",
        ),
        (_, ChatFilter::All) => ("No chats yet", "Start a conversation from your phone."),
        (_, ChatFilter::Unread) => ("You're all caught up", "No unread chats."),
        (_, ChatFilter::Groups) => ("No groups", "Groups you join will show up here."),
        (_, ChatFilter::Archived) => (
            "No archived chats",
            "Archive a chat to keep it out of the way.",
        ),
        (_, ChatFilter::Favorites) => (
            "No favorite chats",
            "Add a chat to favorites from its menu.",
        ),
        (_, ChatFilter::Locked) => ("No locked chats", "Lock a chat to hide it here."),
        (_, ChatFilter::Label(_)) => (
            "No chats in this list",
            "Assign this label from a chat's menu.",
        ),
    };
    col()
        .key("chat-list-empty")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .px(32.0)
        .gap(6.0)
        .center()
        .child(text(title).font(typo::HEADING).color(t.text))
        .child(
            text(detail)
                .font(typo::UI)
                .color(t.text_secondary)
                .wrap()
                .align(rune::Align::Center),
        )
}

fn chat_row(s: &AppUiState, chat: &ChatSummary, t: &WhatsAppTheme, scale: f32, now: i64) -> El {
    let selected = s.chat.active_chat.id() == Some(&chat.id);
    let unread = chat.unread_count > 0;
    let muted = chat.is_muted(now);

    let time_color = if unread && !muted {
        t.accent
    } else {
        t.text_secondary
    };
    let mut top = row().w_full().min_w(0.0).gap(8.0).center_y().child(
        text(phone_display(&chat.title))
            .font(if unread {
                typo::ROW_TITLE_UNREAD
            } else {
                typo::ROW_TITLE
            })
            .color(t.text)
            .grow(1.0)
            .shrink()
            .min_w(0.0)
            .truncate(),
    );
    for label in s
        .labels
        .items
        .iter()
        .filter(|label| chat.label_ids.contains(&label.id))
        .take(3)
    {
        top = top.child(
            el().size(7.0, 7.0)
                .radius(3.5)
                .fill(label_color(t, label.color))
                .help(label.name.clone()),
        );
    }
    if chat.favorite {
        top = top.child(
            icon(&glyphs::STAR_FILLED, 13.0)
                .color(t.accent)
                .help("Favorite"),
        );
    }
    top = top.child(
        text(short_timestamp(chat.last_message_ts, now))
            .font(if unread {
                typo::META_STRONG
            } else {
                typo::META
            })
            .color(time_color),
    );

    let draft = if selected {
        (!s.composer.is_editing() && !s.composer.composer_draft.text.trim().is_empty())
            .then_some(s.composer.composer_draft.text.as_str())
    } else {
        s.composer
            .drafts
            .get(&chat.id)
            .map(String::as_str)
            .filter(|d| !d.trim().is_empty())
    };

    let mut bottom = row().w_full().min_w(0.0).gap(4.0).center_y();
    if let Some(typing) = typing_label(chat) {
        bottom = bottom.child(
            text(typing)
                .font(typo::UI_STRONG)
                .color(t.accent)
                .grow(1.0)
                .shrink()
                .min_w(0.0)
                .truncate(),
        );
    } else if let Some(draft_text) = draft {
        bottom = bottom
            .child(text("Draft:").font(typo::UI_STRONG).color(t.accent))
            .child(
                text(draft_text.trim().replace('\n', " "))
                    .font(typo::UI)
                    .color(t.text_secondary)
                    .grow(1.0)
                    .shrink()
                    .min_w(0.0)
                    .truncate(),
            );
    } else {
        if chat.last_message_outgoing
            && let Some(receipt) = chat.last_receipt
        {
            bottom = bottom.child(receipt_mark(receipt, t, 15.0));
        }
        if chat.kind == ChatKind::Group
            && !chat.last_message_outgoing
            && let Some(sender) = chat.last_sender.as_deref()
        {
            bottom = bottom.child(
                text(format!(
                    "{}:",
                    phone_display(crate::domain::first_name(sender))
                ))
                .font(typo::UI_STRONG)
                .color(t.text_secondary)
                .max_w(140.0)
                .truncate(),
            );
        }
        if let Some(media) = chat.last_media {
            let size = if matches!(media, MediaPreview::VoiceCall | MediaPreview::VideoCall) {
                14.0
            } else {
                15.0
            };
            bottom = bottom.child(icon(media_glyph(media), size).color(t.text_secondary));
        }
        bottom = bottom.child(
            text(format_chat_preview(s, chat))
                .font(typo::UI)
                .color(t.text_secondary)
                .grow(1.0)
                .shrink()
                .min_w(0.0)
                .truncate(),
        );
    }
    if muted {
        bottom = bottom.child(icon(&MUTED, 15.0).color(t.text_secondary).help("Muted"));
    }
    if chat.pinned {
        bottom = bottom.child(icon(&PIN, 15.0).color(t.text_secondary).help("Pinned"));
    }
    if unread {
        bottom = bottom.child(unread_badge(chat.unread_count, muted, t));
    }

    let (fill, hover) = row_surface(t, selected);
    let id = chat.id.clone();
    let menu_id = chat.id.clone();
    row()
        .key(chat_row_key(chat))
        .role("button")
        .label(phone_display(&chat.title))
        .focusable(true)
        .press_on_return()
        .press_on_down()
        .preserve_focus_on_press(true)
        .w_full()
        .h(ROW_HEIGHT)
        .px(10.0)
        .center_y()
        .child(
            row()
                .w_full()
                .h(ROW_HEIGHT - 6.0)
                .px(8.0)
                .gap(12.0)
                .center_y()
                .radius(10.0)
                .fill(fill)
                .hover(hover)
                .press(t.tok.press)
                .child(chat_avatar(s, chat, t, AVATAR, scale))
                .child(
                    col()
                        .grow(1.0)
                        .shrink()
                        .min_w(0.0)
                        .gap(3.0)
                        .child(top)
                        .child(bottom),
                ),
        )
        .on_press(move |s: &mut AppUiState, tx: &mut Tx| {
            tx.instant();
            s.select_chat(id.clone());
        })
        .on_secondary_press(move |s: &mut AppUiState, at: PointerPress, _tx| {
            let _ = s
                .dialogs
                .context_menu
                .step(DialogEvent::Open(ContextMenuState {
                    target: ContextMenuTarget::Chat(menu_id.clone()),
                    at,
                }));
        })
}

fn media_glyph(media: MediaPreview) -> &'static rune::Icon {
    match media {
        MediaPreview::Photo => &IMAGE_ICON,
        MediaPreview::Video => &VIDEO_ICON,
        MediaPreview::Voice => &glyphs::MIC,
        MediaPreview::Audio => &MUSIC_ICON,
        MediaPreview::Document => &DOCUMENT_ICON,
        MediaPreview::Sticker => &STICKER_ICON,
        MediaPreview::VoiceCall => &crate::ui::active_call::VOICE_CALL_ICON,
        MediaPreview::VideoCall => &crate::ui::active_call::VIDEO_CALL_ICON,
    }
}

pub fn typing_label(chat: &ChatSummary) -> Option<String> {
    match chat.typing_users.as_slice() {
        [] => None,
        [_] if chat.kind == ChatKind::Direct => Some("typing…".into()),
        [one] => Some(format!("{one} is typing…")),
        [a, b] => Some(format!("{a} and {b} are typing…")),
        many => Some(format!("{} people are typing…", many.len())),
    }
}

pub(crate) fn receipt_mark(receipt: ReceiptState, t: &WhatsAppTheme, size: f32) -> El {
    match receipt {
        ReceiptState::Pending => icon(&glyphs::CLOCK, size - 2.0)
            .color(t.text_secondary)
            .help("Sending"),
        ReceiptState::Sent => icon(&TICK_SINGLE, size)
            .color(t.text_secondary)
            .help("Sent"),
        ReceiptState::Delivered => icon(&TICK_DOUBLE, size)
            .color(t.text_secondary)
            .help("Delivered"),
        ReceiptState::Read => icon(&TICK_DOUBLE, size).color(t.read_tick).help("Read"),
        ReceiptState::Failed => icon(&glyphs::WARNING, size - 2.0)
            .color(t.danger)
            .help("Not sent"),
    }
}

pub(crate) fn unread_badge(count: u32, muted: bool, t: &WhatsAppTheme) -> El {
    let label = if count > 999 {
        "999+".to_owned()
    } else {
        count.to_string()
    };
    let (fill, ink) = if muted {
        (t.text_secondary, t.sidebar)
    } else {
        (t.accent, t.on_accent)
    };
    row()
        .key("unread")
        .role("status")
        .label(format!("{count} unread"))
        .h(20.0)
        .min_w(20.0)
        .px(6.0)
        .radius(10.0)
        .center()
        .fill(fill)
        .child(text(label).font(typo::BADGE).color(ink))
}

pub fn short_timestamp(ts: i64, now: i64) -> String {
    if ts <= 0 {
        return String::new();
    }
    format_chat_timestamp(ts, now)
}
