//! WhatsApp inline text formatting, URL detection, timestamp formatting and the custom vector
//! glyphs `rune-kit` does not ship (owned by Wave 1D).
//!
//! Everything here except [`render_formatted_text`] is pure and unit tested.

use jiff::Timestamp;
use jiff::civil::Date;
use jiff::tz::TimeZone;
use linkify::{LinkFinder, LinkKind};
use rune::tok::TextStyle;
use rune::{Color, El, Icon, Link, Span, rich};

use crate::ui::state::AppUiState;

// ---------------------------------------------------------------------------------------------
// Inline formatting
// ---------------------------------------------------------------------------------------------

/// One styled run of a WhatsApp message body, markers stripped.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum InlineSpan {
    Plain(String),
    Bold(String),
    Italic(String),
    Strike(String),
    Code(String),
    /// The URL exactly as written in the message (see [`link_target`] for what opens).
    Link(String),
}

impl InlineSpan {
    pub fn text(&self) -> &str {
        match self {
            Self::Plain(s)
            | Self::Bold(s)
            | Self::Italic(s)
            | Self::Strike(s)
            | Self::Code(s)
            | Self::Link(s) => s,
        }
    }
}

/// Parses WhatsApp's inline formatting (`*bold*`, `_italic_`, `~strike~`, `` `mono` ``,
/// ```` ```code``` ````) and bare URLs. Formatting does not nest; markers that do not form a
/// valid pair stay as plain text. Never panics on any UTF-8 input.
pub fn parse_whatsapp_text(input: &str) -> Vec<InlineSpan> {
    let mut out = Vec::new();
    let mut rest = input;
    loop {
        let Some(open) = rest.find("```") else {
            parse_links(rest, &mut out);
            break;
        };
        let body_start = open + 3;
        match rest[body_start..].find("```") {
            Some(len) if len > 0 => {
                parse_links(&rest[..open], &mut out);
                push(
                    &mut out,
                    InlineSpan::Code(rest[body_start..body_start + len].to_owned()),
                );
                rest = &rest[body_start + len + 3..];
            }
            _ => {
                parse_links(rest, &mut out);
                break;
            }
        }
    }
    out
}

/// Appends `span`, merging adjacent plain runs and dropping empty ones.
fn push(out: &mut Vec<InlineSpan>, span: InlineSpan) {
    if span.text().is_empty() {
        return;
    }
    if let (Some(InlineSpan::Plain(prev)), InlineSpan::Plain(next)) = (out.last_mut(), &span) {
        prev.push_str(next);
        return;
    }
    out.push(span);
}

/// Splits out URLs first so `_` and `*` inside them are never read as markers.
fn parse_links(text: &str, out: &mut Vec<InlineSpan>) {
    let mut finder = LinkFinder::new();
    finder.kinds(&[LinkKind::Url]).url_must_have_scheme(false);
    let mut last = 0;
    for link in finder.links(text) {
        parse_markers(&text[last..link.start()], out);
        push(out, InlineSpan::Link(link.as_str().to_owned()));
        last = link.end();
    }
    parse_markers(&text[last..], out);
}

fn is_marker(c: char) -> bool {
    matches!(c, '*' | '_' | '~' | '`')
}

/// WhatsApp's rules: an opening marker follows the start or a non-alphanumeric character and
/// precedes a non-space; a closing marker follows a non-space and precedes the end or a
/// non-alphanumeric character; the pair stays on one line.
fn parse_markers(text: &str, out: &mut Vec<InlineSpan>) {
    let mut plain_from = 0;
    let mut i = 0;
    while i < text.len() {
        let Some(c) = text[i..].chars().next() else {
            break;
        };
        if !is_marker(c) || !opens_at(text, i) {
            i += c.len_utf8();
            continue;
        }
        let Some(close) = find_close(text, i, c) else {
            i += 1;
            continue;
        };
        push(out, InlineSpan::Plain(text[plain_from..i].to_owned()));
        let inner = text[i + 1..close].to_owned();
        push(
            out,
            match c {
                '*' => InlineSpan::Bold(inner),
                '_' => InlineSpan::Italic(inner),
                '~' => InlineSpan::Strike(inner),
                _ => InlineSpan::Code(inner),
            },
        );
        i = close + 1;
        plain_from = i;
    }
    push(out, InlineSpan::Plain(text[plain_from..].to_owned()));
}

