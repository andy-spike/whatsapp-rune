use whatsapp_rune_domain::domain::{
    AppSettings, EventRsvpStatus, MessageKind, autostart_desktop_entry, autostart_desktop_path,
    quote_desktop_exec_arg,
};

use crate::whatsapp::actions::{event_kind, normalized_event_extra_guests};

#[test]
fn autostart_desktop_path_and_entry_start_hidden_only_when_tray_is_on() {
    let path = autostart_desktop_path(std::path::Path::new("/tmp/fixture-config"));
    assert_eq!(
        path,
        std::path::PathBuf::from("/tmp/fixture-config/autostart/whatsapp-rune.desktop")
    );
    let hidden = autostart_desktop_entry("/usr/bin/whatsapp-rune", true);
    assert!(hidden.contains("Exec=\"/usr/bin/whatsapp-rune\" --hidden\n"));
    assert!(hidden.contains("Type=Application\n"));
    assert!(hidden.contains("X-GNOME-Autostart-enabled=true\n"));
    let shown = autostart_desktop_entry("/usr/bin/whatsapp-rune", false);
    assert!(shown.contains("Exec=\"/usr/bin/whatsapp-rune\"\n"));
    assert!(!shown.contains("--hidden"));
    assert_eq!(
        quote_desktop_exec_arg("/opt/my app/whatsapp%rune"),
        "\"/opt/my app/whatsapp%%rune\""
    );
    assert_eq!(quote_desktop_exec_arg("/bin/a\"b\\c$d`"), "\"/bin/a\\\"b\\\\c\\$d\\`\"");
}

#[test]
fn old_settings_json_keeps_new_small_feature_defaults() {
    let mut value = serde_json::to_value(AppSettings::default()).unwrap();
    let object = value.as_object_mut().unwrap();
    for key in ["start_at_login", "status_archive_enabled", "call_favorite_contacts"] {
        object.remove(key);
    }
    let old: AppSettings = serde_json::from_value(value).unwrap();
    assert!(!old.start_at_login);
    assert!(old.status_archive_enabled);
    assert!(old.call_favorite_contacts.is_empty());
}

#[test]
fn event_creation_and_rsvp_carry_the_plus_one_flag_and_count() {
    let kind = event_kind(
        "Launch".into(),
        None,
        1_700_000_000,
        None,
        None,
        None,
        true,
    );
    assert!(matches!(
        kind,
        MessageKind::Event {
            extra_guests_allowed: true,
            ..
        }
    ));
    let no_guests = event_kind(
        "Launch".into(),
        None,
        1_700_000_000,
        None,
        None,
        None,
        false,
    );
    assert_eq!(
        normalized_event_extra_guests(&kind, EventRsvpStatus::Going, 5),
        1
    );
    assert_eq!(
        normalized_event_extra_guests(&kind, EventRsvpStatus::Maybe, 1),
        1
    );
    assert_eq!(
        normalized_event_extra_guests(&kind, EventRsvpStatus::NotGoing, 1),
        0
    );
    assert_eq!(
        normalized_event_extra_guests(&no_guests, EventRsvpStatus::Going, 1),
        0
    );
    assert_eq!(
        normalized_event_extra_guests(&MessageKind::Text("hi".into()), EventRsvpStatus::Going, 1),
        0
    );
}

#[test]
fn call_favorites_toggle_and_round_trip_in_settings() {
    let mut settings = AppSettings::default();
    assert!(!settings.is_call_favorite("15550002222@s.whatsapp.net"));
    assert!(settings.toggle_call_favorite("15550002222@s.whatsapp.net"));
    assert!(settings.is_call_favorite("15550002222@s.whatsapp.net"));
    let round: AppSettings =
        serde_json::from_str(&serde_json::to_string(&settings).unwrap()).unwrap();
    assert!(round.is_call_favorite("15550002222@s.whatsapp.net"));
    assert!(!settings.toggle_call_favorite("15550002222@s.whatsapp.net"));
    assert!(!settings.is_call_favorite("15550002222@s.whatsapp.net"));
}
