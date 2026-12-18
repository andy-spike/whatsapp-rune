use super::*;
use crate::bridge;
use crate::storage::{ChatStore, SqliteChatStore};
use whatsapp_rust::privacy_settings::{
    PrivacyCategory, PrivacySetting, PrivacySettingsResponse, PrivacyValue,
};

pub fn core_with_store() -> (Arc<Core>, Arc<SqliteChatStore>, bridge::AppBridge) {
    let store = Arc::new(SqliteChatStore::open_in_memory().unwrap());
    let (app, worker) = bridge::channel(None);
    let core = Arc::new(Core::new(
        store.clone(),
        worker.sink(),
        std::env::temp_dir().join("whatsapp-rune-privacy-tests"),
    ));
    (core, store, app)
}

#[test]
pub fn map_privacy_settings_preserves_local_timer_and_ignores_unknown_categories() {
    let mut base = PrivacySettings {
        default_disappearing_secs: 86_400,
        ..PrivacySettings::default()
    };
    base.set_scope(PrivacySettingKind::About, Some(PrivacyScope::Contacts));
    let response = PrivacySettingsResponse {
        settings: vec![
            PrivacySetting {
                category: PrivacyCategory::Last,
                value: PrivacyValue::All,
            },
            PrivacySetting {
                category: PrivacyCategory::Online,
                value: PrivacyValue::MatchLastSeen,
            },
            PrivacySetting {
                category: PrivacyCategory::Profile,
                value: PrivacyValue::ContactBlacklist,
            },
            PrivacySetting {
                category: PrivacyCategory::Status,
                value: PrivacyValue::None,
            },
            PrivacySetting {
                category: PrivacyCategory::GroupAdd,
                value: PrivacyValue::Contacts,
            },
            PrivacySetting {
                category: PrivacyCategory::ReadReceipts,
                value: PrivacyValue::None,
            },
            PrivacySetting {
                category: PrivacyCategory::CallAdd,
                value: PrivacyValue::Known,
            },
            PrivacySetting {
                category: PrivacyCategory::Messages,
                value: PrivacyValue::Contacts,
            },
            PrivacySetting {
                category: PrivacyCategory::DefenseMode,
                value: PrivacyValue::OnStandard,
            },
            PrivacySetting {
                category: PrivacyCategory::Other("future".into()),
                value: PrivacyValue::Other("future_value".into()),
            },
        ],
    };
    let mapped = map_privacy_settings(response, &base);
    assert!(mapped.loaded);
    assert_eq!(mapped.default_disappearing_secs, 86_400);
    assert_eq!(
        mapped.scope(PrivacySettingKind::LastSeen),
        Some(&PrivacyScope::Everyone)
    );
    assert_eq!(
        mapped.scope(PrivacySettingKind::Online),
        Some(&PrivacyScope::MatchLastSeen)
    );
    assert_eq!(
        mapped.scope(PrivacySettingKind::ProfilePhoto),
        Some(&PrivacyScope::ContactsExcept)
    );
    assert_eq!(
        mapped.scope(PrivacySettingKind::About),
        Some(&PrivacyScope::Nobody)
    );
    assert_eq!(
        mapped.scope(PrivacySettingKind::GroupAdd),
        Some(&PrivacyScope::Contacts)
    );
    assert_eq!(
        mapped.scope(PrivacySettingKind::ReadReceipts),
        Some(&PrivacyScope::Nobody)
    );
    assert_eq!(
        mapped.scope(PrivacySettingKind::CallAdd),
        Some(&PrivacyScope::Known)
    );
    assert_eq!(
        mapped.scope(PrivacySettingKind::Messages),
        Some(&PrivacyScope::Contacts)
    );
    assert_eq!(
        mapped.scope(PrivacySettingKind::DefenseMode),
        Some(&PrivacyScope::OnStandard)
    );
    assert!(mapped.has_contacts_except());

    let unknown = response_with_unknown();
    let mapped = map_privacy_settings(unknown, &base);
    assert_eq!(
        mapped.scope(PrivacySettingKind::LastSeen),
        Some(&PrivacyScope::Unknown("brand_new".into()))
    );
}

pub fn response_with_unknown() -> PrivacySettingsResponse {
    PrivacySettingsResponse {
        settings: vec![PrivacySetting {
            category: PrivacyCategory::Last,
            value: PrivacyValue::Other("brand_new".into()),
        }],
    }
}

