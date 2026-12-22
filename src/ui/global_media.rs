use rune::{Color, Cursor, Cx, El, Icon, ScrollSpec, TextStyle, col, el, icon, row, text};
use rune_kit::{Button, ButtonVariant, ScrollBar, Spinner, glyphs};

use crate::domain::{
    ChatId, MediaMeta, MediaStatus, MediaViewFilter, MediaViewSort, MessageId, MessageItem,
    MessageKind, message_urls,
};
use crate::theme::WhatsAppTheme;
use crate::ui::format::{
    format_file_size, format_month, format_time, open_link, phone_display,
};
use crate::ui::gallery::{file_extension_badge, link_domain, thumbnail_layer};
use crate::ui::media_actions::{
    go_to_media_message, request_global_media_download, selection_checkbox, selection_toolbar,
};
use crate::ui::root::{NAV_RAIL_WIDTH, sidebar_width};
use crate::ui::state::{AppUiState, GlobalMediaEvent, GlobalMediaPhase, NavSection};
use crate::ui::typo;
use crate::ui::widgets::open_external;

const PAD: f32 = 16.0;
const TILE_GAP: f32 = 6.0;


mod items;

use items::{item_row, visual_tile};
fn is_visual(message: &MessageItem) -> bool {
    matches!(
        message.kind,
        MessageKind::Image { .. } | MessageKind::Video { .. }
    )
}

fn group_by_month(messages: &[MessageItem]) -> Vec<(String, Vec<&MessageItem>)> {
    let mut groups: Vec<(String, Vec<&MessageItem>)> = Vec::new();
    for message in messages {
        let month = format_month(message.timestamp);
        match groups.last_mut() {
            Some((existing, list)) if existing == &month => list.push(message),
            _ => groups.push((month, vec![message])),
        }
    }
    groups
}

fn month_section(
    s: &AppUiState,
    t: &WhatsAppTheme,
    label: &str,
    messages: &[&MessageItem],
    tile: f32,
) -> El {
    let mut section = col()
        .key(format!("global-media-month/{label}"))
        .w_full()
        .gap(8.0)
        .child(
            row()
                .w_full()
                .gap(8.0)
                .center_y()
                .child(
                    text(label.to_owned())
                        .font(typo::SECTION)
                        .color(t.text_secondary)
                        .grow(1.0),
                )
                .child(
                    text(messages.len().to_string())
                        .font(typo::META)
                        .color(t.text_secondary),
                ),
        );
    let visuals: Vec<&MessageItem> = messages
        .iter()
        .copied()
        .filter(|message| is_visual(message))
        .collect();
    if !visuals.is_empty() {
        let mut grid = col().w_full().gap(TILE_GAP);
        for chunk in visuals.chunks(3) {
            let mut line = row().gap(TILE_GAP);
            for message in chunk {
                line = line.child(visual_tile(s, t, message, tile, 2.0));
            }
            grid = grid.child(line);
        }
        section = section.child(grid);
    }
    for message in messages.iter().copied().filter(|m| !is_visual(m)) {
        section = section.child(item_row(s, t, message));
    }
    section
}

fn media_content(s: &AppUiState, t: &WhatsAppTheme, cx: &mut Cx<AppUiState>) -> El {
    let (win_w, _) = cx.window_size();
    let side_w = sidebar_width(s.settings.sidebar_width, win_w);
    let center_w = (win_w - NAV_RAIL_WIDTH - side_w - 3.0).max(280.0);
    let tile = ((center_w - 2.0 * PAD - 2.0 * TILE_GAP) / 3.0)
        .clamp(84.0, 190.0)
        .floor();
    let view = &s.media_view;
    if view.phase == GlobalMediaPhase::Loading && view.messages.is_empty() {
        return col()
            .w_full()
            .grow(1.0)
            .center()
            .gap(12.0)
            .child(Spinner::new().size(24.0).color(t.accent).build(&t.kit))
            .child(text("Loading media…").font(typo::UI).color(t.text_secondary));
    }
    if view.messages.is_empty() {
        return col()
            .w_full()
            .grow(1.0)
            .center()
            .gap(6.0)
            .padding(32.0)
            .child(
                text("No media yet")
                    .font(typo::HEADING)
                    .color(t.text),
            )
            .child(
                text("Photos, videos, documents and links from your chats will appear here.")
                    .font(typo::UI)
                    .color(t.text_secondary)
                    .align(rune::Align::Center)
                    .max_w(340.0),
            );
    }
    let mut body = col()
        .key("global-media-body")
        .w_full()
        .px(PAD)
        .py(12.0)
        .gap(14.0);
    if view.sort == MediaViewSort::Largest {
        body = body.child(
            text("Largest first".to_owned())
                .font(typo::SECTION)
                .color(t.text_secondary),
        );
        for message in &view.messages {
            body = body.child(item_row(s, t, message));
        }
    } else {
        for (month, messages) in group_by_month(&view.messages) {
            body = body.child(month_section(s, t, &month, &messages, tile));
        }
    }
    if view.has_more {
        let more = if view.loading_more {
            el().w_full().py(12.0).center().child(
                Spinner::new().size(20.0).color(t.accent).build(&t.kit),
            )
        } else {
            el().w_full().py(8.0).center().child(
                Button::new("Load more")
                    .variant(ButtonVariant::Outline)
                    .on_press(|s: &mut AppUiState| {
                        s.media_view_step(GlobalMediaEvent::LoadMore);
                    })
                    .build(&t.kit),
            )
        };
        body = body.child(more);
    }
    body
}

