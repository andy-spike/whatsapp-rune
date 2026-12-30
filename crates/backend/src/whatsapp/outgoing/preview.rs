use super::*;
use std::io::Read;
use std::net::{IpAddr, SocketAddr, ToSocketAddrs};

pub const PREVIEW_TIMEOUT: Duration = Duration::from_millis(2500);
pub const PREVIEW_DNS_TIMEOUT: Duration = Duration::from_millis(800);
pub const PREVIEW_MAX_BYTES: u64 = 64 * 1024;
pub const PREVIEW_TEXT_LIMIT: usize = 300;
const PREVIEW_MAX_REDIRECTS: usize = 3;

pub struct LinkMetadata {
    pub title: Option<String>,
    pub description: Option<String>,
}

pub(crate) fn is_public_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            let [a, b, c, _] = v4.octets();
            !(a == 0
                || a == 10
                || (a == 100 && (64..=127).contains(&b))
                || a == 127
                || (a == 169 && b == 254)
                || (a == 172 && (16..=31).contains(&b))
                || (a == 192 && b == 0 && (c == 0 || c == 2))
                || (a == 192 && b == 168)
                || (a == 198 && (18..=19).contains(&b))
                || (a == 198 && b == 51 && c == 100)
                || (a == 203 && b == 0 && c == 113)
                || a >= 224)
        }
        IpAddr::V6(v6) => {
            if let Some(v4) = v6.to_ipv4_mapped() {
                return is_public_ip(IpAddr::V4(v4));
            }
            let segments = v6.segments();
            let is_global_unicast = (segments[0] & 0xe000) == 0x2000;
            let is_nat64_well_known = segments[0] == 0x0064
                && segments[1] == 0xff9b
                && segments[2..6] == [0; 4];
            let is_nat64_local =
                segments[0] == 0x0064 && segments[1] == 0xff9b && segments[2] == 0x0001;
            let is_ipv4_translated =
                segments[..4] == [0; 4] && segments[4] == 0xffff && segments[5] == 0;
            let is_6to4 = segments[0] == 0x2002;
            let is_teredo = segments[0] == 0x2001 && segments[1] == 0x0000;
            let is_benchmarking =
                segments[0] == 0x2001 && segments[1] == 0x0002 && segments[2] == 0;
            let is_doc = segments[0] == 0x2001 && segments[1] == 0x0db8;
            let is_orchid = segments[0] == 0x2001
                && ((segments[1] & 0xfff0) == 0x0010 || (segments[1] & 0xfff0) == 0x0020);
            let is_site_local = (segments[0] & 0xffc0) == 0xfec0;
            let is_discard = segments[0] == 0x0100 && segments[1..4] == [0; 3];
            is_global_unicast
                && !(v6.is_loopback()
                    || v6.is_unspecified()
                    || v6.is_multicast()
                    || v6.is_unique_local()
                    || v6.is_unicast_link_local()
                    || segments[..6] == [0; 6]
                    || is_nat64_well_known
                    || is_nat64_local
                    || is_ipv4_translated
                    || is_6to4
                    || is_teredo
                    || is_benchmarking
                    || is_doc
                    || is_orchid
                    || is_site_local
                    || is_discard)
        }
    }
}

pub(crate) fn is_allowed_avatar_cdn_host(host: &str) -> bool {
    let lower = host.trim_end_matches('.').to_ascii_lowercase();
    if lower.is_empty() || lower.contains('%') || lower.parse::<IpAddr>().is_ok() {
        return false;
    }
    lower == "pps.whatsapp.net"
        || lower.ends_with(".whatsapp.net")
        || lower.ends_with(".fbcdn.net")
        || lower.ends_with(".cdninstagram.com")
}

fn is_disallowed_hostname(host: &str) -> bool {
    let lower = host.trim_end_matches('.').to_ascii_lowercase();
    lower.is_empty()
        || lower == "localhost"
        || lower.ends_with(".localhost")
        || lower.ends_with(".local")
        || lower.ends_with(".internal")
}

fn parse_https_url(url: &str) -> Option<(String, u16)> {
    if url.is_empty() || url.chars().any(|ch| ch.is_ascii_control() || ch.is_whitespace()) {
        return None;
    }
    let uri: ureq::http::Uri = url.parse().ok()?;
    if !uri
        .scheme_str()
        .is_some_and(|scheme| scheme.eq_ignore_ascii_case("https"))
    {
        return None;
    }
    let authority = uri.authority()?;
    if authority.as_str().contains('@') {
        return None;
    }
    let raw_host = uri.host()?;
    let host = raw_host
        .strip_prefix('[')
        .and_then(|h| h.strip_suffix(']'))
        .unwrap_or(raw_host);
    if is_disallowed_hostname(host) {
        return None;
    }
    let port = uri.port_u16().unwrap_or(443);
    Some((host.to_owned(), port))
}

async fn validate_preview_url(url: &str) -> Option<Vec<SocketAddr>> {
    let (host, port) = parse_https_url(url)?;
    if let Ok(ip) = host.parse::<IpAddr>() {
        return is_public_ip(ip).then(|| vec![SocketAddr::new(ip, port)]);
    }
    let lookup_host = host.clone();
    let addrs = tokio::time::timeout(
        PREVIEW_DNS_TIMEOUT,
        tokio::task::spawn_blocking(move || {
            (lookup_host.as_str(), port)
                .to_socket_addrs()
                .map(|iter| iter.collect::<Vec<_>>())
        }),
    )
    .await
    .ok()?
    .ok()?
    .ok()?;
    if addrs.is_empty() || !addrs.iter().all(|addr| is_public_ip(addr.ip())) {
        return None;
    }
    Some(addrs)
}

