use super::*;
use crate::ui::state::{QuickReplyEditorPhase, QuickReplyEvent};
use rune_kit::{TextArea, TextInput};

fn field(t: &WhatsAppTheme, label: &str, input: El) -> El {
    col()
        .w_full()
        .gap(4.0)
        .child(
            text(label.to_owned())
                .font(typo::SECTION)
                .color(t.text_secondary),
        )
        .child(input)
}

pub(super) fn quick_replies(s: &AppUiState, t: &WhatsAppTheme) -> El {
    let k = &t.kit;
    let content = match &s.quick_replies.editor {
        QuickReplyEditorPhase::Editing { shortcut, .. } => {
            let shortcut_input = TextInput::new(shortcut)
                .placeholder("Shortcut, e.g. greet")
                .label("Shortcut")
                .width(None)
                .on_edit_opt(|s: &mut AppUiState| match &mut s.quick_replies.editor {
                    QuickReplyEditorPhase::Editing { shortcut, .. } => Some(shortcut),
                    QuickReplyEditorPhase::Closed => None,
                })
                .build(k)
                .key("qr-editor-shortcut");
            let message_input = TextArea::new(match &s.quick_replies.editor {
                QuickReplyEditorPhase::Editing { message, .. } => message,
                QuickReplyEditorPhase::Closed => {
                    return group(t, "settings-quick-replies", "Quick replies", Vec::new());
                }
            })
            .placeholder("Message to insert")
            .label("Message")
            .width(None)
            .auto_grow(3, 6)
            .on_edit_opt(|s: &mut AppUiState| match &mut s.quick_replies.editor {
                QuickReplyEditorPhase::Editing { message, .. } => Some(message),
                QuickReplyEditorPhase::Closed => None,
            })
            .build(k)
            .key("qr-editor-message");
            let actions = row()
                .w_full()
                .justify_end()
                .gap(8.0)
                .child(
                    Button::new("Cancel")
                        .variant(ButtonVariant::Ghost)
                        .on_press(|s: &mut AppUiState| {
                            s.quick_replies_step(QuickReplyEvent::CancelEdit);
                        })
                        .build(k)
                        .key("qr-editor-cancel"),
                )
                .child(
                    Button::new("Save quick reply")
                        .variant(ButtonVariant::Submit)
                        .on_press(|s: &mut AppUiState| {
                            s.quick_replies_step(QuickReplyEvent::Save);
                        })
                        .build(k)
                        .key("qr-editor-save"),
                );
            col()
                .key("qr-editor")
                .w_full()
                .gap(10.0)
                .child(field(t, "Shortcut (typed as /shortcut)", shortcut_input))
                .child(field(t, "Message", message_input))
                .child(actions)
        }
        QuickReplyEditorPhase::Closed => {
            let mut list = col().key("qr-list").w_full().gap(8.0);
            if s.quick_replies.items.is_empty() {
                list = list.child(
                    text(
                        "No quick replies yet. Add one to insert saved replies by typing / in a chat.",
                    )
                    .font(NOTE)
                    .color(t.text_secondary)
                    .wrap()
                    .w_full(),
                );
            }
            for reply in &s.quick_replies.items {
                let edit_id = reply.id.clone();
                let delete_id = reply.id.clone();
                let preview = reply.message.replace('\n', " ");
                list = list.child(
                    row()
                        .key(format!("qr-row/{}", reply.id))
                        .w_full()
                        .gap(8.0)
                        .center_y()
                        .px(8.0)
                        .py(6.0)
                        .radius(8.0)
                        .fill(card_fill(t))
                        .child(
                            col()
                                .grow(1.0)
                                .shrink()
                                .min_w(0.0)
                                .gap(2.0)
                                .child(
                                    text(format!("/{}", reply.shortcut))
                                        .font(BODY)
                                        .color(t.text)
                                        .truncate(),
                                )
                                .child(text(preview).font(NOTE).color(t.text_secondary).truncate()),
                        )
                        .child(
                            Button::new("Edit")
                                .variant(ButtonVariant::Ghost)
                                .on_press(move |s: &mut AppUiState| {
                                    s.quick_replies_step(QuickReplyEvent::StartEdit(
                                        edit_id.clone(),
                                    ));
                                })
                                .build(k)
                                .key(format!("qr-edit/{}", reply.id)),
                        )
                        .child(
                            Button::new("Delete")
                                .variant(ButtonVariant::Ghost)
                                .on_press(move |s: &mut AppUiState| {
                                    s.quick_replies_step(QuickReplyEvent::Delete(
                                        delete_id.clone(),
                                    ));
                                })
                                .build(k)
                                .key(format!("qr-delete/{}", reply.id)),
                        ),
                );
            }
            list = list.child(
                row().w_full().child(
                    Button::new("Add quick reply")
                        .variant(ButtonVariant::Outline)
                        .on_press(|s: &mut AppUiState| {
                            s.quick_replies_step(QuickReplyEvent::StartAdd);
                        })
                        .build(k)
                        .key("qr-add"),
                ),
            );
            list
        }
    };
    group(t, "settings-quick-replies", "Quick replies", vec![content])
}
