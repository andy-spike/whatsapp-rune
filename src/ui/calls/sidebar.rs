use std::borrow::Cow;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::rc::Rc;

use rune::{GrowthSpec, memo};

use super::*;
use crate::ui::widgets::status_badge;

fn is_call_locked_hidden(s: &AppUiState, call: &CallRecord) -> bool {
    if s.is_chat_locked_hidden(&call.chat_target()) {
        return true;
    }
    !call.is_group
        && call.chat_id.is_some()
        && s.is_chat_locked_hidden(&ChatId::new(call.peer_id.as_str()))
}

fn filtered_call_indices(s: &AppUiState) -> Vec<usize> {
    let mut indices: Vec<usize> = s
        .calls
        .records
        .iter()
        .enumerate()
        .filter(|(_, call)| !is_call_locked_hidden(s, call) && s.calls.call_filter.matches(call))
        .map(|(index, _)| index)
        .collect();
    indices.sort_by(|&a, &b| {
        let a = &s.calls.records[a];
        let b = &s.calls.records[b];
        b.started_at
            .cmp(&a.started_at)
            .then_with(|| a.call_id.cmp(&b.call_id))
    });
    indices
}

fn call_row_version(
    s: &AppUiState,
    t: &WhatsAppTheme,
    record: &CallRecord,
    scale: f32,
    now: i64,
) -> u64 {
    let mut hasher = DefaultHasher::new();
    record.call_id.hash(&mut hasher);
    record.peer_id.as_str().hash(&mut hasher);
    record.peer_name.hash(&mut hasher);
    call_name(s, record).hash(&mut hasher);
    record.chat_id.hash(&mut hasher);
    record.direction.hash(&mut hasher);
    record.is_video.hash(&mut hasher);
    record.is_group.hash(&mut hasher);
    record.outcome.hash(&mut hasher);
    record.started_at.hash(&mut hasher);
    record.duration_secs.hash(&mut hasher);
    s.calls
        .selected
        .is_selected(record.call_id.as_str())
        .hash(&mut hasher);
    call_avatar_path(s, record).hash(&mut hasher);
    t.dark.hash(&mut hasher);
    t.increase_contrast.hash(&mut hasher);
    scale.to_bits().hash(&mut hasher);
    s.runtime.image_cache.is_some().hash(&mut hasher);
    (now / 60).hash(&mut hasher);
    hasher.finish()
}

pub(super) fn filter_pill(t: &WhatsAppTheme, filter: CallFilter, active: bool) -> El {
    el().key(format!(
        "calls-filter-{}",
        filter.label().to_ascii_lowercase()
    ))
    .role("button")
    .label(format!("{} calls", filter.label()))
    .focusable(true)
    .press_on_return()
    .cursor(Cursor::Pointer)
    .px(12.0)
    .py(5.0)
    .radius(14.0)
    .fill(if active {
        t.accent.alpha(if t.dark { 0.18 } else { 0.12 })
    } else {
        Color::default()
    })
    .border(
        1.0,
        if active {
            t.accent.alpha(0.6)
        } else {
            t.separator
        },
    )
    .hover(t.tok.hover)
    .press(t.tok.press)
    .on_press(move |s: &mut AppUiState| {
        s.calls_step(CallEvent::SetFilter(filter));
    })
    .child(
        text(filter.label().to_owned())
            .font(typo::CAPTION_STRONG)
            .color(if active { t.accent } else { t.text_secondary }),
    )
}

pub(super) fn call_row(
    s: &AppUiState,
    t: &WhatsAppTheme,
    record: &CallRecord,
    scale: f32,
    now: i64,
) -> El {
    let selected = s.calls.selected.is_selected(record.call_id.as_str());
    let name = call_name(s, record);
    let initials = initials_of(&name);
    let avatar_path = call_avatar_path(s, record);
    let avatar_id = record.chat_target();
    let call_id = record.call_id.clone();
    let name_for_label = name.clone();
    let timestamp = relative_time(record.started_at, now);
    let status_color = call_status_color(t, record);
    let status_label = call_status_label(record);
    let missed = record.outcome == CallOutcome::Missed;
    let mut meta = row()
        .w_full()
        .gap(6.0)
        .center_y()
        .child(
            icon(
                if record.is_video {
                    &VIDEO_ICON
                } else {
                    &VOICE_ICON
                },
                14.0,
            )
            .color(if missed { t.danger } else { t.text_secondary }),
        )
        .child(
            text(status_label)
                .font(typo::META)
                .color(status_color)
                .shrink()
                .min_w(0.0)
                .truncate(),
        );
    if record.is_group {
        meta = meta.child(
            text("Group".to_owned())
                .font(typo::META)
                .color(t.text_secondary),
        );
    }
    if let Some(duration) = record.duration_secs {
        meta = meta.child(
            text(format_call_duration(duration))
                .font(typo::META)
                .color(t.text_secondary),
        );
    }
    let info = col()
        .grow(1.0)
        .shrink()
        .min_w(0.0)
        .gap(2.0)
        .child(
            row()
                .w_full()
                .gap(6.0)
                .center_y()
                .child(
                    text(name)
                        .font(typo::ROW_TITLE)
                        .color(t.text)
                        .grow(1.0)
                        .shrink()
                        .min_w(0.0)
                        .truncate(),
                )
                .child(text(timestamp).font(typo::META).color(if missed {
                    t.danger
                } else {
                    t.text_secondary
                })),
        )
        .child(meta);
    row()
        .key(format!("call-row-{}", record.call_id))
        .role("button")
        .label(name_for_label)
        .focusable(true)
        .press_on_return()
        .press_on_down()
        .cursor(Cursor::Pointer)
        .w_full()
        .px(12.0)
        .py(8.0)
        .gap(10.0)
        .center_y()
        .radius(10.0)
        .fill(if selected {
            t.row_selected
        } else {
            Color::default()
        })
        .hover(t.tok.hover)
        .press(t.tok.press)
        .on_press(move |s: &mut AppUiState| s.select_call(call_id.clone()))
        .child(photo_avatar(
            s,
            t,
            avatar_id.as_str(),
            &initials,
            avatar_path.as_deref(),
            42.0,
            scale,
        ))
        .child(info)
}

