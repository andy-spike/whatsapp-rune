use super::*;

pub async fn sync_link_previews(client: Arc<Client>, disabled: bool) {
    if let Err(error) = client
        .app_state_settings()
        .set_link_previews_disabled(disabled)
        .await
    {
        tracing::warn!(%error, "could not sync the link preview setting");
    }
}

pub fn privacy_category(
    kind: PrivacySettingKind,
) -> whatsapp_rust::privacy_settings::PrivacyCategory {
    use whatsapp_rust::privacy_settings::PrivacyCategory;
    match kind {
        PrivacySettingKind::LastSeen => PrivacyCategory::Last,
        PrivacySettingKind::Online => PrivacyCategory::Online,
        PrivacySettingKind::ProfilePhoto => PrivacyCategory::Profile,
        PrivacySettingKind::About => PrivacyCategory::Status,
        PrivacySettingKind::GroupAdd => PrivacyCategory::GroupAdd,
        PrivacySettingKind::ReadReceipts => PrivacyCategory::ReadReceipts,
        PrivacySettingKind::CallAdd => PrivacyCategory::CallAdd,
        PrivacySettingKind::Messages => PrivacyCategory::Messages,
        PrivacySettingKind::DefenseMode => PrivacyCategory::DefenseMode,
    }
}

pub fn privacy_kind(
    category: &whatsapp_rust::privacy_settings::PrivacyCategory,
) -> Option<PrivacySettingKind> {
    use whatsapp_rust::privacy_settings::PrivacyCategory;
    match category {
        PrivacyCategory::Last => Some(PrivacySettingKind::LastSeen),
        PrivacyCategory::Online => Some(PrivacySettingKind::Online),
        PrivacyCategory::Profile => Some(PrivacySettingKind::ProfilePhoto),
        PrivacyCategory::Status => Some(PrivacySettingKind::About),
        PrivacyCategory::GroupAdd => Some(PrivacySettingKind::GroupAdd),
        PrivacyCategory::ReadReceipts => Some(PrivacySettingKind::ReadReceipts),
        PrivacyCategory::CallAdd => Some(PrivacySettingKind::CallAdd),
        PrivacyCategory::Messages => Some(PrivacySettingKind::Messages),
        PrivacyCategory::DefenseMode => Some(PrivacySettingKind::DefenseMode),
        _ => None,
    }
}

pub fn privacy_value(scope: &PrivacyScope) -> whatsapp_rust::privacy_settings::PrivacyValue {
    use whatsapp_rust::privacy_settings::PrivacyValue;
    match scope {
        PrivacyScope::Everyone => PrivacyValue::All,
        PrivacyScope::Contacts => PrivacyValue::Contacts,
        PrivacyScope::ContactsExcept => PrivacyValue::ContactBlacklist,
        PrivacyScope::Nobody => PrivacyValue::None,
        PrivacyScope::MatchLastSeen => PrivacyValue::MatchLastSeen,
        PrivacyScope::Known => PrivacyValue::Known,
        PrivacyScope::Off => PrivacyValue::Off,
        PrivacyScope::OnStandard => PrivacyValue::OnStandard,
        PrivacyScope::Unknown(value) => PrivacyValue::Other(value.clone()),
    }
}

pub fn privacy_scope(value: &whatsapp_rust::privacy_settings::PrivacyValue) -> PrivacyScope {
    use whatsapp_rust::privacy_settings::PrivacyValue;
    match value {
        PrivacyValue::All => PrivacyScope::Everyone,
        PrivacyValue::Contacts => PrivacyScope::Contacts,
        PrivacyValue::None => PrivacyScope::Nobody,
        PrivacyValue::ContactBlacklist => PrivacyScope::ContactsExcept,
        PrivacyValue::MatchLastSeen => PrivacyScope::MatchLastSeen,
        PrivacyValue::Known => PrivacyScope::Known,
        PrivacyValue::Off => PrivacyScope::Off,
        PrivacyValue::OnStandard => PrivacyScope::OnStandard,
        PrivacyValue::Other(value) => PrivacyScope::Unknown(value.clone()),
    }
}

pub fn privacy_scope_valid(kind: PrivacySettingKind, scope: &PrivacyScope) -> bool {
    privacy_category(kind).is_valid_value(&privacy_value(scope))
}

pub fn map_privacy_settings(
    response: whatsapp_rust::privacy_settings::PrivacySettingsResponse,
    base: &PrivacySettings,
) -> PrivacySettings {
    let mut mapped = base.clone();
    mapped.loaded = true;
    for setting in response.settings {
        if let Some(kind) = privacy_kind(&setting.category) {
            mapped.set_scope(kind, Some(privacy_scope(&setting.value)));
        }
    }
    mapped
}

