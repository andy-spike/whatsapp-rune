use super::*;

pub(super) fn comments_dialog_overlay(s: &AppUiState, t: &WhatsAppTheme, layer: &mut Vec<El>) {
    let Some(dialog) = s.communities.comments_dialog.as_ref() else {
        return;
    };
    if s.is_chat_locked_hidden(&dialog.chat)
        || s.is_community_id_locked_hidden(&dialog.chat)
        || s.communities
            .items
            .iter()
            .any(|c| c.announcement_chat_id.as_ref() == Some(&dialog.chat) && s.is_community_locked_hidden(c))
    {
        return;
    }
    let k = &t.kit;
    let parent_preview = if dialog.parent_preview.trim().is_empty() {
        "Announcement".to_owned()
    } else {
        dialog.parent_preview.clone()
    };
    let parent_card = col()
        .key("comments-parent")
        .w_full()
        .gap(4.0)
        .px(12.0)
        .py(10.0)
        .radius(10.0)
        .fill(t.header)
        .border(1.0, t.separator)
        .child(
            text("Announcement")
                .font(typo::SECTION)
                .color(t.text_secondary),
        )
        .child(
            text(parent_preview)
                .font(typo::UI)
                .color(t.text)
                .wrap()
                .w_full(),
        );
    let mut list = col()
        .key("comments-list")
        .w_full()
        .h(260.0)
        .gap(10.0)
        .py(4.0)
        .scroll(ScrollSpec::default()).on_scroll_offset(|_| crate::ui::widgets::note_scroll_activity());
    if dialog.is_loading() && dialog.comments.is_empty() {
        list = list.child(
            row()
                .key("comments-loading")
                .w_full()
                .py(24.0)
                .center()
                .child(Spinner::new().build(k)),
        );
    } else if dialog.comments.is_empty() {
        list = list.child(
            col()
                .key("comments-empty")
                .w_full()
                .py(28.0)
                .center()
                .child(
                    text("No comments yet")
                        .font(typo::UI)
                        .color(t.text_secondary),
                ),
        );
    } else {
        for comment in &dialog.comments {
            list = list.child(comment_row(s, t, comment));
        }
    }
    let input = TextInput::new(&dialog.input)
        .placeholder("Add a comment…")
        .label("Add a comment")
        .width(None)
        .on_edit_opt(|s: &mut AppUiState| {
            s.communities
                .comments_dialog
                .as_mut()
                .map(|dialog| &mut dialog.input)
        })
        .on_submit(|s: &mut AppUiState, _tx| s.submit_comment_dialog())
        .build(k)
        .key("comment-input");
    let can_send = !dialog.input.text.trim().is_empty();
    let reply = row()
        .key("comments-reply")
        .w_full()
        .gap(8.0)
        .center_y()
        .child(el().grow(1.0).shrink().min_w(0.0).child(input))
        .child(
            Button::new("Send")
                .variant(ButtonVariant::Submit)
                .disabled(!can_send)
                .on_press(|s: &mut AppUiState| s.submit_comment_dialog())
                .build(k)
                .key("comment-send"),
        );
    let body = col()
        .w_full()
        .gap(10.0)
        .child(parent_card)
        .child(el().w_full().h(1.0).fill(t.separator))
        .child(list.scroll_bar(k))
        .child(reply);
    let footer = row().w_full().justify_end().child(
        Button::new("Close")
            .variant(ButtonVariant::Ghost)
            .on_press(|s: &mut AppUiState| s.close_comments_dialog())
            .build(k)
            .key("comments-close"),
    );
    Dialog::new("comments", "Comments")
        .open(true)
        .width(460.0)
        .fit()
        .body_padded(true)
        .child(body)
        .footer(footer)
        .on_close(|s: &mut AppUiState| s.close_comments_dialog())
        .build(k, layer);
}

pub(super) fn comment_row(
    s: &AppUiState,
    t: &WhatsAppTheme,
    comment: &crate::domain::CommentItem,
) -> El {
    let name = if comment.outgoing {
        "You".to_owned()
    } else {
        crate::ui::format::phone_display(&comment.sender_name)
    };
    row()
        .key(format!("comment-{}", comment.id))
        .w_full()
        .gap(8.0)
        .items_start()
        .child(photo_avatar(
            s,
            t,
            comment.sender_id.as_str(),
            &initials_of(&name),
            None,
            28.0,
            1.0,
        ))
        .child(
            col()
                .grow(1.0)
                .shrink()
                .min_w(0.0)
                .gap(2.0)
                .child(
                    row()
                        .w_full()
                        .gap(6.0)
                        .center_y()
                        .child(
                            text(name)
                                .font(typo::CAPTION_STRONG)
                                .color(t.text)
                                .truncate(),
                        )
                        .child(
                            text(format_time(comment.timestamp))
                                .font(typo::META)
                                .color(t.text_secondary),
                        ),
                )
                .child(
                    text(comment.text.clone())
                        .font(typo::BODY)
                        .color(t.text)
                        .wrap()
                        .w_full(),
                ),
        )
}
