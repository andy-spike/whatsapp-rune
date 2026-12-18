use super::*;
use crate::storage::{ChatStore, SqliteChatStore};

pub fn core_with_store() -> (Arc<Core>, Arc<SqliteChatStore>, crate::bridge::AppBridge) {
    let store = Arc::new(SqliteChatStore::open_in_memory().unwrap());
    let (app, worker) = crate::bridge::channel(None);
    let core = Arc::new(Core::new(
        store.clone(),
        worker.sink(),
        std::env::temp_dir().join("whatsapp-rune-profile-tests"),
    ));
    core.set_own(jid::parse("15550000000@s.whatsapp.net").as_ref(), None);
    (core, store, app)
}

#[tokio::test]
pub async fn load_own_profile_offline_uses_local_contact_and_own_id() {
    let (core, store, app) = core_with_store();
    let id = UserId::new("15550000000@s.whatsapp.net");
    let avatar = PathBuf::from("/tmp/profile.jpg");
    store
        .upsert_contact(&ContactInfo {
            id: id.clone(),
            name: Some("Local Name".into()),
            push_name: Some("Push Name".into()),
            phone: Some("15550000000".into()),
            about: Some("Local about".into()),
            avatar_path: Some(avatar.clone()),
        })
        .unwrap();
    core.set_own_status_meta(OwnStatusMeta {
        emoji: Some("✨".into()),
        expires_at: Some(now() + 600),
    });
    load_own_profile(core.clone(), None).await;
    let mut events = Vec::new();
    app.drain_events(&mut events);
    let profile = events
        .iter()
        .find_map(|event| match event {
            BackendEvent::OwnProfileLoaded(profile) => Some(profile.clone()),
            _ => None,
        })
        .expect("profile loaded");
    assert_eq!(profile.user_id, Some(id));
    assert_eq!(profile.push_name, "Push Name");
    assert_eq!(profile.about.as_deref(), Some("Local about"));
    assert_eq!(profile.about_emoji.as_deref(), Some("✨"));
    assert!(profile.about_expires_at.is_some());
    assert_eq!(profile.username, None);
    assert_eq!(profile.phone.as_deref(), Some("15550000000"));
    assert_eq!(profile.avatar_path, Some(avatar));
}

#[test]
pub fn own_contact_updates_persist_push_name_and_about() {
    let (core, store, app) = core_with_store();
    let id = UserId::new("15550000000@s.whatsapp.net");
    apply_own_push_name(&core, &id, "Alex Rivera");
    apply_own_about(&core, &id, Some("Building calm software"));
    let contact = store.get_contact(&id).unwrap().unwrap();
    assert_eq!(contact.push_name.as_deref(), Some("Alex Rivera"));
    assert_eq!(contact.about.as_deref(), Some("Building calm software"));
    assert_eq!(contact.phone.as_deref(), Some("15550000000"));
    apply_own_about(&core, &id, None);
    let cleared = store.get_contact(&id).unwrap().unwrap();
    assert_eq!(cleared.about, None);
    assert_eq!(cleared.push_name.as_deref(), Some("Alex Rivera"));
    let mut events = Vec::new();
    app.drain_events(&mut events);
    assert_eq!(
        events
            .iter()
            .filter(|event| matches!(event, BackendEvent::ContactInfoLoaded(_)))
            .count(),
        3
    );
    let profile = own_profile_from_state(&core, None);
    assert_eq!(profile.push_name, "Alex Rivera");
    assert_eq!(profile.about, None);
}

#[tokio::test]
pub async fn own_profile_mutations_guard_offline_and_validate_inputs() {
    let (core, store, app) = core_with_store();
    let path = std::env::temp_dir().join("wa-profile-offline.png");
    set_own_push_name(core.clone(), None, "New Name".into()).await;
    set_own_text_status(
        core.clone(),
        None,
        "Status".into(),
        Some("✨".into()),
        Some(86_400),
    )
    .await;
    clear_own_text_status(core.clone(), None).await;
    set_own_profile_picture(core.clone(), None, path).await;
    remove_own_profile_picture(core.clone(), None).await;
    set_own_push_name(core.clone(), None, "   ".into()).await;
    set_own_text_status(core.clone(), None, "  ".into(), Some("  ".into()), None).await;
    set_own_text_status(core.clone(), None, "Hi".into(), None, Some(0)).await;
    let mut events = Vec::new();
    app.drain_events(&mut events);
    let errors: Vec<&str> = events
        .iter()
        .filter_map(|event| match event {
            BackendEvent::Error { message, .. } => Some(message.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(errors.len(), 8);
    assert!(
        errors[0].contains("Could not change your display name")
            && errors[0].contains("Not connected")
    );
    assert!(
        errors[1].contains("Could not update your status") && errors[1].contains("Not connected")
    );
    assert!(
        errors[2].contains("Could not clear your status") && errors[2].contains("Not connected")
    );
    assert!(
        errors[3].contains("Could not change your profile photo")
            && errors[3].contains("Not connected")
    );
    assert!(
        errors[4].contains("Could not remove your profile photo")
            && errors[4].contains("Not connected")
    );
    assert!(errors[5].contains("Enter a display name"));
    assert!(errors[6].contains("Add some text or an emoji"));
    assert!(errors[7].contains("Status duration must be at least one second"));
    assert!(
        events
            .iter()
            .all(|event| !matches!(event, BackendEvent::Toast { .. }))
    );
    assert!(
        events
            .iter()
            .all(|event| !matches!(event, BackendEvent::OwnProfileLoaded(_)))
    );
    assert!(store.list_contacts().unwrap().is_empty());
}
