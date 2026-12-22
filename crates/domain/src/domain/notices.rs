use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountNotices {
    #[serde(default)]
    pub loaded: bool,
    #[serde(default)]
    pub reachout_active: bool,
    #[serde(default)]
    pub reachout_ends_at: Option<i64>,
    #[serde(default)]
    pub reachout_enforcement_type: Option<String>,
    #[serde(default)]
    pub capping_status: Option<String>,
    #[serde(default)]
    pub total_quota: Option<u64>,
    #[serde(default)]
    pub used_quota: Option<u64>,
    #[serde(default)]
    pub remaining_quota: Option<u64>,
    #[serde(default)]
    pub cycle_end_timestamp: Option<i64>,
    #[serde(default)]
    pub ote_status: Option<String>,
    #[serde(default)]
    pub mv_status: Option<String>,
    #[serde(default)]
    pub reachout_error: Option<String>,
    #[serde(default)]
    pub capping_error: Option<String>,
}

impl AccountNotices {
    pub fn capping_restricts_new_chats(&self) -> bool {
        matches!(self.capping_status.as_deref(), Some("CAPPED"))
            || self.remaining_quota == Some(0)
    }

    pub fn has_notice(&self) -> bool {
        self.reachout_active
            || matches!(
                self.capping_status.as_deref(),
                Some("FIRST_WARNING" | "SECOND_WARNING" | "CAPPED")
            )
            || self.capping_restricts_new_chats()
    }

    pub fn plain_lines(&self, now: i64) -> Vec<String> {
        let mut lines = Vec::new();
        if self.reachout_active {
            let mut line =
                "WhatsApp has temporarily limited who you can start chats with.".to_owned();
            if let Some(ends) = self.reachout_ends_at {
                let remaining = ends.saturating_sub(now);
                if remaining > 0 {
                    let hours = remaining.saturating_add(3599) / 3600;
                    line.push_str(&format!(
                        " You can message new people again in about {}.",
                        if hours == 1 {
                            "1 hour".to_owned()
                        } else {
                            format!("{hours} hours")
                        }
                    ));
                }
            }
            lines.push(line);
        }
        match self.capping_status.as_deref() {
            Some("CAPPED") => {
                let mut line =
                    "You've reached the limit for starting new chats this cycle.".to_owned();
                if let Some(ends) = self.cycle_end_timestamp {
                    let remaining = ends.saturating_sub(now);
                    if remaining > 0 {
                        let hours = remaining.saturating_add(3599) / 3600;
                        line.push_str(&format!(
                            " New chats unlock in about {}.",
                            if hours == 1 {
                                "1 hour".to_owned()
                            } else {
                                format!("{hours} hours")
                            }
                        ));
                    }
                }
                lines.push(line);
            }
            Some("FIRST_WARNING" | "SECOND_WARNING") => {
                let mut line =
                    "You're close to WhatsApp's limit for starting new chats this cycle."
                        .to_owned();
                if let Some(remaining) = self.remaining_quota {
                    line.push_str(&format!(
                        " You can start {} more new chat{} before the limit.",
                        remaining,
                        if remaining == 1 { "" } else { "s" }
                    ));
                }
                lines.push(line);
            }
            _ => {
                if let Some(remaining) = self.remaining_quota
                    && self.total_quota.is_some_and(|total| remaining < total)
                {
                    lines.push(format!(
                        "You can start {remaining} more new chat{} this cycle.",
                        if remaining == 1 { "" } else { "s" }
                    ));
                }
            }
        }
        lines
    }
}