pub async fn load_privacy_settings(core: Arc<Core>, client: Option<Arc<Client>>) {
    let base = core.privacy_settings();
    let Some(client) = client else {
        core.error(
            None,
            errors::friendly_action_error(
                "Couldn't load privacy settings. Try again.",
                NOT_CONNECTED,
            ),
        );
        core.emit(BackendEvent::PrivacySettingsLoaded(base));
        return;
    };
    match client.fetch_privacy_settings().await {
        Ok(response) => {
            let mut mapped = map_privacy_settings(response, &base);
            refresh_privacy_exceptions(&core, &client, &mut mapped).await;
            core.set_privacy_settings(mapped.clone());
            core.emit(BackendEvent::PrivacySettingsLoaded(mapped));
        }
        Err(error) => {
            tracing::warn!(error = %error, "could not load privacy settings");
            core.error(
                None,
                errors::friendly_action_error(
                    "Couldn't load privacy settings. Try again.",
                    &error.to_string(),
                ),
            );
            core.emit(BackendEvent::PrivacySettingsLoaded(base));
        }
    }
}

pub async fn set_privacy_setting(
    core: Arc<Core>,
    client: Option<Arc<Client>>,
    kind: PrivacySettingKind,
    scope: PrivacyScope,
) {
    if !privacy_scope_valid(kind, &scope) {
        core.emit(BackendEvent::Toast {
            message: format!("{} can't use that privacy option", kind.label()),
            is_error: true,
        });
        core.emit(BackendEvent::PrivacySettingsLoaded(core.privacy_settings()));
        return;
    }
    let category = privacy_category(kind);
    let value = privacy_value(&scope);
    let Some(client) = client else {
        core.error(
            None,
            errors::friendly_action_error(
                "Couldn't update privacy settings. Try again.",
                NOT_CONNECTED,
            ),
        );
        core.emit(BackendEvent::PrivacySettingsLoaded(core.privacy_settings()));
        return;
    };
    match client.set_privacy_setting(category, value).await {
        Ok(_) => {
            let mut next = core.privacy_settings();
            next.set_scope(kind, Some(scope));
            next.loaded = true;
            core.set_privacy_settings(next.clone());
            core.emit(BackendEvent::PrivacySettingsLoaded(next));
            core.emit(BackendEvent::Toast {
                message: format!("{} updated", kind.label()),
                is_error: false,
            });
        }
        Err(error) => {
            tracing::warn!(error = %error, "could not update privacy settings");
            core.error(
                None,
                errors::friendly_action_error(
                    "Couldn't update privacy settings. Try again.",
                    &error.to_string(),
                ),
            );
            core.emit(BackendEvent::PrivacySettingsLoaded(core.privacy_settings()));
        }
    }
}

pub async fn set_default_disappearing_timer(
    core: Arc<Core>,
    client: Option<Arc<Client>>,
    secs: u32,
) {
    let Some(client) = client else {
        core.error(
            None,
            errors::friendly_action_error(
                "Couldn't change default disappearing messages. Try again.",
                NOT_CONNECTED,
            ),
        );
        core.emit(BackendEvent::PrivacySettingsLoaded(core.privacy_settings()));
        return;
    };
    match client.set_default_disappearing_mode(secs).await {
        Ok(()) => {
            let mut next = core.privacy_settings();
            next.default_disappearing_secs = secs;
            core.set_privacy_settings(next.clone());
            core.emit(BackendEvent::PrivacySettingsLoaded(next));
            core.emit(BackendEvent::Toast {
                message: if secs == 0 {
                    "Default disappearing messages turned off".to_owned()
                } else {
                    "Default disappearing messages updated".to_owned()
                },
                is_error: false,
            });
        }
        Err(error) => {
            tracing::warn!(error = %error, "could not change default disappearing messages");
            core.error(
                None,
                errors::friendly_action_error(
                    "Couldn't change default disappearing messages. Try again.",
                    &error.to_string(),
                ),
            );
            core.emit(BackendEvent::PrivacySettingsLoaded(core.privacy_settings()));
        }
    }
}

pub fn now_millis() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |duration| duration.as_millis() as i64)
}

pub async fn set_keep_chats_archived(
    core: Arc<Core>,
    client: Option<Arc<Client>>,
    keep_archived: bool,
) {
    let mut settings = core.settings();
    let previous = settings.keep_chats_archived;
    let changed = previous != keep_archived;
    if changed {
        settings.keep_chats_archived = keep_archived;
        core.set_settings(settings);
    }
    let rollback = |core: &Core| {
        if changed {
            let mut restored = core.settings();
            restored.keep_chats_archived = previous;
            core.set_settings(restored);
        }
    };
    let Some(client) = client else {
        rollback(&core);
        core.error(
            None,
            errors::friendly_action_error(
                "Couldn't sync the archived chats setting. Try again.",
                NOT_CONNECTED,
            ),
        );
        return;
    };
    let mut value = wa::SyncActionValue::default();
    let mut action = wa::sync_action_value::UnarchiveChatsSetting::default();
    action.unarchive_chats = Some(!keep_archived);
    value.unarchive_chats_setting = MessageField::some(action);
    value.timestamp = Some(now_millis());
    if let Err(error) = client
        .send_app_state_action(
            &whatsapp_rust::schemas::UNARCHIVE_CHATS_SETTING,
            &[],
            &value,
        )
        .await
    {
        rollback(&core);
        tracing::warn!(error = %error, "could not sync archived chats setting");
        core.error(
            None,
            errors::friendly_action_error(
                "Couldn't sync the archived chats setting. Try again.",
                &error.to_string(),
            ),
        );
    }
}
