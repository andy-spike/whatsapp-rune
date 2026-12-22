use rune::tok::TextStyle;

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
        let _ = std::thread::Builder::new()
            .name("open-link".into())
            .spawn(move || {
                let _ = open::that_detached(target);
            });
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

pub(super) fn ends_token(rest: &str) -> bool {
    rest.chars().next().is_none_or(|c| !c.is_alphanumeric())
}

fn replace_mention_tokens<'a>(
    input: &str,
    pairs: impl Iterator<Item = (&'a str, &'a str)> + Clone,
) -> String {
    if !input.contains('@') {
        return input.to_owned();
    }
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
        mentions
            .iter()
            .map(|m| (m.token.as_str(), m.label.as_str())),
    )
}

pub fn command_query(text: &str, caret: usize) -> Option<(usize, &str)> {
    let before = text.get(..caret)?;
    let rest = before.strip_prefix('/')?;
    if rest.chars().any(char::is_whitespace) || rest.chars().count() > 32 {
        return None;
    }
    Some((0, rest))
}

pub fn mention_query(text: &str, caret: usize) -> Option<(usize, &str)> {
    let before = text.get(..caret)?;
    let at = before.rfind('@')?;
    let query = &before[at + 1..];
    if query.chars().any(char::is_whitespace) || query.chars().count() > 40 {
        return None;
    }
    if before[..at]
        .chars()
        .next_back()
        .is_some_and(|c| !c.is_whitespace())
    {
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
        encoded =
            replace_mention_tokens(&encoded, std::iter::once((label.as_str(), token.as_str())));
        if seen.insert(token.clone()) {
            used.push(value.clone());
        }
    }
    (encoded, used)
}
