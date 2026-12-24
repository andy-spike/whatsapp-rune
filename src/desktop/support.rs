use std::fs;
use std::io;

use url::Url;

use super::AppPaths;

pub const APP_NAME: &str = "WhatsApp Rune";
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
pub const REPOSITORY: &str = env!("CARGO_PKG_REPOSITORY");

pub const INSTALL_COMMAND: &str = "curl -fsSL https://raw.githubusercontent.com/andy-spike/whatsapp-rune/main/install.sh | sh";

const REPORT_TEMPLATE: &str = "\
**What happened?**


**What did you expect?**


**How can we repeat it?**


Please don't include message text, phone numbers or QR codes. This report is public.

---
";

fn system_name() -> String {
    fs::read_to_string("/etc/os-release")
        .ok()
        .and_then(|release| {
            release
                .lines()
                .find_map(|line| line.strip_prefix("PRETTY_NAME="))
                .map(|name| name.trim_matches('"').to_owned())
        })
        .unwrap_or_else(|| "Linux".to_owned())
}

fn desktop_name() -> String {
    let name = |key: &str| std::env::var(key).ok().filter(|value| !value.is_empty());
    match (name("XDG_CURRENT_DESKTOP"), name("XDG_SESSION_TYPE")) {
        (Some(desktop), Some(session)) => format!("{desktop} ({session})"),
        (Some(value), None) | (None, Some(value)) => value,
        (None, None) => "Unknown".to_owned(),
    }
}

pub fn problem_report_url() -> String {
    let base = format!("{REPOSITORY}/issues/new");
    let body = format!(
        "{REPORT_TEMPLATE}Version: {VERSION}\nSystem: {}\nDesktop: {}\n",
        system_name(),
        desktop_name()
    );
    Url::parse_with_params(&base, [("body", body)]).map_or(base, String::from)
}

pub fn open_log_folder() -> io::Result<()> {
    let paths = AppPaths::resolve()?;
    paths.ensure_dirs()?;
    open::that_detached(paths.log_dir)
}
