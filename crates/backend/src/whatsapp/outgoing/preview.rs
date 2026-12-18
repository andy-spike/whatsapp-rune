use super::*;

pub const PREVIEW_TIMEOUT: Duration = Duration::from_millis(2500);
pub const PREVIEW_MAX_BYTES: u64 = 64 * 1024;
pub const PREVIEW_TEXT_LIMIT: usize = 300;
pub struct LinkMetadata {
    pub title: Option<String>,
    pub description: Option<String>,
}
pub async fn fetch_link_metadata(url: &str) -> Option<LinkMetadata> {
    if !url.to_ascii_lowercase().starts_with("https://") {
        return None;
    }
    let client = UreqHttpClient::new().with_max_body_bytes(PREVIEW_MAX_BYTES);
    let request = HttpRequest::get(url)
        .with_header(
            "User-Agent",
            "Mozilla/5.0 (compatible; whatsapp-rune preview)",
        )
        .with_header("Accept", "text/html,application/xhtml+xml");
    let response = tokio::time::timeout(PREVIEW_TIMEOUT, client.execute(request))
        .await
        .ok()?
        .ok()?;
    if response.status_code != 200 {
        return None;
    }
    let html = String::from_utf8_lossy(&response.body);
    let (title, description) = parse_open_graph(&html);
    if title.is_none() && description.is_none() {
        return None;
    }
    Some(LinkMetadata { title, description })
}
pub fn clean_preview_text(raw: &str) -> Option<String> {
    let unescaped = unescape_html(raw);
    let collapsed = unescaped.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.is_empty() {
        return None;
    }
    Some(collapsed.chars().take(PREVIEW_TEXT_LIMIT).collect())
}
pub fn unescape_html(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        let tail = &rest[at..];
        let Some(end) = tail.find(';') else {
            out.push_str(tail);
            return out;
        };
        let entity = &tail[1..end];
        let decoded = match entity {
            "amp" => Some('&'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "nbsp" => Some(' '),
            _ if entity.starts_with("#x") || entity.starts_with("#X") => {
                u32::from_str_radix(&entity[2..], 16)
                    .ok()
                    .and_then(char::from_u32)
            }
            _ if entity.starts_with('#') => {
                entity[1..].parse::<u32>().ok().and_then(char::from_u32)
            }
            _ => None,
        };
        match decoded {
            Some(ch) => {
                out.push(ch);
                rest = &tail[end + 1..];
            }
            None => {
                out.push('&');
                rest = &tail[1..];
            }
        }
    }
    out.push_str(rest);
    out
}
pub fn find_tag_end(lower: &str, start: usize) -> Option<usize> {
    let bytes = lower.as_bytes();
    let mut quote = None;
    let mut at = start;
    while at < bytes.len() {
        let byte = bytes[at];
        match quote {
            Some(q) if byte == q => quote = None,
            Some(_) => {}
            None if byte == b'"' || byte == b'\'' => quote = Some(byte),
            None if byte == b'>' => return Some(at),
            None => {}
        }
        at += 1;
    }
    None
}
pub fn html_attr(tag: &str, name: &str) -> Option<String> {
    let lower = tag.to_ascii_lowercase();
    let mut search = 0;
    while let Some(relative) = lower[search..].find(name) {
        let at = search + relative;
        let before_ok = at == 0 || lower.as_bytes()[at - 1].is_ascii_whitespace();
        let after = at + name.len();
        let after_ok = lower
            .as_bytes()
            .get(after)
            .is_some_and(|byte| *byte == b'=' || byte.is_ascii_whitespace());
        if before_ok && after_ok {
            let rest = tag[after..].trim_start();
            if let Some(eq) = rest.strip_prefix('=') {
                let value = eq.trim_start();
                if let Some(quote) = value.chars().next().filter(|c| *c == '"' || *c == '\'') {
                    if let Some(end) = value[1..].find(quote) {
                        return Some(unescape_html(&value[1..1 + end]));
                    }
                } else {
                    let end = value
                        .find(|c: char| c.is_whitespace() || c == '>')
                        .unwrap_or(value.len());
                    return Some(unescape_html(&value[..end]));
                }
            }
        }
        search = after;
    }
    None
}
pub fn parse_open_graph(html: &str) -> (Option<String>, Option<String>) {
    let lower = html.to_ascii_lowercase();
    let mut og_title = None;
    let mut og_description = None;
    let mut search = 0;
    while let Some(relative) = lower[search..].find("<meta") {
        let start = search + relative;
        let after_tag = start + "<meta".len();
        if lower
            .as_bytes()
            .get(after_tag)
            .is_some_and(|byte| !byte.is_ascii_whitespace() && *byte != b'/')
        {
            search = after_tag;
            continue;
        }
        let Some(end) = find_tag_end(&lower, after_tag) else {
            break;
        };
        let tag = &html[start..=end];
        search = end + 1;
        let key = html_attr(tag, "property")
            .or_else(|| html_attr(tag, "name"))
            .map(|value| value.trim().to_ascii_lowercase());
        let Some(content) = html_attr(tag, "content") else {
            continue;
        };
        match key.as_deref() {
            Some("og:title") if og_title.is_none() => og_title = clean_preview_text(&content),
            Some("og:description") if og_description.is_none() => {
                og_description = clean_preview_text(&content);
            }
            _ => {}
        }
        if og_title.is_some() && og_description.is_some() {
            break;
        }
    }
    let title = og_title.or_else(|| {
        let start = lower.find("<title")?;
        let after = start + "<title".len();
        let open_end = lower[after..].find('>')? + after;
        let close = lower[open_end..].find("</title")? + open_end;
        clean_preview_text(&html[open_end + 1..close])
    });
    (title, og_description)
}