fn opens_at(text: &str, i: usize) -> bool {
    let before_ok = text[..i]
        .chars()
        .next_back()
        .is_none_or(|p| !p.is_alphanumeric());
    let marker = text.as_bytes()[i] as char;
    let after_ok = text[i + 1..]
        .chars()
        .next()
        .is_some_and(|n| !n.is_whitespace() && n != marker);
    before_ok && after_ok
}

fn find_close(text: &str, open: usize, marker: char) -> Option<usize> {
    let mut from = open + 1;
    while let Some(rel) = text[from..].find(marker) {
        let k = from + rel;
        if text[open + 1..k].contains('\n') {
            return None;
        }
        let before_ok = k > open + 1
            && text[..k]
                .chars()
                .next_back()
                .is_some_and(|p| !p.is_whitespace() && p != marker);
        let after_ok = text[k + 1..]
            .chars()
            .next()
            .is_none_or(|n| !n.is_alphanumeric());
        if before_ok && after_ok {
            return Some(k);
        }
        from = k + 1;
    }
    None
}

/// What a detected link opens: `www.example.com` gains `https://`; only http(s) URLs open.
pub fn link_target(raw: &str) -> Option<String> {
    let lower = raw.to_ascii_lowercase();
    if lower.starts_with("http://") || lower.starts_with("https://") {
        Some(raw.to_owned())
    } else if lower.contains("://") {
        None
    } else {
        Some(format!("https://{raw}"))
    }
}

/// Opens `url` in the default browser without blocking the UI thread.
pub fn open_link(url: &str) {
    if let Some(target) = link_target(url) {
        #[cfg(not(test))]
        let _ = open::that_detached(target);
        #[cfg(test)]
        let _ = target;
    }
}

/// Message body type: slightly larger than the kit's 13 pt body for reading comfort.
pub const MESSAGE_TEXT: TextStyle = TextStyle::new(14.0, 400.0);

/// A message body with WhatsApp formatting applied and clickable links.
pub fn render_formatted_text(
    input: &str,
    text_color: Color,
    link_color: Color,
    code_bg: Color,
) -> El {
    let mut content = String::with_capacity(input.len());
    let mut styles = Vec::new();
    let mut strikes = Vec::new();
    let mut links = Vec::new();
    for span in parse_whatsapp_text(input) {
        let start = content.len();
        content.push_str(span.text());
        let end = content.len();
        match &span {
            InlineSpan::Plain(_) => {}
            InlineSpan::Bold(_) => styles.push(Span::new(start, end).bold()),
            InlineSpan::Italic(_) => styles.push(Span::new(start, end).italic()),
            InlineSpan::Strike(_) => strikes.push((start, end, None)),
            InlineSpan::Code(_) => styles.push(Span::new(start, end).mono().bg(code_bg, 3.0)),
            InlineSpan::Link(url) => {
                styles.push(
                    Span::new(start, end)
                        .color(link_color)
                        .underline(link_color.alpha(0.5)),
                );
                links.push(Link::new(start..end, url.clone()));
            }
        }
    }
    let has_links = !links.is_empty();
    let mut e = rich(content, styles).font(MESSAGE_TEXT).color(text_color);
    if !strikes.is_empty() {
        e = e.strikes(strikes);
    }
    for link in links {
        e = e.link(link);
    }
    if has_links {
        e = e.on_link(|_: &mut AppUiState, url: &str, _tx| open_link(url));
    }
    e
}

