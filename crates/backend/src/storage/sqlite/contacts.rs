use super::SqliteChatStore;
use rusqlite::params;

use super::sql::{query_rows, read_json, to_json};
use crate::domain::{ChatId, ContactInfo, GroupInfo, UserId};
use crate::storage::Result;

impl SqliteChatStore {
    pub fn upsert_contact(&self, contact: &ContactInfo) -> Result<()> {
        self.conn().execute(
            "INSERT OR REPLACE INTO contacts (id, json) VALUES (?1, ?2)",
            params![contact.id.0, to_json(contact)?],
        )?;
        Ok(())
    }

    pub fn upsert_contacts_batch(&self, contacts: &[ContactInfo]) -> Result<()> {
        if contacts.is_empty() {
            return Ok(());
        }
        self.with_tx(|tx| {
            let mut stmt =
                tx.prepare_cached("INSERT OR REPLACE INTO contacts (id, json) VALUES (?1, ?2)")?;
            for contact in contacts {
                stmt.execute(params![contact.id.0, to_json(contact)?])?;
            }
            Ok(())
        })
    }

    pub fn get_contact(&self, id: &UserId) -> Result<Option<ContactInfo>> {
        read_json(
            &self.read_conn(),
            "SELECT json FROM contacts WHERE id = ?1",
            [&id.0],
        )
    }

    pub fn list_contacts(&self) -> Result<Vec<ContactInfo>> {
        let mut contacts: Vec<ContactInfo> =
            query_rows(&self.read_conn(), "SELECT json FROM contacts", [], |row| {
                let json: String = row.get(0)?;
                Ok(serde_json::from_str(&json)?)
            })?;
        contacts.sort_by(|a, b| {
            let (a_name, b_name) = (a.display_name(), b.display_name());
            a_name
                .starts_with('+')
                .cmp(&b_name.starts_with('+'))
                .then_with(|| a_name.to_lowercase().cmp(&b_name.to_lowercase()))
                .then_with(|| a.id.cmp(&b.id))
        });
        Ok(contacts)
    }

    pub fn upsert_group(&self, group: &GroupInfo) -> Result<()> {
        self.conn().execute(
            "INSERT OR REPLACE INTO groups (id, json) VALUES (?1, ?2)",
            params![group.id.0, to_json(group)?],
        )?;
        Ok(())
    }

    pub fn get_group(&self, id: &ChatId) -> Result<Option<GroupInfo>> {
        read_json(
            &self.read_conn(),
            "SELECT json FROM groups WHERE id = ?1",
            [&id.0],
        )
    }

    pub fn list_common_groups(&self, user: &UserId) -> Result<Vec<GroupInfo>> {
        let conn = self.read_conn();
        let mut aliases: std::collections::HashSet<UserId> = std::collections::HashSet::new();
        aliases.insert(user.clone());
        {
            let mut stmt = conn.prepare_cached(
                "SELECT lid FROM lid_pn_map WHERE pn = ?1
                 UNION
                 SELECT pn FROM lid_pn_map WHERE lid = ?1",
            )?;
            let rows = stmt.query_map([&user.0], |row| Ok(UserId(row.get(0)?)))?;
            for row in rows {
                aliases.insert(row?);
            }
        }
        let mut groups: Vec<GroupInfo> = query_rows(
            &conn,
            "SELECT g.json FROM groups g LEFT JOIN chats c ON c.id = g.id WHERE COALESCE(c.is_locked, 0) = 0",
            [],
            |row| {
                let json: String = row.get(0)?;
                Ok(serde_json::from_str(&json)?)
            },
        )?;
        groups.retain(|group| group.participants.iter().any(|p| aliases.contains(&p.id)));
        groups.sort_by(|a, b| {
            a.subject
                .to_lowercase()
                .cmp(&b.subject.to_lowercase())
                .then_with(|| a.id.cmp(&b.id))
        });
        Ok(groups)
    }
}

