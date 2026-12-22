use std::path::{Path, PathBuf};

pub const AUTOSTART_FILE_NAME: &str = "whatsapp-rune.desktop";

pub fn autostart_desktop_path(config_home: &Path) -> PathBuf {
    config_home.join("autostart").join(AUTOSTART_FILE_NAME)
}

pub fn quote_desktop_exec_arg(arg: &str) -> String {
    let mut out = String::with_capacity(arg.len() + 8);
    out.push('"');
    for ch in arg.chars() {
        match ch {
            '%' => out.push_str("%%"),
            '\\' | '"' | '`' | '$' => {
                out.push('\\');
                out.push(ch);
            }
            _ => out.push(ch),
        }
    }
    out.push('"');
    out
}

pub fn autostart_desktop_entry(exec_path: &str, start_hidden: bool) -> String {
    let mut exec = quote_desktop_exec_arg(exec_path);
    if start_hidden {
        exec.push_str(" --hidden");
    }
    format!(
        "[Desktop Entry]\n\
Type=Application\n\
Version=1.0\n\
Name=WhatsApp\n\
Comment=WhatsApp desktop client\n\
Exec={exec}\n\
Terminal=false\n\
X-GNOME-Autostart-enabled=true\n"
    )
}