#[test]
pub fn privacy_scope_validation_matches_server_rules() {
    assert!(privacy_scope_valid(
        PrivacySettingKind::LastSeen,
        &PrivacyScope::Everyone
    ));
    assert!(privacy_scope_valid(
        PrivacySettingKind::LastSeen,
        &PrivacyScope::ContactsExcept
    ));
    assert!(!privacy_scope_valid(
        PrivacySettingKind::LastSeen,
        &PrivacyScope::MatchLastSeen
    ));
    assert!(privacy_scope_valid(
        PrivacySettingKind::Online,
        &PrivacyScope::MatchLastSeen
    ));
    assert!(!privacy_scope_valid(
        PrivacySettingKind::Online,
        &PrivacyScope::Nobody
    ));
    assert!(privacy_scope_valid(
        PrivacySettingKind::ReadReceipts,
        &PrivacyScope::Nobody
    ));
    assert!(!privacy_scope_valid(
        PrivacySettingKind::ReadReceipts,
        &PrivacyScope::Contacts
    ));
    assert!(privacy_scope_valid(
        PrivacySettingKind::CallAdd,
        &PrivacyScope::Known
    ));
    assert!(!privacy_scope_valid(
        PrivacySettingKind::CallAdd,
        &PrivacyScope::Nobody
    ));
    assert!(privacy_scope_valid(
        PrivacySettingKind::Messages,
        &PrivacyScope::Contacts
    ));
    assert!(!privacy_scope_valid(
        PrivacySettingKind::Messages,
        &PrivacyScope::Nobody
    ));
    assert!(privacy_scope_valid(
        PrivacySettingKind::DefenseMode,
        &PrivacyScope::OnStandard
    ));
    assert!(!privacy_scope_valid(
        PrivacySettingKind::DefenseMode,
        &PrivacyScope::Everyone
    ));
    assert!(!privacy_scope_valid(
        PrivacySettingKind::DefenseMode,
        &PrivacyScope::Unknown("future".into())
    ));
}

#[tokio::test]
pub async fn offline_privacy_actions_emit_errors_and_cached_settings() {
    let (core, _store, app) = core_with_store();
    let mut cached = core.privacy_settings();
    cached.set_scope(PrivacySettingKind::LastSeen, Some(PrivacyScope::Everyone));
    cached.default_disappearing_secs = 604_800;
    core.set_privacy_settings(cached.clone());

    load_privacy_settings(core.clone(), None).await;
    set_privacy_setting(
        core.clone(),
        None,
        PrivacySettingKind::LastSeen,
        PrivacyScope::Nobody,
    )
    .await;
    set_privacy_setting(
        core.clone(),
        None,
        PrivacySettingKind::ReadReceipts,
        PrivacyScope::Contacts,
    )
    .await;
    set_default_disappearing_timer(core.clone(), None, 86_400).await;

    let mut events = Vec::new();
    app.drain_events(&mut events);
    assert!(events.iter().any(|event| matches!(
        event,
        BackendEvent::Error { message, .. }
            if message.contains("Could not load privacy settings")
                && message.contains("Not connected")
    )));
    assert!(events.iter().any(|event| matches!(
        event,
        BackendEvent::Error { message, .. }
            if message.contains("Could not update privacy settings")
                && message.contains("Not connected")
    )));
    assert!(events.iter().any(|event| matches!(
        event,
        BackendEvent::Error { message, .. }
            if message.contains("Could not change default disappearing messages")
                && message.contains("Not connected")
    )));
    assert!(events.iter().any(|event| matches!(
        event,
        BackendEvent::Toast { message, is_error }
            if *is_error && message.contains("Read receipts")
    )));
    assert!(events.iter().any(|event| matches!(
        event,
        BackendEvent::PrivacySettingsLoaded(settings)
            if settings.default_disappearing_secs == 604_800
                && settings.scope(PrivacySettingKind::LastSeen)
                    == Some(&PrivacyScope::Everyone)
    )));
}

#[tokio::test]
pub async fn set_keep_chats_archived_persists_locally_and_emits_settings() {
    let (core, store, app) = core_with_store();
    set_keep_chats_archived(core.clone(), None, false).await;
    assert!(!core.settings().keep_chats_archived);
    assert!(!store.load_settings().unwrap().keep_chats_archived);
    let mut events = Vec::new();
    app.drain_events(&mut events);
    assert!(events.iter().any(|event| matches!(
        event,
        BackendEvent::SettingsLoaded(settings) if !settings.keep_chats_archived
    )));
    assert!(!core.privacy_settings().loaded);
}