#[cfg(test)]
mod tests {
    use crate::domain::*;
    use crate::storage::sqlite::test_support::*;
    #[test]
    fn list_contacts_returns_sorted_saved_contacts() {
        let store = store();
        let contact =
            |id: &str, name: Option<&str>, push: Option<&str>, phone: Option<&str>| ContactInfo {
                id: UserId::new(id),
                name: name.map(str::to_owned),
                push_name: push.map(str::to_owned),
                phone: phone.map(str::to_owned),
                about: None,
                avatar_path: None,
            username: None,
            };
        let zoe = contact("zoe@s.whatsapp.net", Some("Zoe"), None, None);
        let ana = contact("ana@s.whatsapp.net", None, Some("Ana Push"), None);
        let bob = contact("bob@s.whatsapp.net", Some("bob"), None, None);
        let phone = contact(
            "15551234567@s.whatsapp.net",
            None,
            None,
            Some("15551234567"),
        );
        for c in [&zoe, &ana, &bob, &phone] {
            store.upsert_contact(c).unwrap();
        }
        let list = store.list_contacts().unwrap();
        let ids: Vec<&str> = list.iter().map(|c| c.id.as_str()).collect();
        assert_eq!(
            ids,
            [
                "ana@s.whatsapp.net",
                "bob@s.whatsapp.net",
                "zoe@s.whatsapp.net",
                "15551234567@s.whatsapp.net"
            ]
        );
        assert!(store.list_contacts().unwrap().contains(&zoe));
    }
    #[test]
    fn upsert_contacts_batch_writes_and_overwrites_contacts() {
        let store = store();
        let contact = |id: &str, name: Option<&str>, push: Option<&str>| ContactInfo {
            id: UserId::new(id),
            name: name.map(str::to_owned),
            push_name: push.map(str::to_owned),
            phone: None,
            about: None,
            avatar_path: None,
        username: None,
        };
        store
            .upsert_contact(&contact("ana@s.whatsapp.net", Some("Old"), None))
            .unwrap();
        store
            .upsert_contacts_batch(&[
                contact("ana@s.whatsapp.net", Some("Ana"), Some("Ana Push")),
                contact("bob@s.whatsapp.net", None, Some("Bob Push")),
            ])
            .unwrap();
        assert_eq!(
            store
                .get_contact(&UserId::new("ana@s.whatsapp.net"))
                .unwrap(),
            Some(contact(
                "ana@s.whatsapp.net",
                Some("Ana"),
                Some("Ana Push")
            ))
        );
        assert_eq!(
            store
                .get_contact(&UserId::new("bob@s.whatsapp.net"))
                .unwrap(),
            Some(contact("bob@s.whatsapp.net", None, Some("Bob Push")))
        );
        store.upsert_contacts_batch(&[]).unwrap();
        assert_eq!(count(&store, "contacts"), 2);
    }
    #[test]
    fn contacts_groups_settings_and_clear() {
        let store = store();
        let contact = ContactInfo {
            id: UserId::new("u"),
            name: Some("Ana".into()),
            push_name: None,
            phone: Some("15551234567".into()),
            about: None,
            avatar_path: Some("/a.jpg".into()),
        username: None,
        };
        let group = GroupInfo {
            id: ChatId::new("g"),
            subject: "Team".into(),
            description: None,
            owner: Some(UserId::new("u")),
            created_at: Some(5),
            participants: vec![GroupParticipant {
                id: UserId::new("u"),
                name: None,
                is_admin: true,
                is_super_admin: false,
                wire: None,
                label: None,
            }],
            admins_only: true,
            ephemeral_expiration: 0,
            locked: false,
            membership_approval: false,
            member_add_mode_all: false,
            invite_link: None,
            is_community: false,
            is_announcement_group: false,
            linked_parent_id: None,
            member_link_mode_all: false,
            member_share_history_all: false,
            allow_admin_reports: false,
            limit_sharing: false,
            has_group_history: false,
            participant_label_enabled: false,
            join_request_pending: false,
        };
        store.upsert_contact(&contact).unwrap();
        store.upsert_group(&group).unwrap();
        assert_eq!(
            store.get_contact(&contact.id).unwrap(),
            Some(contact.clone())
        );
        assert_eq!(store.get_group(&group.id).unwrap(), Some(group.clone()));

        assert_eq!(store.load_settings().unwrap(), AppSettings::default());
        let settings = AppSettings {
            theme: ThemePreference::Dark,
            download_dir: Some("/dl".into()),
            ..AppSettings::default()
        };
        store.save_settings(&AppSettings::default()).unwrap();
        store.save_settings(&settings).unwrap();
        assert_eq!(store.load_settings().unwrap(), settings);

        store.upsert_chat(&chat("c", 1)).unwrap();
        let mut item = text("1", 1, "secret");
        item.reactions = vec![reaction("a", "👍")];
        store.upsert_message(&item).unwrap();
        store
            .record_message_receipt(
                &c(),
                &m("1"),
                &UserId::new("u1"),
                ReceiptState::Delivered,
                false,
                50,
            )
            .unwrap();
        store.clear_account_data().unwrap();

        for table in [
            "chats",
            "messages",
            "message_reactions",
            "message_receipts",
            "messages_fts",
            "contacts",
            "groups",
        ] {
            assert_eq!(count(&store, table), 0, "{table}");
        }
        assert_eq!(store.get_contact(&contact.id).unwrap(), None);
        assert_eq!(store.get_group(&group.id).unwrap(), None);
        assert_eq!(store.load_settings().unwrap(), settings);
    }
    #[test]
    fn list_common_groups_filters_by_participant_and_sorts_by_subject() {
        let store = store();
        let group = |id: &str, subject: &str, members: &[&str]| GroupInfo {
            id: ChatId::new(id),
            subject: subject.into(),
            description: None,
            owner: None,
            created_at: None,
            participants: members
                .iter()
                .map(|member| GroupParticipant {
                    id: UserId::new(*member),
                    name: None,
                    is_admin: false,
                    is_super_admin: false,
                    wire: None,
                    label: None,
                })
                .collect(),
            admins_only: false,
            ephemeral_expiration: 0,
            locked: false,
            membership_approval: false,
            member_add_mode_all: false,
            invite_link: None,
            is_community: false,
            is_announcement_group: false,
            linked_parent_id: None,
            member_link_mode_all: false,
            member_share_history_all: false,
            allow_admin_reports: false,
            limit_sharing: false,
            has_group_history: false,
            participant_label_enabled: false,
            join_request_pending: false,
        };
        store
            .upsert_group(&group("g1", "Zebra", &["u", "other"]))
            .unwrap();
        store.upsert_group(&group("g2", "alpha", &["u"])).unwrap();
        store
            .upsert_group(&group("g3", "Beta", &["other"]))
            .unwrap();
        store
            .upsert_group(&group("g4", "Locked Group", &["u", "other"]))
            .unwrap();
        let mut locked_chat = chat("g4", 10);
        locked_chat.kind = ChatKind::Group;
        locked_chat.locked = true;
        store.upsert_chat(&locked_chat).unwrap();
        let mut open_chat = chat("g1", 10);
        open_chat.kind = ChatKind::Group;
        store.upsert_chat(&open_chat).unwrap();
        let common = store.list_common_groups(&UserId::new("u")).unwrap();
        assert_eq!(
            common
                .iter()
                .map(|g| g.subject.as_str())
                .collect::<Vec<_>>(),
            ["alpha", "Zebra"]
        );
        assert!(
            store
                .list_common_groups(&UserId::new("nobody"))
                .unwrap()
                .is_empty()
        );
    }
}
