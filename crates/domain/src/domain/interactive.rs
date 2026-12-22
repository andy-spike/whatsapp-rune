use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use super::media::MediaMeta;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct InteractiveCard {
    #[serde(default)]
    pub header: InteractiveHeader,
    #[serde(default)]
    pub body: Option<String>,
    #[serde(default)]
    pub footer: Option<String>,
    #[serde(default)]
    pub actions: Vec<InteractiveAction>,
    #[serde(default)]
    pub source: InteractiveSource,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub enum InteractiveHeader {
    #[default]
    None,
    Text(String),
    Image {
        media: MediaMeta,
    },
    Video {
        media: MediaMeta,
    },
    Document {
        media: MediaMeta,
        file_name: String,
    },
}

impl InteractiveHeader {
    pub fn media(&self) -> Option<&MediaMeta> {
        match self {
            Self::Image { media } | Self::Video { media } | Self::Document { media, .. } => {
                Some(media)
            }
            Self::None | Self::Text(_) => None,
        }
    }

    pub fn media_mut(&mut self) -> Option<&mut MediaMeta> {
        match self {
            Self::Image { media } | Self::Video { media } | Self::Document { media, .. } => {
                Some(media)
            }
            Self::None | Self::Text(_) => None,
        }
    }

    pub fn text(&self) -> Option<&str> {
        match self {
            Self::Text(text) => Some(text.as_str()),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub enum InteractiveSource {
    #[default]
    None,
    Buttons,
    List,
    Template,
    NativeFlow {
        version: i32,
    },
    Carousel,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum InteractiveAction {
    QuickReply {
        id: String,
        label: String,
        #[serde(default)]
        params_json: Option<String>,
        #[serde(default)]
        index: Option<u32>,
    },
    OpenUrl {
        label: String,
        url: String,
    },
    CallPhone {
        label: String,
        phone: String,
    },
    CopyCode {
        label: String,
        code: String,
    },
    SelectFromList {
        label: String,
        sections: Vec<InteractiveListSection>,
    },
    Unsupported {
        label: String,
    },
}

impl InteractiveAction {
    pub fn label(&self) -> &str {
        match self {
            Self::QuickReply { label, .. }
            | Self::OpenUrl { label, .. }
            | Self::CallPhone { label, .. }
            | Self::CopyCode { label, .. }
            | Self::SelectFromList { label, .. }
            | Self::Unsupported { label } => label,
        }
    }

    pub fn is_clickable(&self) -> bool {
        !matches!(self, Self::Unsupported { .. })
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct InteractiveListSection {
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub rows: Vec<InteractiveListRow>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct InteractiveListRow {
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub description: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Price {
    pub amount_1000: i64,
    #[serde(default)]
    pub currency: Option<String>,
}

impl Price {
    pub fn formatted(&self) -> String {
        format_amount_1000(self.amount_1000, self.currency.as_deref())
    }
}

pub fn format_amount_1000(amount_1000: i64, currency: Option<&str>) -> String {
    let negative = amount_1000 < 0;
    let abs = amount_1000.unsigned_abs();
    let whole = abs / 1000;
    let fraction = abs % 1000;
    let whole_text = group_digits(whole);
    let mut number = if fraction == 0 {
        whole_text
    } else {
        let mut frac = format!("{fraction:03}");
        while frac.ends_with('0') {
            frac.pop();
        }
        format!("{whole_text}.{frac}")
    };
    if negative {
        number.insert(0, '-');
    }
    match currency.map(str::trim).filter(|code| !code.is_empty()) {
        Some(currency) => format!("{currency} {number}"),
        None => number,
    }
}

fn group_digits(value: u64) -> String {
    let digits = value.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (index, ch) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ProductCard {
    #[serde(default)]
    pub product_id: Option<String>,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub price: Option<Price>,
    #[serde(default)]
    pub sale_price: Option<Price>,
    #[serde(default)]
    pub retailer_id: Option<String>,
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub seller_jid: Option<String>,
    #[serde(default)]
    pub media: Option<MediaMeta>,
    #[serde(default)]
    pub body: Option<String>,
    #[serde(default)]
    pub footer: Option<String>,
    #[serde(default)]
    pub image_count: Option<u32>,
    #[serde(default)]
    pub catalog_title: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct OrderCard {
    #[serde(default)]
    pub order_id: String,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub message: Option<String>,
    #[serde(default)]
    pub item_count: Option<u32>,
    #[serde(default)]
    pub total: Option<Price>,
    #[serde(default)]
    pub seller_jid: Option<String>,
    #[serde(default)]
    pub thumbnail_path: Option<PathBuf>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OrderLine {
    pub name: String,
    pub quantity: u32,
    #[serde(default)]
    pub price: Option<Price>,
    #[serde(default)]
    pub variant: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct OrderDetails {
    #[serde(default)]
    pub products: Vec<OrderLine>,
    #[serde(default)]
    pub subtotal: Option<Price>,
    #[serde(default)]
    pub total: Option<Price>,
    #[serde(default)]
    pub currency: Option<String>,
    #[serde(default)]
    pub created_at: Option<i64>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BusinessProfile {
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub email: Option<String>,
    #[serde(default)]
    pub website: Vec<String>,
    #[serde(default)]
    pub categories: Vec<String>,
    #[serde(default)]
    pub address: Option<String>,
    #[serde(default)]
    pub hours: Vec<BusinessHoursEntry>,
    #[serde(default)]
    pub timezone: Option<String>,
}

impl BusinessProfile {
    pub fn is_empty(&self) -> bool {
        self.description.trim().is_empty()
            && self.email.is_none()
            && self.website.is_empty()
            && self.categories.is_empty()
            && self.address.is_none()
            && self.hours.is_empty()
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BusinessHoursEntry {
    pub day: String,
    pub kind: BusinessHoursKind,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum BusinessHoursKind {
    Open24Hours,
    Specific {
        open_minutes: u32,
        close_minutes: u32,
    },
    AppointmentOnly,
    Other(String),
}

pub fn safe_http_url(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.contains('\\')
        || trimmed
            .chars()
            .any(|ch| ch.is_control() || ch.is_whitespace())
    {
        return None;
    }
    let lower = trimmed.to_ascii_lowercase();
    let scheme_len = if lower.starts_with("https://") {
        8
    } else if lower.starts_with("http://") {
        7
    } else {
        return None;
    };
    let rest = &trimmed[scheme_len..];
    let authority_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority = &rest[..authority_end];
    if authority.is_empty() || authority.contains('@') || authority.contains('%') {
        return None;
    }
    let parsed = url::Url::parse(trimmed).ok()?;
    if parsed.scheme() != "http" && parsed.scheme() != "https" {
        return None;
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return None;
    }
    let host = parsed.host_str()?;
    if host.is_empty()
        || !host.is_ascii()
        || host.contains('%')
        || host.starts_with('.')
        || host.ends_with('.')
        || host.contains("..")
    {
        return None;
    }
    Some(parsed.to_string())
}

pub fn url_host(url: &str) -> String {
    let Some(safe) = safe_http_url(url) else {
        return String::new();
    };
    let Ok(parsed) = url::Url::parse(&safe) else {
        return String::new();
    };
    let Some(host) = parsed.host_str() else {
        return String::new();
    };
    let host = host.trim_end_matches('.').to_owned();
    if host.is_empty() {
        return String::new();
    }
    match parsed.port() {
        Some(port) => format!("{host}:{port}"),
        None => host,
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct QuickReply {
    pub id: String,
    pub shortcut: String,
    pub message: String,
    #[serde(default)]
    pub keywords: Vec<String>,
    #[serde(default)]
    pub count: i32,
}