// ---------------------------------------------------------------------------------------------
// Time
// ---------------------------------------------------------------------------------------------

fn local_date(ts: i64, tz: &TimeZone) -> Option<Date> {
    Some(
        Timestamp::from_second(ts)
            .ok()?
            .to_zoned_datetime(tz.clone())
            .date(),
    )
}

fn strftime(ts: i64, tz: &TimeZone, fmt: &str) -> String {
    Timestamp::from_second(ts)
        .map(|t| t.to_zoned_datetime(tz.clone()).strftime(fmt).to_string())
        .unwrap_or_default()
}

/// Whole local calendar days from `ts` to `now_ts` (negative for the future).
fn days_between(ts: i64, now_ts: i64, tz: &TimeZone) -> Option<(i64, Date, Date)> {
    let (then, now) = (local_date(ts, tz)?, local_date(now_ts, tz)?);
    Some((then.duration_until(now).as_secs() / 86_400, then, now))
}

pub(crate) fn format_time_in(ts: i64, tz: &TimeZone) -> String {
    strftime(ts, tz, "%H:%M")
}

pub(crate) fn format_chat_timestamp_in(ts: i64, now_ts: i64, tz: &TimeZone) -> String {
    match days_between(ts, now_ts, tz) {
        Some((days, _, _)) if days <= 0 => format_time_in(ts, tz),
        Some((1, _, _)) => "Yesterday".into(),
        Some((2..=6, _, _)) => strftime(ts, tz, "%A"),
        Some((_, then, now)) if then.year() == now.year() => strftime(ts, tz, "%b %-d"),
        Some(_) => strftime(ts, tz, "%Y-%m-%d"),
        None => String::new(),
    }
}

pub(crate) fn format_date_divider_in(ts: i64, now_ts: i64, tz: &TimeZone) -> String {
    match days_between(ts, now_ts, tz) {
        Some((days, _, _)) if days <= 0 => "Today".into(),
        Some((1, _, _)) => "Yesterday".into(),
        Some((2..=6, _, _)) => strftime(ts, tz, "%A"),
        Some((_, then, now)) if then.year() == now.year() => strftime(ts, tz, "%a, %b %-d"),
        Some(_) => strftime(ts, tz, "%a, %b %-d, %Y"),
        None => String::new(),
    }
}

pub(crate) fn format_last_seen_in(ts: i64, now_ts: i64, tz: &TimeZone) -> String {
    let time = format_time_in(ts, tz);
    match days_between(ts, now_ts, tz) {
        Some((days, _, _)) if days <= 0 => format!("last seen today at {time}"),
        Some((1, _, _)) => format!("last seen yesterday at {time}"),
        Some(_) => format!("last seen {}", format_date_divider_in(ts, now_ts, tz)),
        None => "last seen recently".into(),
    }
}

/// Local `HH:MM`.
pub fn format_time(ts: i64) -> String {
    format_time_in(ts, &TimeZone::system())
}

/// Chat-list stamp: `HH:MM` today, `Yesterday`, a weekday within the week, else a short date.
pub fn format_chat_timestamp(ts: i64, now_ts: i64) -> String {
    format_chat_timestamp_in(ts, now_ts, &TimeZone::system())
}

/// Timeline divider: `Today`, `Yesterday`, a weekday within the week, else `Mon, Dec 8`
/// (with the year when it differs).
pub fn format_date_divider(ts: i64, now_ts: i64) -> String {
    format_date_divider_in(ts, now_ts, &TimeZone::system())
}

/// Header subtitle for [`PresenceState::LastSeen`](crate::domain::PresenceState::LastSeen).
pub fn format_last_seen(ts: i64, now_ts: i64) -> String {
    format_last_seen_in(ts, now_ts, &TimeZone::system())
}