pub fn global_media_view(s: &AppUiState, t: &WhatsAppTheme, cx: &mut Cx<AppUiState>) -> El {
    let filter = s.media_view.filter;
    let sort = s.media_view.sort;
    let mut pane = col()
        .key("global-media")
        .w_full()
        .h_full()
        .min_h(0.0)
        .fill(t.chat_bg)
        .child(
            row()
                .key("global-media-header")
                .w_full()
                .min_h(60.0)
                .px(PAD)
                .py(10.0)
                .gap(8.0)
                .center_y()
                .fill(t.header)
                .border_sides([0.0, 0.0, 1.0, 0.0], t.separator)
                .child(
                    col()
                        .grow(1.0)
                        .shrink()
                        .min_w(0.0)
                        .gap(1.0)
                        .child(
                            text("Media".to_owned())
                                .font(typo::TITLE)
                                .color(t.text)
                                .truncate(),
                        )
                        .child(
                            text(format!(
                                "{} · {} · All chats",
                                filter.label(),
                                sort.label()
                            ))
                            .font(typo::CAPTION)
                            .color(t.text_secondary)
                            .truncate(),
                        ),
                )
                .child(
                    el().key("global-media-refresh").child(
                        Button::new("Refresh")
                            .variant(ButtonVariant::Ghost)
                            .on_press(|s: &mut AppUiState| {
                                s.open_global_media();
                            })
                            .build(&t.kit),
                    ),
                ),
        );
    if let Some(toolbar) = selection_toolbar(s, t) {
        pane = pane.child(toolbar);
    }
    pane.child(
        el().key("global-media-scroll-host")
            .w_full()
            .grow(1.0)
            .min_h(0.0)
            .child(
                el().key("global-media-scroll")
                    .w_full()
                    .h_full()
                    .min_h(0.0)
                    .scroll(ScrollSpec::default())
                    .on_at_bottom(|s: &mut AppUiState, at: bool| {
                        if at {
                            s.media_view_step(GlobalMediaEvent::LoadMore);
                        }
                    })
                    .child(media_content(s, t, cx))
                    .scroll_bar(&t.kit),
            ),
    )
}

fn sidebar_choice(
    t: &WhatsAppTheme,
    key: &str,
    label: &str,
    selected: bool,
    on_press: impl Fn(&mut AppUiState) + 'static,
) -> El {
    el().key(key)
        .w_full()
        .h(32.0)
        .px(10.0)
        .center_y()
        .gap(8.0)
        .radius(8.0)
        .role("button")
        .label(label.to_owned())
        .a11y_selected(selected)
        .focusable(true)
        .press_on_return()
        .cursor(Cursor::Pointer)
        .fill(if selected {
            t.row_selected
        } else {
            Color::default()
        })
        .hover(t.tok.hover)
        .press(t.tok.press)
        .on_press(on_press)
        .child(
            text(label.to_owned())
                .font(typo::UI)
                .color(if selected { t.accent } else { t.text })
                .grow(1.0)
                .shrink()
                .min_w(0.0)
                .truncate(),
        )
        .child(
            icon(&glyphs::CHECK_SMALL, 14.0)
                .color(if selected { t.accent } else { Color::default() }),
        )
}

pub fn media_sidebar_view(s: &AppUiState, t: &WhatsAppTheme) -> El {
    let filter = s.media_view.filter;
    let sort = s.media_view.sort;
    let mut list = col().w_full().gap(2.0).child(
        el().px(8.0)
            .pt(4.0)
            .pb(4.0)
            .child(text("Type").font(typo::SECTION).color(t.text_secondary)),
    );
    for option in MediaViewFilter::ALL {
        list = list.child(sidebar_choice(
            t,
            &format!("media-filter-{}", option.label().to_lowercase()),
            option.label(),
            filter == option,
            move |s: &mut AppUiState| {
                s.media_view_step(GlobalMediaEvent::SetFilter(option));
            },
        ));
    }
    list = list.child(
        el().px(8.0)
            .pt(12.0)
            .pb(4.0)
            .child(text("Sort").font(typo::SECTION).color(t.text_secondary)),
    );
    for option in MediaViewSort::ALL {
        list = list.child(sidebar_choice(
            t,
            &format!("media-sort-{}", option.label().to_lowercase()),
            option.label(),
            sort == option,
            move |s: &mut AppUiState| {
                s.media_view_step(GlobalMediaEvent::SetSort(option));
            },
        ));
    }
    list = list.child(
        el().px(12.0)
            .pt(14.0)
            .child(
                text("Media from locked chats stays hidden here.")
                    .font(typo::META)
                    .color(t.text_secondary)
                    .wrap()
                    .w_full(),
            ),
    );
    col()
        .key("media-sidebar")
        .w_full()
        .h_full()
        .min_h(0.0)
        .fill(t.sidebar)
        .child(
            row()
                .key("media-sidebar-header")
                .w_full()
                .h(56.0)
                .px(18.0)
                .center_y()
                .child(
                    text("Media")
                        .font(typo::TITLE)
                        .color(t.text),
                ),
        )
        .child(el().w_full().h(1.0).fill(t.separator))
        .child(
            el().w_full()
                .grow(1.0)
                .min_h(0.0)
                .scroll(ScrollSpec::default())
                .child(el().w_full().px(8.0).py(10.0).child(list))
                .scroll_bar(&t.kit),
        )
}

pub fn ensure_global_media_open(s: &mut AppUiState) {
    if s.chat_list.nav_section == NavSection::Media && !s.media_view.is_open() {
        s.open_global_media();
    }
}
