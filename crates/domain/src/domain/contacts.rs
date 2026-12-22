use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use super::ids::UserId;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SharedContact {
    pub display_name: String,
    pub vcard: String,
    #[serde(default)]
    pub phones: Vec<String>,
}

impl SharedContact {
    pub fn new(display_name: impl Into<String>, vcard: impl Into<String>) -> Self {
        let vcard = vcard.into();
        let phones = extract_vcard_phones(&vcard);
        Self {
            display_name: display_name.into(),
            vcard,
            phones,
        }
    }
}

pub fn extract_vcard_phones(vcard: &str) -> Vec<String> {
    let mut unfolded: Vec<String> = Vec::new();
    for line in vcard.lines() {
        if let Some(last) = unfolded.last_mut()
            && let Some(continuation) = line.strip_prefix([' ', '\t'])
        {
            last.push_str(continuation);
            continue;
        }
        unfolded.push(line.to_owned());
    }
    let mut phones = Vec::new();
    for line in unfolded {
        let Some((meta, value)) = line.split_once(':') else {
            continue;
        };
        let name = meta
            .split(';')
            .next()
            .unwrap_or("")
            .rsplit('.')
            .next()
            .unwrap_or("")
            .trim();
        if !name.eq_ignore_ascii_case("TEL") {
            continue;
        }
        let mut value = value.trim();
        if value.len() >= 4 && value.as_bytes()[..4].eq_ignore_ascii_case(b"tel:") {
            value = &value[4..];
        }
        let value = value.split(';').next().unwrap_or(value);
        let digits: String = value.chars().filter(char::is_ascii_digit).collect();
        if !digits.is_empty() && !phones.contains(&digits) {
            phones.push(digits);
        }
    }
    phones
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContactInfo {
    pub id: UserId,
    pub name: Option<String>,
    pub push_name: Option<String>,
    pub phone: Option<String>,
    pub about: Option<String>,
    pub avatar_path: Option<PathBuf>,
    #[serde(default)]
    pub username: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UsernameLookupOutcome {
    Found {
        user: UserId,
        username: String,
    },
    KeyRequired,
    NotFound,
    Failed(String),
}

impl ContactInfo {
    pub fn display_name(&self) -> String {
        self.name
            .clone()
            .or_else(|| self.push_name.clone())
            .or_else(|| self.phone.as_ref().map(|p| format!("+{p}")))
            .unwrap_or_else(|| self.id.0.clone())
    }
}