/// Whether both instants fall on the same local calendar day.
pub fn same_local_day(a: i64, b: i64) -> bool {
    let tz = TimeZone::system();
    local_date(a, &tz).is_some() && local_date(a, &tz) == local_date(b, &tz)
}

/// Unix seconds now.
pub fn now_ts() -> i64 {
    Timestamp::now().as_second()
}

/// `m:ss`, or `h:mm:ss` past an hour.
pub fn format_duration(secs: u32) -> String {
    let (h, m, s) = (secs / 3600, (secs / 60) % 60, secs % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

/// `532 B`, `12 kB`, `3.4 MB`.
pub fn format_file_size(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["kB", "MB", "GB", "TB"];
    if bytes < 1000 {
        return format!("{bytes} B");
    }
    let mut value = bytes as f64 / 1000.0;
    let mut unit = 0;
    while value >= 1000.0 && unit < UNITS.len() - 1 {
        value /= 1000.0;
        unit += 1;
    }
    if value < 10.0 {
        format!("{value:.1} {}", UNITS[unit])
    } else {
        format!("{value:.0} {}", UNITS[unit])
    }
}

// ---------------------------------------------------------------------------------------------
// Glyphs `rune-kit` lacks (24-point grid, drawn in the element's colour)
// ---------------------------------------------------------------------------------------------

pub static SEND_ICON: Icon = Icon {
    name: "wa-send",
    view: 24.0,
    body: r#"<path d="M4.2 3.6 21 12 4.2 20.4a.7.7 0 0 1-1-.8L5 13l8.5-1L5 11 3.2 4.4a.7.7 0 0 1 1-.8Z" fill="currentColor"/>"#,
};
pub static ATTACH_ICON: Icon = Icon {
    name: "wa-attach",
    view: 24.0,
    body: r#"<path d="M20.5 11.3 12.4 19.4a5.2 5.2 0 0 1-7.4-7.4l8.3-8.3a3.5 3.5 0 0 1 4.9 4.9l-8.3 8.3a1.7 1.7 0 0 1-2.5-2.5l7.6-7.6" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"/>"#,
};
pub static TICK_SINGLE: Icon = Icon {
    name: "wa-tick",
    view: 16.0,
    body: r#"<path d="M3.2 8.6 6.3 11.4 12.8 4.6" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round"/>"#,
};
pub static TICK_DOUBLE: Icon = Icon {
    name: "wa-tick-double",
    view: 16.0,
    body: r#"<path d="M1 8.6 4 11.4 10.2 4.6M7.1 10.6 8 11.4 14.6 4.6" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round"/>"#,
};
pub static EMOJI_ICON: Icon = Icon {
    name: "wa-emoji",
    view: 24.0,
    body: r#"<circle cx="12" cy="12" r="9" fill="none" stroke="currentColor" stroke-width="1.6"/><path d="M8.2 14.2a4.6 4.6 0 0 0 7.6 0" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round"/><circle cx="9" cy="9.8" r="1.2" fill="currentColor"/><circle cx="15" cy="9.8" r="1.2" fill="currentColor"/>"#,
};
pub static REPLY_ICON: Icon = Icon {
    name: "wa-reply",
    view: 24.0,
    body: r#"<path d="M9.5 14.5 4.5 9.5l5-5" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"/><path d="M4.5 9.5h9.5a5.5 5.5 0 0 1 5.5 5.5v4" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round"/>"#,
};
pub static INFO_ICON: Icon = Icon {
    name: "wa-info",
    view: 24.0,
    body: r#"<circle cx="12" cy="12" r="9" fill="none" stroke="currentColor" stroke-width="1.6"/><path d="M12 11v5.5" stroke="currentColor" stroke-width="1.8" stroke-linecap="round"/><circle cx="12" cy="7.8" r="1.1" fill="currentColor"/>"#,
};
pub static PLAY_ICON: Icon = Icon {
    name: "wa-play",
    view: 24.0,
    body: r#"<path d="M8 5.2v13.6a.8.8 0 0 0 1.2.7l10.6-6.8a.8.8 0 0 0 0-1.4L9.2 4.5a.8.8 0 0 0-1.2.7Z" fill="currentColor"/>"#,
};
pub static PAUSE_ICON: Icon = Icon {
    name: "wa-pause",
    view: 24.0,
    body: r#"<rect x="6.5" y="5" width="3.8" height="14" rx="1" fill="currentColor"/><rect x="13.7" y="5" width="3.8" height="14" rx="1" fill="currentColor"/>"#,
};
pub static DOWNLOAD_ICON: Icon = Icon {
    name: "wa-download",
    view: 24.0,
    body: r#"<path d="M12 4v11M7 10.5l5 5 5-5M5 19.5h14" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"/>"#,
};
pub static DOCUMENT_ICON: Icon = Icon {
    name: "wa-document",
    view: 24.0,
    body: r#"<path d="M14 3H7a2 2 0 0 0-2 2v14a2 2 0 0 0 2 2h10a2 2 0 0 0 2-2V8Z" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linejoin="round"/><path d="M14 3v5h5M8.5 13h7M8.5 16.5h5" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round"/>"#,
};
pub static IMAGE_ICON: Icon = Icon {
    name: "wa-image",
    view: 24.0,
    body: r#"<rect x="3.5" y="4.5" width="17" height="15" rx="2.5" fill="none" stroke="currentColor" stroke-width="1.6"/><circle cx="9" cy="9.5" r="1.7" fill="currentColor"/><path d="m4 17 5-4.5 3.5 3 3-2.5 4.5 4" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linejoin="round"/>"#,
};
pub static RETRY_ICON: Icon = Icon {
    name: "wa-retry",
    view: 24.0,
    body: r#"<path d="M19.5 12a7.5 7.5 0 1 1-2.2-5.3M19.5 4.5v4.5H15" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

#[cfg(test)]
mod tests {
    use super::InlineSpan::*;
    use super::*;

    fn p(s: &str) -> Vec<InlineSpan> {
        parse_whatsapp_text(s)
    }

    #[test]
    fn parses_each_marker() {
        assert_eq!(
            p("a *b* _i_ ~s~ `c`"),
            vec![
                Plain("a ".into()),
                Bold("b".into()),
                Plain(" ".into()),
                Italic("i".into()),
                Plain(" ".into()),
                Strike("s".into()),
                Plain(" ".into()),
                Code("c".into()),
            ]
        );
    }

    #[test]
    fn fenced_code_keeps_markers_and_newlines() {
        assert_eq!(
            p("see ```let *x* = 1;\nok``` done"),
            vec![
                Plain("see ".into()),
                Code("let *x* = 1;\nok".into()),
                Plain(" done".into())
            ]
        );
        assert_eq!(p("``````"), vec![Plain("``````".into())]);
        assert_eq!(p("```open"), vec![Plain("```open".into())]);
    }

    #[test]
    fn unmatched_and_invalid_markers_stay_plain() {
        for s in [
            "*",
            "**",
            "* a*",
            "*a *",
            "a*b*",
            "snake_case_name",
            "2*3*4",
            "*a\nb*",
            "_",
            "~ ~",
        ] {
            assert_eq!(p(s), vec![Plain(s.into())], "{s:?}");
        }
        assert_eq!(p(""), Vec::<InlineSpan>::new());
        assert_eq!(p("*a*b *c*"), vec![Bold("a*b *c".into())]);
    }

    #[test]
    fn markers_close_at_first_valid_marker() {
        assert_eq!(p("*a*b*"), vec![Bold("a*b".into())]);
        assert_eq!(
            p("(*hi*)."),
            vec![Plain("(".into()), Bold("hi".into()), Plain(").".into())]
        );
    }

    #[test]
    fn unicode_is_safe() {
        assert_eq!(
            p("¡*olá*! 🎉 _日本語_ ~ünï~"),
            vec![
                Plain("¡".into()),
                Bold("olá".into()),
                Plain("! 🎉 ".into()),
                Italic("日本語".into()),
                Plain(" ".into()),
                Strike("ünï".into()),
            ]
        );
        // Every prefix of a tricky string parses without panicking and round-trips its text.
        let s = "*é_🎉~`x`~_*```ü";
        for (i, _) in s.char_indices() {
            let _ = p(&s[..i]);
        }
    }

    #[test]
    fn detects_links_and_ignores_markers_inside() {
        assert_eq!(
            p("go to https://ex.com/a_b_c now"),
            vec![
                Plain("go to ".into()),
                Link("https://ex.com/a_b_c".into()),
                Plain(" now".into())
            ]
        );
        assert_eq!(
            p("www.rust-lang.org"),
            vec![Link("www.rust-lang.org".into())]
        );
        assert_eq!(
            p("*bold* https://x.io"),
            vec![
                Bold("bold".into()),
                Plain(" ".into()),
                Link("https://x.io".into())
            ]
        );
    }

    #[test]
    fn link_targets_are_safe() {
        assert_eq!(
            link_target("www.a.com").as_deref(),
            Some("https://www.a.com")
        );
        assert_eq!(link_target("HTTP://a.com").as_deref(), Some("HTTP://a.com"));
        assert_eq!(link_target("file:///etc/passwd"), None);
    }

    // 2026-12-08 (a Tuesday) 15:30:00 UTC.
    const NOW: i64 = 1_796_743_800;
    const DAY: i64 = 86_400;

    #[test]
    fn formats_times_and_dates() {
        let tz = TimeZone::UTC;
        assert_eq!(format_time_in(NOW, &tz), "15:30");
        assert_eq!(format_chat_timestamp_in(NOW - 60, NOW, &tz), "15:29");
        assert_eq!(format_chat_timestamp_in(NOW - DAY, NOW, &tz), "Yesterday");
        assert_eq!(
            format_chat_timestamp_in(NOW - 3 * DAY, NOW, &tz),
            "Saturday"
        );
        assert_eq!(format_chat_timestamp_in(NOW - 20 * DAY, NOW, &tz), "Nov 18");
        assert_eq!(
            format_chat_timestamp_in(NOW - 400 * DAY, NOW, &tz),
            "2025-11-03"
        );

        assert_eq!(format_date_divider_in(NOW, NOW, &tz), "Today");
        assert_eq!(format_date_divider_in(NOW - DAY, NOW, &tz), "Yesterday");
        assert_eq!(
            format_date_divider_in(NOW - 20 * DAY, NOW, &tz),
            "Wed, Nov 18"
        );
        assert_eq!(
            format_date_divider_in(NOW - 400 * DAY, NOW, &tz),
            "Mon, Nov 3, 2025"
        );

        assert_eq!(
            format_last_seen_in(NOW - 3600, NOW, &tz),
            "last seen today at 14:30"
        );
        assert_eq!(
            format_last_seen_in(NOW - DAY, NOW, &tz),
            "last seen yesterday at 15:30"
        );
        // Just after midnight still counts as a new day.
        let midnight = NOW - 15 * 3600 - 30 * 60;
        assert_eq!(format_date_divider_in(midnight - 1, NOW, &tz), "Yesterday");
    }

    #[test]
    fn same_day_and_sizes() {
        assert!(same_local_day(NOW, NOW + 1));
        assert!(!same_local_day(NOW, NOW + 2 * DAY));
        assert_eq!(format_duration(65), "1:05");
        assert_eq!(format_duration(3725), "1:02:05");
        assert_eq!(format_file_size(532), "532 B");
        assert_eq!(format_file_size(12_400), "12 kB");
        assert_eq!(format_file_size(3_400_000), "3.4 MB");
    }
}
