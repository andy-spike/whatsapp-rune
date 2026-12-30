use std::collections::HashMap;

use whatsapp_rust::Jid;
use whatsapp_rust::wacore_binary::JidExt;

use crate::domain::{ChatId, ChatKind};

#[derive(Default)]
pub struct LidMap {
    pn_by_lid: HashMap<String, String>,
}

impl LidMap {
    pub fn learn(&mut self, a: &Jid, b: &Jid) -> Option<String> {
        let (lid, pn) = mapping_key(a, b)?;
        let (lid, pn) = (lid.to_non_ad_string(), pn.to_non_ad_string());
        if self.pn_by_lid.get(&lid) == Some(&pn) {
            return None;
        }
        self.pn_by_lid.insert(lid.clone(), pn);
        Some(lid)
    }

    pub fn learn_if_unknown(&mut self, a: &Jid, b: &Jid) -> Option<String> {
        let (lid, pn) = mapping_key(a, b)?;
        let (lid, pn) = (lid.to_non_ad_string(), pn.to_non_ad_string());
        if self.pn_by_lid.contains_key(&lid) {
            return None;
        }
        self.pn_by_lid.insert(lid.clone(), pn);
        Some(lid)
    }

    pub fn has_mapping(&self, a: &Jid, b: &Jid) -> bool {
        let Some((lid, pn)) = mapping_key(a, b) else {
            return false;
        };
        self.pn_by_lid
            .get(&lid.to_non_ad_string())
            .is_some_and(|known| known == &pn.to_non_ad_string())
    }

    pub fn seed(&mut self, entries: impl IntoIterator<Item = (String, String)>) {
        for (lid, pn) in entries {
            if !lid.is_empty() && !pn.is_empty() {
                self.pn_by_lid.insert(lid, pn);
            }
        }
    }

    pub fn pn_for(&self, lid: &str) -> Option<&str> {
        self.pn_by_lid.get(lid).map(String::as_str)
    }

    pub fn swap(&self, jid: &str) -> Option<String> {
        let parsed = parse(jid)?;
        let own = parsed.to_non_ad_string();
        if parsed.is_lid() {
            self.pn_by_lid.get(&own).cloned()
        } else if parsed.is_pn() {
            self.pn_by_lid
                .iter()
                .find(|(_, pn)| *pn == &own)
                .map(|(lid, _)| lid.clone())
        } else {
            None
        }
    }

    pub fn clear(&mut self) {
        self.pn_by_lid.clear();
    }

    pub fn canonical(&self, jid: &Jid, alt: Option<&Jid>) -> String {
        let own = jid.to_non_ad_string();
        if !jid.is_lid() {
            return own;
        }
        if let Some(known) = self.pn_for(&own) {
            return known.to_owned();
        }
        if let Some(alt) = alt.filter(|alt| alt.is_pn()) {
            return alt.to_non_ad_string();
        }
        own
    }

    pub fn canonical_str(&self, jid: &str) -> String {
        parse(jid).map_or_else(|| jid.to_owned(), |jid| self.canonical(&jid, None))
    }
}

fn mapping_key<'a>(a: &'a Jid, b: &'a Jid) -> Option<(&'a Jid, &'a Jid)> {
    match (a.is_lid(), b.is_lid()) {
        (true, false) if b.is_pn() => Some((a, b)),
        (false, true) if a.is_pn() => Some((b, a)),
        _ => None,
    }
}

pub fn parse(jid: &str) -> Option<Jid> {
    if !jid.contains('@') {
        return None;
    }
    jid.parse().ok()
}

pub fn is_chat(jid: &Jid) -> bool {
    !(jid.is_status_broadcast() || jid.is_broadcast_list() || jid.is_newsletter())
}

pub fn canonical_chat(core: &super::core::Core, raw: &str) -> Option<ChatId> {
    parse(raw).map(|jid| ChatId::new(core.canonical(&jid, None)))
}

pub fn kind_of(chat: &str) -> ChatKind {
    if chat.ends_with("@g.us") {
        ChatKind::Group
    } else {
        ChatKind::Direct
    }
}

pub fn phone_of(jid: &str) -> Option<String> {
    let user = jid.strip_suffix("@s.whatsapp.net")?;
    (!user.is_empty() && user.bytes().all(|b| b.is_ascii_digit())).then(|| user.to_owned())
}

pub fn fallback_name(jid: &str) -> String {
    match phone_of(jid) {
        Some(phone) => format!("+{phone}"),
        None if kind_of(jid) == ChatKind::Group => "Group".to_owned(),
        None => jid.split('@').next().unwrap_or(jid).to_owned(),
    }
}

pub fn initials(title: &str) -> String {
    let letters: String = title
        .split_whitespace()
        .filter_map(|word| word.chars().find(|c| c.is_alphabetic()))
        .take(2)
        .flat_map(char::to_uppercase)
        .collect();
    if letters.is_empty() {
        "#".to_owned()
    } else {
        letters
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn jid(s: &str) -> Jid {
        parse(s).unwrap()
    }

    #[test]
    fn strips_device_suffixes() {
        let map = LidMap::default();
        assert_eq!(
            map.canonical(&jid("15551234567:12@s.whatsapp.net"), None),
            "15551234567@s.whatsapp.net"
        );
        assert_eq!(map.canonical_str("999:3@lid"), "999@lid");
    }

    #[test]
    fn folds_lid_onto_phone_number_from_alt_and_memory() {
        let mut map = LidMap::default();
        let lid = jid("999:3@lid");
        let pn = jid("15551234567@s.whatsapp.net");
        assert_eq!(map.canonical(&lid, Some(&pn)), "15551234567@s.whatsapp.net");
        assert_eq!(map.canonical(&lid, None), "999@lid");

        assert_eq!(map.learn(&pn, &lid), Some("999@lid".into()));
        assert_eq!(map.learn(&lid, &pn), None, "already known");
        assert_eq!(map.canonical(&lid, None), "15551234567@s.whatsapp.net");
        assert_eq!(map.canonical(&pn, Some(&lid)), "15551234567@s.whatsapp.net");
        assert_eq!(map.learn(&pn, &pn), None);
    }

    #[test]
    fn names_and_kinds() {
        assert_eq!(fallback_name("15551234567@s.whatsapp.net"), "+15551234567");
        assert_eq!(kind_of("1203@g.us"), ChatKind::Group);
        assert_eq!(initials("ana maría lópez"), "AM");
        assert_eq!(initials("+1555"), "#");
        assert!(!is_chat(&jid("status@broadcast")));
        assert!(!is_chat(&jid("120363000000000001@newsletter")));
        assert!(is_chat(&jid("1203@g.us")));
    }
}
