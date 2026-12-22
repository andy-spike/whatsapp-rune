use crate::domain::{InteractiveAction, InteractiveListRow, InteractiveListSection, safe_http_url};
use serde_json::Value;

pub(super) fn json_string(value: &Value, keys: &[&str]) -> Option<String> {
    for key in keys {
        if let Some(text) = value.get(*key).and_then(Value::as_str)
            && !text.trim().is_empty()
        {
            return Some(text.trim().to_owned());
        }
    }
    None
}

fn json_array<'a>(value: &'a Value, keys: &[&str]) -> Option<&'a [Value]> {
    keys.iter()
        .find_map(|key| value.get(*key).and_then(Value::as_array).map(Vec::as_slice))
}

fn parse_native_sections(value: &Value) -> Vec<InteractiveListSection> {
    let Some(sections) = json_array(value, &["sections"]) else {
        return Vec::new();
    };
    sections
        .iter()
        .map(|section| {
            let title = json_string(section, &["title"]);
            let rows = json_array(section, &["rows"])
                .unwrap_or(&[])
                .iter()
                .filter_map(|row| {
                    let id = json_string(row, &["id", "row_id", "rowId"])?;
                    let title = json_string(row, &["title", "text", "display_text"])
                        .unwrap_or_else(|| id.clone());
                    Some(InteractiveListRow {
                        id,
                        title,
                        description: json_string(row, &["description", "subtitle"]),
                    })
                })
                .collect();
            InteractiveListSection { title, rows }
        })
        .filter(|section| !section.rows.is_empty())
        .collect()
}

pub(super) fn native_flow_action(
    name: Option<&str>,
    params_json: Option<&str>,
    fallback_label: Option<&str>,
) -> InteractiveAction {
    let parsed = params_json
        .and_then(|raw| serde_json::from_str::<Value>(raw).ok())
        .unwrap_or(Value::Null);
    let label = json_string(
        &parsed,
        &[
            "display_text",
            "displayText",
            "text",
            "label",
            "title",
            "button_text",
            "buttonText",
        ],
    )
    .or_else(|| fallback_label.map(str::to_owned));
    let unsupported = || InteractiveAction::Unsupported {
        label: "Continue on your phone".to_owned(),
    };
    let name = name.unwrap_or("").trim().to_ascii_lowercase();
    match name.as_str() {
        "quick_reply" => {
            let id = json_string(&parsed, &["id", "button_id", "buttonId", "quick_reply_id"]);
            match id {
                Some(id) => InteractiveAction::QuickReply {
                    id,
                    label: label.unwrap_or_else(|| "Reply".to_owned()),
                    params_json: Some(
                        params_json
                            .filter(|raw| !raw.trim().is_empty())
                            .unwrap_or("{}")
                            .to_owned(),
                    ),
                    index: None,
                },
                None => unsupported(),
            }
        }
        "cta_url" => {
            let url = json_string(&parsed, &["url", "merchant_url", "merchantUrl"])
                .and_then(|url| safe_http_url(url.as_str()));
            match url {
                Some(url) => InteractiveAction::OpenUrl {
                    label: label.unwrap_or_else(|| "Open link".to_owned()),
                    url,
                },
                None => unsupported(),
            }
        }
        "cta_call" => {
            let phone = json_string(&parsed, &["phone_number", "phoneNumber", "phone"]);
            match phone {
                Some(phone) => InteractiveAction::CallPhone {
                    label: label.unwrap_or_else(|| "Call".to_owned()),
                    phone,
                },
                None => unsupported(),
            }
        }
        "cta_copy" => {
            let code = json_string(&parsed, &["copy_code", "copyCode", "code"]);
            match code {
                Some(code) => InteractiveAction::CopyCode {
                    label: label.unwrap_or_else(|| "Copy".to_owned()),
                    code,
                },
                None => unsupported(),
            }
        }
        "single_select" => {
            let sections = parse_native_sections(&parsed);
            if sections.is_empty() {
                unsupported()
            } else {
                InteractiveAction::SelectFromList {
                    label: label.unwrap_or_else(|| "Select an option".to_owned()),
                    sections,
                }
            }
        }
        _ => unsupported(),
    }
}
