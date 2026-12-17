use std::sync::OnceLock;

use jiff::Timestamp;
use jiff::civil::Date;
use jiff::tz::TimeZone;
use linkify::{LinkFinder, LinkKind};
use rune::tok::TextStyle;
use rune::{Color, El, Icon, Link, Span, col, el, rich, row, text};

use crate::ui::state::AppUiState;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum InlineSpan {
    Plain(String),
    Bold(String),
    Italic(String),
    Strike(String),
    Code(String),
    Link(String),
    Styled {
        text: String,
        bold: bool,
        italic: bool,
        strike: bool,
        code: bool,
    },
}

impl InlineSpan {
    pub fn text(&self) -> &str {
        match self {
            Self::Plain(s)
            | Self::Bold(s)
            | Self::Italic(s)
            | Self::Strike(s)
            | Self::Code(s)
            | Self::Link(s)
            | Self::Styled { text: s, .. } => s,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FormattedBlock {
    Paragraph(Vec<InlineSpan>),
    Quote(Vec<InlineSpan>),
    Bullet(Vec<InlineSpan>),
    Numbered { number: u32, spans: Vec<InlineSpan> },
}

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

fn parse_links(text: &str, out: &mut Vec<InlineSpan>) {
    if !text.contains('.') && !text.contains("://") {
        parse_markers(text, out);
        return;
    }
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

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct InlineStyles {
    bold: bool,
    italic: bool,
    strike: bool,
    code: bool,
}

impl InlineStyles {
    fn with_marker(self, marker: char) -> Self {
        match marker {
            '*' => Self {
                bold: true,
                ..self
            },
            '_' => Self {
                italic: true,
                ..self
            },
            '~' => Self {
                strike: true,
                ..self
            },
            _ => Self { code: true, ..self },
        }
    }
}

fn push_styled(out: &mut Vec<InlineSpan>, text: &str, styles: InlineStyles) {
    if text.is_empty() {
        return;
    }
    let count = u8::from(styles.bold)
        + u8::from(styles.italic)
        + u8::from(styles.strike)
        + u8::from(styles.code);
    if count == 0 {
        push(out, InlineSpan::Plain(text.to_owned()));
    } else if count == 1 && styles.bold {
        push(out, InlineSpan::Bold(text.to_owned()));
    } else if count == 1 && styles.italic {
        push(out, InlineSpan::Italic(text.to_owned()));
    } else if count == 1 && styles.strike {
        push(out, InlineSpan::Strike(text.to_owned()));
    } else if count == 1 && styles.code {
        push(out, InlineSpan::Code(text.to_owned()));
    } else {
        push(
            out,
            InlineSpan::Styled {
                text: text.to_owned(),
                bold: styles.bold,
                italic: styles.italic,
                strike: styles.strike,
                code: styles.code,
            },
        );
    }
}

fn parse_markers(text: &str, out: &mut Vec<InlineSpan>) {
    parse_styled(text, InlineStyles::default(), out);
}

fn parse_styled(text: &str, styles: InlineStyles, out: &mut Vec<InlineSpan>) {
    if !text.contains(['*', '_', '~', '`']) {
        push_styled(out, text, styles);
        return;
    }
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
            i += c.len_utf8();
            continue;
        };
        push_styled(out, &text[plain_from..i], styles);
        let inner = &text[i + 1..close];
        let inner_styles = styles.with_marker(c);
        if c == '`' {
            push_styled(out, inner, inner_styles);
        } else {
            parse_styled(inner, inner_styles, out);
        }
        i = close + 1;
        plain_from = i;
    }
    push_styled(out, &text[plain_from..], styles);
}

fn quote_body(line: &str) -> Option<&str> {
    line.strip_prefix("> ")
        .or_else(|| (line == ">").then_some(""))
}

fn bullet_body(line: &str) -> Option<&str> {
    line.strip_prefix("- ")
        .or_else(|| line.strip_prefix("* "))
        .or_else(|| line.strip_prefix("• "))
}

fn numbered_prefix(line: &str) -> Option<(u32, &str)> {
    let digits = line.bytes().take_while(u8::is_ascii_digit).count();
    if digits == 0 || digits > 3 {
        return None;
    }
    let body = line.get(digits..)?.strip_prefix(". ")?;
    let number: u32 = line[..digits].parse().ok()?;
    (number > 0).then_some((number, body))
}

fn flush_paragraph(
    blocks: &mut Vec<FormattedBlock>,
    paragraph: &mut String,
    open: &mut bool,
) {
    if *open {
        blocks.push(FormattedBlock::Paragraph(parse_whatsapp_text(
            std::mem::take(paragraph).as_str(),
        )));
        *open = false;
    }
}

fn flush_quote(blocks: &mut Vec<FormattedBlock>, quote: &mut String, open: &mut bool) {
    if *open {
        blocks.push(FormattedBlock::Quote(parse_whatsapp_text(
            std::mem::take(quote).as_str(),
        )));
        *open = false;
    }
}

pub fn parse_whatsapp_blocks(input: &str) -> Vec<FormattedBlock> {
    if input.is_empty() {
        return Vec::new();
    }
    let mut blocks = Vec::new();
    let mut paragraph = String::new();
    let mut paragraph_open = false;
    let mut quote = String::new();
    let mut quote_open = false;
    let mut fence_open = false;
    for line in input.split('\n') {
        let fence_marker = line.matches("```").count();
        if fence_open {
            flush_quote(&mut blocks, &mut quote, &mut quote_open);
            if paragraph_open {
                paragraph.push('\n');
            }
            paragraph.push_str(line);
            paragraph_open = true;
            if fence_marker % 2 == 1 {
                fence_open = false;
            }
            continue;
        }
        if let Some(body) = quote_body(line) {
            flush_paragraph(&mut blocks, &mut paragraph, &mut paragraph_open);
            if quote_open {
                quote.push('\n');
            }
            quote.push_str(body);
            quote_open = true;
        } else if let Some(body) = bullet_body(line) {
            flush_paragraph(&mut blocks, &mut paragraph, &mut paragraph_open);
            flush_quote(&mut blocks, &mut quote, &mut quote_open);
            blocks.push(FormattedBlock::Bullet(parse_whatsapp_text(body)));
        } else if let Some((number, body)) = numbered_prefix(line) {
            flush_paragraph(&mut blocks, &mut paragraph, &mut paragraph_open);
            flush_quote(&mut blocks, &mut quote, &mut quote_open);
            blocks.push(FormattedBlock::Numbered {
                number,
                spans: parse_whatsapp_text(body),
            });
        } else {
            flush_quote(&mut blocks, &mut quote, &mut quote_open);
            if paragraph_open {
                paragraph.push('\n');
            }
            paragraph.push_str(line);
            paragraph_open = true;
            if fence_marker % 2 == 1 {
                fence_open = true;
            }
        }
    }
    flush_paragraph(&mut blocks, &mut paragraph, &mut paragraph_open);
    flush_quote(&mut blocks, &mut quote, &mut quote_open);
    blocks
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

pub fn open_link(url: &str) {
    if let Some(target) = link_target(url) {
        #[cfg(not(test))]
        let _ = open::that_detached(target);
        #[cfg(test)]
        let _ = target;
    }
}

pub const MESSAGE_TEXT: TextStyle = TextStyle::new(14.0, 400.0);

pub const MENTION_LINK_PREFIX: &str = "mention:";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MentionLabel {
    pub token: String,
    pub label: String,
    pub target: Option<String>,
}

fn ends_token(rest: &str) -> bool {
    rest.chars().next().is_none_or(|c| !c.is_alphanumeric())
}

fn replace_mention_tokens<'a>(
    input: &str,
    pairs: impl Iterator<Item = (&'a str, &'a str)> + Clone,
) -> String {
    let mut out = String::with_capacity(input.len());
    let mut i = 0;
    'scan: while let Some(ch) = input[i..].chars().next() {
        if ch == '@' {
            for (from, to) in pairs.clone().filter(|(from, _)| !from.is_empty()) {
                let end = i + 1 + from.len();
                if input[i + 1..].starts_with(from) && ends_token(&input[end..]) {
                    out.push('@');
                    out.push_str(to);
                    i = end;
                    continue 'scan;
                }
            }
        }
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn contains_mention(text: &str, label: &str) -> bool {
    let needle = format!("@{label}");
    text.match_indices(&needle)
        .any(|(start, _)| ends_token(&text[start + needle.len()..]))
}

pub fn label_mentions(input: &str, mentions: &[MentionLabel]) -> String {
    replace_mention_tokens(
        input,
        mentions.iter().map(|m| (m.token.as_str(), m.label.as_str())),
    )
}

pub fn mention_query(text: &str, caret: usize) -> Option<(usize, &str)> {
    let before = text.get(..caret)?;
    let at = before.rfind('@')?;
    let query = &before[at + 1..];
    if query.chars().any(char::is_whitespace) || query.chars().count() > 40 {
        return None;
    }
    if before[..at].chars().next_back().is_some_and(|c| !c.is_whitespace()) {
        return None;
    }
    Some((at, query))
}

pub fn encode_mentions<T: Clone>(text: &str, picked: &[(String, String, T)]) -> (String, Vec<T>) {
    let mut ordered: Vec<&(String, String, T)> = picked.iter().collect();
    ordered.sort_by_key(|(label, _, _)| std::cmp::Reverse(label.len()));
    let mut encoded = text.to_owned();
    let mut used = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for (label, token, value) in ordered {
        if label.is_empty() || !contains_mention(&encoded, label) {
            continue;
        }
        encoded = replace_mention_tokens(&encoded, std::iter::once((label.as_str(), token.as_str())));
        if seen.insert(token.clone()) {
            used.push(value.clone());
        }
    }
    (encoded, used)
}

fn render_inline_spans(
    spans: Vec<InlineSpan>,
    text_color: Color,
    link_color: Color,
    code_bg: Color,
    mentions: &[MentionLabel],
    mention_color: Color,
    italic: bool,
) -> El {
    let mut content = String::new();
    let mut styles = Vec::new();
    let mut strikes = Vec::new();
    let mut links = Vec::new();
    for span in spans {
        let start = content.len();
        content.push_str(span.text());
        let end = content.len();
        match &span {
            InlineSpan::Plain(_) => {}
            InlineSpan::Bold(_) => {
                if italic {
                    styles.push(Span::new(start, end).bold().italic());
                } else {
                    styles.push(Span::new(start, end).bold());
                }
            }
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
            InlineSpan::Styled {
                bold,
                italic: span_italic,
                strike,
                code,
                ..
            } => {
                let mut style = Span::new(start, end);
                if *bold {
                    style = style.bold();
                }
                if *span_italic || italic {
                    style = style.italic();
                }
                if *code {
                    style = style.mono().bg(code_bg, 3.0);
                }
                styles.push(style);
                if *strike {
                    strikes.push((start, end, None));
                }
            }
        }
    }
    for mention in mentions {
        let needle = format!("@{}", mention.label);
        for (start, _) in content.match_indices(&needle) {
            let end = start + needle.len();
            if !ends_token(&content[end..]) {
                continue;
            }
            styles.push(Span::new(start, end).color(mention_color));
            if let Some(target) = &mention.target {
                links.push(Link::new(start..end, format!("{MENTION_LINK_PREFIX}{target}")));
            }
        }
    }
    let has_links = !links.is_empty();
    let mut e = rich(content, styles)
        .font(MESSAGE_TEXT)
        .color(text_color)
        .wrap_anywhere()
        .selectable(true);
    if !strikes.is_empty() {
        e = e.strikes(strikes);
    }
    for link in links {
        e = e.link(link);
    }
    if has_links {
        e = e.on_link(|s: &mut AppUiState, url: &str, _tx| match url.strip_prefix(MENTION_LINK_PREFIX) {
            Some(user) => s.select_chat(crate::domain::ChatId::new(user)),
            None => open_link(url),
        });
    }
    e
}

fn render_block(
    block: FormattedBlock,
    text_color: Color,
    link_color: Color,
    code_bg: Color,
    mentions: &[MentionLabel],
    mention_color: Color,
) -> El {
    match block {
        FormattedBlock::Paragraph(spans) => render_inline_spans(
            spans,
            text_color,
            link_color,
            code_bg,
            mentions,
            mention_color,
            false,
        ),
        FormattedBlock::Quote(spans) => row()
            .w_full()
            .min_w(0.0)
            .gap(8.0)
            .items_start()
            .child(
                el().w(3.0)
                    .min_h(18.0)
                    .radius(1.5)
                    .fill(link_color.alpha(0.75)),
            )
            .child(
                render_inline_spans(
                    spans,
                    text_color.alpha(0.78),
                    link_color,
                    code_bg,
                    mentions,
                    mention_color,
                    true,
                )
                .grow(1.0)
                .shrink()
                .min_w(0.0),
            ),
        FormattedBlock::Bullet(spans) => row()
            .w_full()
            .min_w(0.0)
            .gap(8.0)
            .items_start()
            .child(
                text("•")
                    .font(MESSAGE_TEXT)
                    .color(link_color),
            )
            .child(
                render_inline_spans(
                    spans,
                    text_color,
                    link_color,
                    code_bg,
                    mentions,
                    mention_color,
                    false,
                )
                .grow(1.0)
                .shrink()
                .min_w(0.0),
            ),
        FormattedBlock::Numbered { number, spans } => row()
            .w_full()
            .min_w(0.0)
            .gap(8.0)
            .items_start()
            .child(
                text(format!("{number}."))
                    .font(MESSAGE_TEXT)
                    .color(text_color.alpha(0.7)),
            )
            .child(
                render_inline_spans(
                    spans,
                    text_color,
                    link_color,
                    code_bg,
                    mentions,
                    mention_color,
                    false,
                )
                .grow(1.0)
                .shrink()
                .min_w(0.0),
            ),
    }
}

pub fn render_formatted_text(
    input: &str,
    text_color: Color,
    link_color: Color,
    code_bg: Color,
    mentions: &[MentionLabel],
    mention_color: Color,
) -> El {
    let labelled;
    let input = if mentions.is_empty() {
        input
    } else {
        labelled = label_mentions(input, mentions);
        labelled.as_str()
    };
    let blocks = parse_whatsapp_blocks(input);
    if blocks.is_empty() {
        return render_inline_spans(
            Vec::new(),
            text_color,
            link_color,
            code_bg,
            mentions,
            mention_color,
            false,
        );
    }
    if blocks.len() == 1 {
        let block = blocks.into_iter().next().expect("one block");
        return render_block(
            block,
            text_color,
            link_color,
            code_bg,
            mentions,
            mention_color,
        );
    }
    let mut body = col().min_w(0.0).gap(3.0);
    for block in blocks {
        body = body.child(render_block(
            block,
            text_color,
            link_color,
            code_bg,
            mentions,
            mention_color,
        ));
    }
    body
}

fn local_date(ts: i64, tz: &TimeZone) -> Option<Date> {
    Some(tz.to_datetime(Timestamp::from_second(ts).ok()?).date())
}

fn strftime(ts: i64, tz: &TimeZone, fmt: &str) -> String {
    Timestamp::from_second(ts)
        .map(|t| tz.to_datetime(t).strftime(fmt).to_string())
        .unwrap_or_default()
}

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

fn system_tz() -> &'static TimeZone {
    static TZ: OnceLock<TimeZone> = OnceLock::new();
    TZ.get_or_init(TimeZone::system)
}

pub fn format_time(ts: i64) -> String {
    format_time_in(ts, system_tz())
}

pub fn format_chat_timestamp(ts: i64, now_ts: i64) -> String {
    format_chat_timestamp_in(ts, now_ts, system_tz())
}

pub fn format_date_divider(ts: i64, now_ts: i64) -> String {
    format_date_divider_in(ts, now_ts, system_tz())
}

pub fn format_last_seen(ts: i64, now_ts: i64) -> String {
    format_last_seen_in(ts, now_ts, system_tz())
}

pub fn same_local_day(a: i64, b: i64) -> bool {
    let tz = system_tz();
    matches!((local_date(a, tz), local_date(b, tz)), (Some(da), Some(db)) if da == db)
}

pub fn now_ts() -> i64 {
    Timestamp::now().as_second()
}

pub fn format_duration(secs: u32) -> String {
    let (h, m, s) = (secs / 3600, (secs / 60) % 60, secs % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

pub(crate) fn parse_date_input_in(input: &str, tz: &TimeZone) -> Option<i64> {
    let trimmed = input.trim();
    let date = Date::strptime("%Y-%m-%d", trimmed).ok()?;
    let zoned = date.to_zoned_datetime(tz.clone()).ok()?;
    Some(zoned.timestamp().as_second())
}

pub fn parse_date_input(input: &str) -> Option<i64> {
    parse_date_input_in(input, system_tz())
}

pub(crate) fn local_day_start_in(ts: i64, tz: &TimeZone) -> Option<i64> {
    let date = local_date(ts, tz)?;
    let zoned = date.to_zoned_datetime(tz.clone()).ok()?;
    Some(zoned.timestamp().as_second())
}

pub fn local_day_start(ts: i64) -> Option<i64> {
    local_day_start_in(ts, system_tz())
}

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
pub static FORWARD_ICON: Icon = Icon {
    name: "wa-forward",
    view: 24.0,
    body: r#"<path d="M14.5 14.5l5-5-5-5" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round"/><path d="M19.5 9.5H10a5.5 5.5 0 0 0-5.5 5.5v4" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round"/>"#,
};
pub static EDIT_ICON: Icon = Icon {
    name: "wa-edit",
    view: 24.0,
    body: r#"<path d="M15.2 5.3l3.5 3.5M4.5 19.5l1-4.2L16.3 4.5a1.4 1.4 0 0 1 2 0l1.2 1.2a1.4 1.4 0 0 1 0 2L8.7 18.5z" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round"/>"#,
};
pub static ARCHIVE_ICON: Icon = Icon {
    name: "wa-archive",
    view: 24.0,
    body: r#"<path d="M3.5 5.5h17v3.5h-17zM5 9v9a1.5 1.5 0 0 0 1.5 1.5h11A1.5 1.5 0 0 0 19 18V9M10 13h4" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round"/>"#,
};
pub static PERSON_ICON: Icon = Icon {
    name: "wa-person",
    view: 24.0,
    body: r#"<path d="M12 12.4a4.2 4.2 0 1 0 0-8.4 4.2 4.2 0 0 0 0 8.4zM4 20.2c0-3.3 3.6-5.6 8-5.6s8 2.3 8 5.6V21H4z" fill="currentColor"/>"#,
};
pub static BACK_ICON: Icon = Icon {
    name: "wa-back",
    view: 24.0,
    body: r#"<path d="M19.5 12h-15M10.5 6l-6 6 6 6" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"/>"#,
};
pub static BELL_ICON: Icon = Icon {
    name: "wa-bell",
    view: 24.0,
    body: r#"<path d="M6 16.5V11a6 6 0 0 1 12 0v5.5l1.5 1.5h-15zM10 20.5h4" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round"/>"#,
};
pub static UNREAD_ICON: Icon = Icon {
    name: "wa-unread",
    view: 24.0,
    body: r#"<path d="M13 4.6A8 8 0 1 0 19.4 11" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round"/><circle cx="18.5" cy="5.5" r="2.5" fill="currentColor"/>"#,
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
pub static VIDEO_ICON: Icon = Icon {
    name: "wa-video",
    view: 24.0,
    body: r#"<rect x="3" y="6.5" width="12.5" height="11" rx="2.2" fill="none" stroke="currentColor" stroke-width="1.7"/><path d="m15.5 10.5 4.4-2.6a.7.7 0 0 1 1.1.6v7a.7.7 0 0 1-1.1.6l-4.4-2.6Z" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linejoin="round"/>"#,
};
pub static MUSIC_ICON: Icon = Icon {
    name: "wa-music",
    view: 24.0,
    body: r#"<path d="M9.5 17.5V6l10-2v11.5" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linejoin="round"/><circle cx="7" cy="17.5" r="2.5" fill="none" stroke="currentColor" stroke-width="1.7"/><circle cx="17" cy="15.5" r="2.5" fill="none" stroke="currentColor" stroke-width="1.7"/>"#,
};
pub static STICKER_ICON: Icon = Icon {
    name: "wa-sticker",
    view: 24.0,
    body: r#"<path d="M20.5 12.5V7a3.5 3.5 0 0 0-3.5-3.5H7A3.5 3.5 0 0 0 3.5 7v10A3.5 3.5 0 0 0 7 20.5h5.5Z" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linejoin="round"/><path d="M12.5 20.5v-4.5a3.5 3.5 0 0 1 3.5-3.5h4.5" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linejoin="round"/><path d="M8.5 14.5a4 4 0 0 0 3.5 1.5" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round"/><circle cx="9" cy="9.5" r="1.1" fill="currentColor"/><circle cx="15" cy="9.5" r="1.1" fill="currentColor"/>"#,
};
pub static SPEAKER_ICON: Icon = Icon {
    name: "wa-speaker",
    view: 24.0,
    body: r#"<path d="M4.5 9.5h3l4.5-4v13l-4.5-4h-3a1 1 0 0 1-1-1v-3a1 1 0 0 1 1-1Z" fill="currentColor"/><path d="M15.5 9a4 4 0 0 1 0 6M18 6.5a7.5 7.5 0 0 1 0 11" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round"/>"#,
};
pub static SPEAKER_MUTE_ICON: Icon = Icon {
    name: "wa-speaker-mute",
    view: 24.0,
    body: r#"<path d="M4.5 9.5h3l4.5-4v13l-4.5-4h-3a1 1 0 0 1-1-1v-3a1 1 0 0 1 1-1Z" fill="currentColor"/><path d="m16 9.5 5 5M21 9.5l-5 5" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round"/>"#,
};
pub static EXPAND_ICON: Icon = Icon {
    name: "wa-expand",
    view: 24.0,
    body: r#"<path d="M9 4.5H4.5V9M15 4.5h4.5V9M9 19.5H4.5V15M15 19.5h4.5V15" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"/>"#,
};
pub static RETRY_ICON: Icon = Icon {
    name: "wa-retry",
    view: 24.0,
    body: r#"<path d="M19.5 12a7.5 7.5 0 1 1-2.2-5.3M19.5 4.5v4.5H15" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

pub fn phone_display(text: &str) -> String {
    thread_local! {
        static CACHE: std::cell::RefCell<std::collections::HashMap<String, String>> =
            std::cell::RefCell::default();
    }
    let Some(digits) = text.strip_prefix('+') else {
        return text.to_owned();
    };
    if !(7..=15).contains(&digits.len()) || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return text.to_owned();
    }
    CACHE.with_borrow_mut(|cache| {
        cache
            .entry(text.to_owned())
            .or_insert_with(|| {
                phonenumber::parse(None, text)
                    .ok()
                    .filter(phonenumber::is_valid)
                    .map_or_else(
                        || text.to_owned(),
                        |number| {
                            number
                                .format()
                                .mode(phonenumber::Mode::International)
                                .to_string()
                        },
                    )
            })
            .clone()
    })
}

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
    fn parses_nested_inline_formatting() {
        assert_eq!(
            p("*_bold italic_*"),
            vec![Styled {
                text: "bold italic".into(),
                bold: true,
                italic: true,
                strike: false,
                code: false,
            }]
        );
        assert_eq!(
            p("*bold ~strike~*"),
            vec![
                Bold("bold ".into()),
                Styled {
                    text: "strike".into(),
                    bold: true,
                    italic: false,
                    strike: true,
                    code: false,
                },
            ]
        );
        assert_eq!(
            p("_italic *bold*_"),
            vec![
                Italic("italic ".into()),
                Styled {
                    text: "bold".into(),
                    bold: true,
                    italic: true,
                    strike: false,
                    code: false,
                },
            ]
        );
        assert_eq!(
            p("~_both_~"),
            vec![Styled {
                text: "both".into(),
                bold: false,
                italic: true,
                strike: true,
                code: false,
            }]
        );
        assert_eq!(
            p("*`code`*"),
            vec![Styled {
                text: "code".into(),
                bold: true,
                italic: false,
                strike: false,
                code: true,
            }]
        );
    }

    #[test]
    fn parses_quotes_and_lists_as_blocks() {
        assert_eq!(
            parse_whatsapp_blocks(
                "hello\n> quoted *text*\n> second\n- one\n- *two*\n1. first\n2. second"
            ),
            vec![
                FormattedBlock::Paragraph(vec![Plain("hello".into())]),
                FormattedBlock::Quote(vec![
                    Plain("quoted ".into()),
                    Bold("text".into()),
                    Plain("\nsecond".into()),
                ]),
                FormattedBlock::Bullet(vec![Plain("one".into())]),
                FormattedBlock::Bullet(vec![Bold("two".into())]),
                FormattedBlock::Numbered {
                    number: 1,
                    spans: vec![Plain("first".into())],
                },
                FormattedBlock::Numbered {
                    number: 2,
                    spans: vec![Plain("second".into())],
                },
            ]
        );
        assert_eq!(
            parse_whatsapp_blocks("*bold* not a list\n* star bullet\n> quote"),
            vec![
                FormattedBlock::Paragraph(vec![Bold("bold".into()), Plain(" not a list".into())]),
                FormattedBlock::Bullet(vec![Plain("star bullet".into())]),
                FormattedBlock::Quote(vec![Plain("quote".into())]),
            ]
        );
        assert_eq!(
            parse_whatsapp_blocks("line one\nline two"),
            vec![FormattedBlock::Paragraph(vec![Plain(
                "line one\nline two".into()
            )])]
        );
        assert_eq!(
            parse_whatsapp_blocks("2024. not a list"),
            vec![FormattedBlock::Paragraph(vec![Plain(
                "2024. not a list".into()
            )])]
        );
        assert_eq!(
            parse_whatsapp_blocks("before\n```code\n- not bullet```\nafter"),
            vec![FormattedBlock::Paragraph(vec![
                Plain("before\n".into()),
                Code("code\n- not bullet".into()),
                Plain("\nafter".into()),
            ])]
        );
        assert!(parse_whatsapp_blocks("").is_empty());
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

    #[test]
    fn parses_iso_dates_and_finds_local_day_start() {
        let tz = TimeZone::UTC;
        assert_eq!(
            super::parse_date_input_in("2026-12-16", &tz),
            Some(1_797_379_200)
        );
        assert_eq!(
            super::parse_date_input_in(" 2026-12-16 ", &tz),
            Some(1_797_379_200)
        );
        assert!(super::parse_date_input_in("16/12/2026", &tz).is_none());
        assert!(super::parse_date_input_in("2026-02-30", &tz).is_none());
        assert_eq!(
            super::local_day_start_in(NOW, &tz),
            Some(NOW - 15 * 3600 - 30 * 60)
        );
    }
}

#[cfg(test)]
mod phone_tests {
    use super::phone_display;

    #[test]
    fn phone_numbers_use_international_grouping_and_other_names_pass_through() {
        assert_eq!(phone_display("+573001234567"), "+57 300 1234567");
        assert_eq!(phone_display("+14155552671"), "+1 415-555-2671");
        assert_eq!(phone_display("+447911123456"), "+44 7911 123456");
        assert_eq!(phone_display("Ana"), "Ana");
        assert_eq!(phone_display("+12"), "+12");
        assert_eq!(phone_display("+99999999999999"), "+99999999999999");
    }
}

#[cfg(test)]
mod mention_tests {
    use super::{MentionLabel, encode_mentions, label_mentions, mention_query};

    fn label(token: &str, label: &str) -> MentionLabel {
        MentionLabel {
            token: token.into(),
            label: label.into(),
            target: None,
        }
    }

    #[test]
    fn mention_tokens_become_names_only_on_whole_tokens() {
        let labels = [label("573001234567", "Ana"), label("all", "all")];
        assert_eq!(
            label_mentions("hi @573001234567, @all and @5730012345678", &labels),
            "hi @Ana, @all and @5730012345678"
        );
        assert_eq!(label_mentions("no mentions", &labels), "no mentions");
    }

    #[test]
    fn mention_query_needs_an_at_starting_a_word_before_the_caret() {
        assert_eq!(mention_query("hey @an", 7), Some((4, "an")));
        assert_eq!(mention_query("@", 1), Some((0, "")));
        assert_eq!(mention_query("hey @an there", 13), None);
        assert_eq!(mention_query("mail@x", 6), None);
        assert_eq!(mention_query("hey @an", 99), None);
    }

    #[test]
    fn encoding_replaces_picked_names_and_keeps_only_those_still_present() {
        let picked = vec![
            ("Ana".to_owned(), "111".to_owned(), 'a'),
            ("Ana Lopez".to_owned(), "222".to_owned(), 'b'),
            ("Bob".to_owned(), "333".to_owned(), 'c'),
        ];
        let (text, used) = encode_mentions("@Ana Lopez and @Ana, hi", &picked);
        assert_eq!(text, "@222 and @111, hi");
        assert_eq!(used, vec!['b', 'a']);
        let (text, used) = encode_mentions("plain text", &picked);
        assert_eq!(text, "plain text");
        assert!(used.is_empty());
    }
}

