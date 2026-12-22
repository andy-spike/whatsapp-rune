use whatsapp_rune_domain::domain::{
    AppSettings, autostart_desktop_entry, autostart_desktop_path, quote_desktop_exec_arg,
};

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
