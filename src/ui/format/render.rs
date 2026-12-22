use rune::{Color, El, Link, Span, col, el, rich, row, text};

use crate::ui::state::AppUiState;

use super::inline::{FormattedBlock, InlineSpan, parse_whatsapp_blocks};
use super::mentions::{
    MENTION_LINK_PREFIX, MESSAGE_TEXT, MentionLabel, ends_token, label_mentions, open_link,
};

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
                links.push(Link::new(
                    start..end,
                    format!("{MENTION_LINK_PREFIX}{target}"),
                ));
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
        e = e.on_link(|s: &mut AppUiState, url: &str, _tx| {
            match url.strip_prefix(MENTION_LINK_PREFIX) {
                Some(user) => s.select_chat(crate::domain::ChatId::new(user)),
                None => open_link(url),
            }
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
    trailing: Option<El>,
) -> El {
    match block {
        FormattedBlock::Paragraph(spans) => with_trailing(
            render_inline_spans(
                spans,
                text_color,
                link_color,
                code_bg,
                mentions,
                mention_color,
                false,
            ),
            trailing,
        ),
        FormattedBlock::Quote(spans) => row()
            .gap(8.0)
            .items_start()
            .child(
                el().w(3.0)
                    .min_h(18.0)
                    .radius(1.5)
                    .fill(link_color.alpha(0.75)),
            )
            .child(
                with_trailing(
                    render_inline_spans(
                        spans,
                        text_color.alpha(0.78),
                        link_color,
                        code_bg,
                        mentions,
                        mention_color,
                        true,
                    ),
                    trailing,
                )
                .shrink()
                .min_w(0.0),
            ),
        FormattedBlock::Bullet(spans) => row()
            .gap(8.0)
            .items_start()
            .child(text("•").font(MESSAGE_TEXT).color(link_color))
            .child(
                with_trailing(
                    render_inline_spans(
                        spans,
                        text_color,
                        link_color,
                        code_bg,
                        mentions,
                        mention_color,
                        false,
                    ),
                    trailing,
                )
                .shrink()
                .min_w(0.0),
            ),
        FormattedBlock::Numbered { number, spans } => row()
            .gap(8.0)
            .items_start()
            .child(
                text(format!("{number}."))
                    .font(MESSAGE_TEXT)
                    .color(text_color.alpha(0.7)),
            )
            .child(
                with_trailing(
                    render_inline_spans(
                        spans,
                        text_color,
                        link_color,
                        code_bg,
                        mentions,
                        mention_color,
                        false,
                    ),
                    trailing,
                )
                .shrink()
                .min_w(0.0),
            ),
    }
}

fn is_plain_text(input: &str) -> bool {
    !input.is_empty()
        && !input.bytes().any(|b| {
            matches!(
                b,
                b'\n' | b'*' | b'_' | b'~' | b'`' | b'>' | b'-' | b'.' | b':'
            )
        })
        && !input.starts_with("• ")
}

fn render_plain_text(input: &str, text_color: Color) -> El {
    rich(input, Vec::new())
        .font(MESSAGE_TEXT)
        .color(text_color)
        .wrap_anywhere()
        .selectable(true)
}

const TRAILING_GAP: f32 = 10.0;

fn with_trailing(body: El, trailing: Option<El>) -> El {
    match trailing {
        Some(trailing) => body.w_full().trailing_on_last_line(TRAILING_GAP, trailing),
        None => body,
    }
}

pub fn render_formatted_text(
    input: &str,
    text_color: Color,
    link_color: Color,
    code_bg: Color,
    mentions: &[MentionLabel],
    mention_color: Color,
    trailing: Option<El>,
) -> El {
    if mentions.is_empty() && is_plain_text(input) {
        return with_trailing(render_plain_text(input, text_color), trailing);
    }
    let labelled;
    let input = if mentions.is_empty() {
        input
    } else {
        labelled = label_mentions(input, mentions);
        labelled.as_str()
    };
    let blocks = parse_whatsapp_blocks(input);
    if blocks.is_empty() {
        return with_trailing(
            render_inline_spans(
                Vec::new(),
                text_color,
                link_color,
                code_bg,
                mentions,
                mention_color,
                false,
            ),
            trailing,
        );
    }
    let last = blocks.len() - 1;
    let mut trailing = trailing;
    let mut body = col().min_w(0.0).gap(3.0);
    for (index, block) in blocks.into_iter().enumerate() {
        let trailing = if index == last { trailing.take() } else { None };
        let rendered = render_block(
            block,
            text_color,
            link_color,
            code_bg,
            mentions,
            mention_color,
            trailing,
        );
        if last == 0 {
            return rendered;
        }
        body = body.child(rendered);
    }
    body
}