pub(super) fn empty_sidebar(t: &WhatsAppTheme, title: &str, subtitle: &str) -> El {
    col()
        .key("calls-empty-sidebar")
        .w_full()
        .grow(1.0)
        .px(24.0)
        .gap(10.0)
        .center()
        .child(
            el().size(48.0, 48.0)
                .radius(24.0)
                .center()
                .fill(t.row_selected)
                .child(icon(&CALLS_ICON, 22.0).color(t.accent)),
        )
        .child(text(title.to_owned()).font(typo::HEADING).color(t.text))
        .child(
            text(subtitle.to_owned())
                .font(typo::UI)
                .color(t.text_secondary)
                .align(rune::Align::Center)
                .wrap()
                .w_full(),
        )
}

pub fn calls_sidebar_view(s: &AppUiState, t: &WhatsAppTheme, cx: &mut Cx<AppUiState>) -> El {
    let scale = cx.env().scale;
    let k = &t.kit;
    let mut header = row()
        .key("calls-header")
        .w_full()
        .h(56.0)
        .px(16.0)
        .pr(10.0)
        .gap(8.0)
        .center_y()
        .child(text("Calls".to_owned()).font(typo::TITLE).color(t.text))
        .child(el().grow(1.0));
    header = header.child(
        Button::new("New call link")
            .variant(ButtonVariant::Ghost)
            .on_press(|s: &mut AppUiState| crate::ui::active_call::open_call_link_dialog(s))
            .build(k)
            .key("calls-new-link"),
    );
    let has_visible_calls = s
        .calls
        .records
        .iter()
        .any(|call| !is_call_locked_hidden(s, call));
    if has_visible_calls {
        header = header.child(
            Button::new("Clear")
                .variant(ButtonVariant::Ghost)
                .on_press(|s: &mut AppUiState| s.request_clear_call_logs())
                .build(k)
                .key("calls-clear"),
        );
    }
    let filters = row()
        .key("calls-filters")
        .w_full()
        .px(12.0)
        .pb(10.0)
        .gap(6.0)
        .center_y()
        .child(filter_pill(
            t,
            CallFilter::All,
            s.calls.call_filter == CallFilter::All,
        ))
        .child(filter_pill(
            t,
            CallFilter::Missed,
            s.calls.call_filter == CallFilter::Missed,
        ))
        .child(el().grow(1.0))
        .child(status_badge(t, "Experimental"));
    let body = if !has_visible_calls {
        if s.calls.load.is_loaded() {
            empty_sidebar(
                t,
                "No recent calls yet",
                "Voice and video calls synced from your phone will appear here.",
            )
        } else {
            empty_sidebar(t, "Loading calls…", "Your call history will appear here.")
        }
    } else {
        let calls = filtered_call_indices(s);
        if calls.is_empty() {
            empty_sidebar(t, "No missed calls", "You are all caught up.")
        } else {
            let call_count = calls.len();
            let mut version_hasher = DefaultHasher::new();
            call_count.hash(&mut version_hasher);
            (s.calls.call_filter == CallFilter::Missed).hash(&mut version_hasher);
            for &index in &calls {
                if let Some(record) = s.calls.records.get(index) {
                    record.call_id.hash(&mut version_hasher);
                }
            }
            let version = version_hasher.finish();
            let calls = Rc::new(calls);
            let key_calls = Rc::clone(&calls);
            let build_calls = calls;
            let theme: &'static WhatsAppTheme =
                WhatsAppTheme::cached_with_prefs(t.dark, t.increase_contrast);
            let now = now_ts();
            col()
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .scroll(ScrollSpec::default()).on_scroll_offset(|_| crate::ui::widgets::note_scroll_activity())
                .child(
                    col()
                        .key("calls-list")
                        .w_full()
                        .py(4.0)
                        .growth(GrowthSpec::default())
                        .virtual_rows_version(version)
                        .virtual_rows(
                            call_count,
                            60.0,
                            move |s: &AppUiState, index| -> Cow<'_, str> {
                                match key_calls
                                    .get(index)
                                    .and_then(|&record_index| s.calls.records.get(record_index))
                                {
                                    Some(record) => {
                                        Cow::Owned(format!("call-row-{}", record.call_id))
                                    }
                                    None => Cow::Owned(format!("call-row-missing-{index}")),
                                }
                            },
                            move |s: &AppUiState, index| match build_calls
                                .get(index)
                                .and_then(|&record_index| s.calls.records.get(record_index))
                            {
                                Some(record) => {
                                    let row_key = format!("call-row-{}", record.call_id);
                                    let row_version =
                                        call_row_version(s, theme, record, scale, now);
                                    memo(row_key, row_version, || {
                                        call_row(s, theme, record, scale, now)
                                    })
                                }
                                None => el().h(60.0),
                            },
                        ),
                )
                .scroll_bar(k)
        }
    };
    col()
        .key("calls-sidebar")
        .w_full()
        .h_full()
        .min_h(0.0)
        .fill(t.sidebar)
        .child(header)
        .child(filters)
        .child(super::favorites::favorites_section(s, t))
        .child(el().w_full().h(1.0).fill(t.separator))
        .child(body)
}