fn resolve_redirect_url(base_url: &str, location: &str) -> Option<String> {
    let location = location.trim();
    if location.is_empty() || location.chars().any(|ch| ch.is_ascii_control() || ch.is_whitespace()) {
        return None;
    }
    let lower = location.to_ascii_lowercase();
    if lower.starts_with("https://") {
        return Some(location.to_owned());
    }
    if location.starts_with("//") {
        return Some(format!("https:{location}"));
    }
    let scheme_end = location.find(':');
    let first_delim = location.find(['/', '?', '#']).unwrap_or(location.len());
    if scheme_end.is_some_and(|at| at < first_delim) {
        return None;
    }
    let base: ureq::http::Uri = base_url.parse().ok()?;
    let authority = base.authority()?;
    if location.starts_with('/') {
        return Some(format!("https://{authority}{location}"));
    }
    let base_path = base.path();
    let prefix = match base_path.rfind('/') {
        Some(idx) => &base_path[..=idx],
        None => "/",
    };
    Some(format!("https://{authority}{prefix}{location}"))
}

#[derive(Debug)]
pub(crate) struct PinnedResolver(pub(crate) Vec<SocketAddr>);

impl ureq::unversioned::resolver::Resolver for PinnedResolver {
    fn resolve(
        &self,
        _uri: &ureq::http::Uri,
        _config: &ureq::config::Config,
        _timeout: ureq::unversioned::transport::NextTimeout,
    ) -> Result<ureq::unversioned::resolver::ResolvedSocketAddrs, ureq::Error> {
        let mut out = self.empty();
        for addr in self.0.iter().copied().take(16) {
            out.push(addr);
        }
        Ok(out)
    }
}

enum FetchHop {
    Body(Vec<u8>),
    Redirect(String),
    Stop,
}

async fn fetch_hop(url: String, addrs: Vec<SocketAddr>, timeout: Duration) -> Option<FetchHop> {
    let task = tokio::task::spawn_blocking(move || {
        let config = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .https_only(true)
            .max_redirects(0)
            .proxy(None)
            .timeout_connect(Some(timeout))
            .timeout_global(Some(timeout))
            .tls_config(UreqHttpClient::tls_config_builder().build())
            .build();
        let agent = ureq::Agent::with_parts(
            config,
            ureq::unversioned::transport::DefaultConnector::default(),
            PinnedResolver(addrs),
        );
        let response = agent
            .get(&url)
            .header(
                "User-Agent",
                "Mozilla/5.0 (compatible; whatsapp-rune preview)",
            )
            .header("Accept", "text/html,application/xhtml+xml")
            .call()
            .ok()?;
        let status = response.status().as_u16();
        if matches!(status, 301 | 302 | 303 | 307 | 308) {
            let location = response
                .headers()
                .get("location")
                .and_then(|value| value.to_str().ok())
                .map(str::to_owned)?;
            return Some(FetchHop::Redirect(location));
        }
        if status != 200 {
            return Some(FetchHop::Stop);
        }
        let mut body = Vec::new();
        let mut reader = response.into_body().into_reader().take(PREVIEW_MAX_BYTES);
        reader.read_to_end(&mut body).ok()?;
        Some(FetchHop::Body(body))
    });
    tokio::time::timeout(timeout, task).await.ok()?.ok()?
}

pub async fn fetch_link_metadata(url: &str) -> Option<LinkMetadata> {
    let deadline = tokio::time::Instant::now() + PREVIEW_TIMEOUT;
    let mut current_url = url.to_owned();
    for _ in 0..=PREVIEW_MAX_REDIRECTS {
        let addrs = validate_preview_url(&current_url).await?;
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        if remaining.is_zero() {
            return None;
        }
        match fetch_hop(current_url.clone(), addrs, remaining).await? {
            FetchHop::Body(body) => {
                let html = String::from_utf8_lossy(&body);
                let (title, description) = parse_open_graph(&html);
                if title.is_none() && description.is_none() {
                    return None;
                }
                return Some(LinkMetadata { title, description });
            }
            FetchHop::Redirect(location) => {
                current_url = resolve_redirect_url(&current_url, &location)?;
            }
            FetchHop::Stop => return None,
        }
    }
    None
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn m9_is_public_ip_blocks_ipv6_transition_and_special_use_prefixes() {
        for blocked in [
            "64:ff9b::10.0.0.1",
            "64:ff9b:1::1",
            "::ffff:0:10.0.0.1",
            "2002:7f00:1::1",
            "2001:0:4136:e378::1",
            "fec0::1",
            "100::1",
            "2001:2::1",
            "2001:db8::1",
            "2001:10::1",
            "2001:20::1",
        ] {
            let ip: IpAddr = blocked.parse().unwrap();
            assert!(!is_public_ip(ip), "expected blocked IPv6: {blocked}");
        }
        for allowed in ["2606:4700:4700::1111", "2001:4860:4860::8888"] {
            let ip: IpAddr = allowed.parse().unwrap();
            assert!(is_public_ip(ip), "expected public IPv6: {allowed}");
        }
    }
}
