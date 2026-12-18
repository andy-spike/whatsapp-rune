use std::sync::OnceLock;

use linkify::{LinkFinder, LinkKind};

fn url_finder() -> &'static LinkFinder {
    static FINDER: OnceLock<LinkFinder> = OnceLock::new();
    FINDER.get_or_init(|| {
        let mut finder = LinkFinder::new();
        finder.kinds(&[LinkKind::Url]).url_must_have_scheme(false);
        finder
    })
}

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
    let finder = url_finder();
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
            '*' => Self { bold: true, ..self },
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

fn flush_paragraph(blocks: &mut Vec<FormattedBlock>, paragraph: &mut String, open: &mut bool) {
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
