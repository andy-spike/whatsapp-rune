use super::*;

pub(super) fn poll_dialog_overlay(s: &AppUiState, t: &WhatsAppTheme, layer: &mut Vec<El>) {
    let Some(dialog) = s.composer.create_poll_dialog.as_ref() else {
        return;
    };
    let k = &t.kit;
    let labels = ["Poll", "Quiz"];
    let selected = if dialog.is_quiz { 1 } else { 0 };
    let modes = SegmentedControl::new(&labels, Some(selected))
        .label("Poll type")
        .on_pick(|s: &mut AppUiState, index: usize, _tx| {
            s.composer_step(ComposerEvent::SetPollQuiz(index == 1));
        })
        .build(k);
    let question = TextInput::new(&dialog.question)
        .placeholder("Ask a question")
        .label("Question")
        .width(None)
        .on_edit_opt(|s: &mut AppUiState| {
            s.composer
                .create_poll_dialog
                .as_mut()
                .map(|dialog| &mut dialog.question)
        })
        .build(k)
        .key("poll-dialog-question");
    let mut options_list = col().w_full().gap(8.0);
    for index in 0..dialog.options.len() {
        let mut option_row = row().w_full().gap(8.0).center_y();
        if dialog.is_quiz {
            let selected = dialog.correct_option == Some(index);
            let correct = el()
                .key(format!("poll-dialog-correct/{index}"))
                .size(26.0, 26.0)
                .center()
                .radius(13.0)
                .role("radio")
                .label(format!("Mark option {} as correct", index + 1))
                .checked(selected)
                .focusable(true)
                .press_on_return()
                .cursor(Cursor::Pointer)
                .hover(t.tok.hover)
                .on_press(move |s: &mut AppUiState| {
                    s.composer_step(ComposerEvent::SetPollCorrectOption(index));
                })
                .child(choice_marker(selected, false, t));
            option_row = option_row.child(correct);
        }
        let input = TextInput::new(&dialog.options[index])
            .placeholder(format!("Option {}", index + 1))
            .label(format!("Option {}", index + 1))
            .width(None)
            .on_edit_opt(move |s: &mut AppUiState| {
                s.composer
                    .create_poll_dialog
                    .as_mut()
                    .and_then(|dialog| dialog.options.get_mut(index))
            })
            .build(k)
            .key(format!("poll-dialog-option/{index}"));
        option_row = option_row.child(el().grow(1.0).shrink().min_w(0.0).child(input));
        if dialog.options.len() > 2 {
            let remove = el()
                .key(format!("poll-dialog-remove/{index}"))
                .size(28.0, 28.0)
                .radius(14.0)
                .center()
                .role("button")
                .label(format!("Remove option {}", index + 1))
                .focusable(true)
                .press_on_return()
                .cursor(Cursor::Pointer)
                .hover(t.tok.hover)
                .press(t.tok.press)
                .on_press(move |s: &mut AppUiState| {
                    s.composer_step(ComposerEvent::RemovePollOption(index));
                })
                .child(icon(&glyphs::CLOSE, 14.0).color(t.text_secondary));
            option_row = option_row.child(remove);
        }
        options_list = options_list.child(option_row);
    }
    let mut body = col()
        .w_full()
        .gap(12.0)
        .child(modes)
        .child(field(t, "Question", question))
        .child(field(t, "Options", options_list));
    if dialog.options.len() < 12 {
        body = body.child(
            Button::new("Add option")
                .variant(ButtonVariant::Ghost)
                .on_press(|s: &mut AppUiState| {
                    s.composer_step(ComposerEvent::AddPollOption);
                })
                .build(k)
                .key("poll-dialog-add"),
        );
    }
    if !dialog.is_quiz {
        body = body.child(setting_row(
            t,
            "poll-dialog-multiple",
            "Allow multiple answers",
            Some("Let people pick more than one option"),
            Toggle::new(dialog.multiple).on_toggle(|s: &mut AppUiState| {
                s.composer_step(ComposerEvent::TogglePollMultiple);
            }),
        ));
    }
    let footer = row()
        .w_full()
        .justify_end()
        .gap(8.0)
        .child(
            Button::new("Cancel")
                .variant(ButtonVariant::Ghost)
                .on_press(close_poll_dialog)
                .build(k)
                .key("poll-dialog-cancel"),
        )
        .child(
            Button::new(if dialog.is_quiz {
                "Create quiz"
            } else {
                "Create poll"
            })
            .variant(ButtonVariant::Submit)
            .on_press(submit_poll_dialog)
            .build(k)
            .key("poll-dialog-submit"),
        );
    Dialog::new(
        "create-poll-dialog",
        if dialog.is_quiz {
            "Create quiz"
        } else {
            "Create poll"
        },
    )
    .open(true)
    .width(460.0)
    .fit()
    .body_padded(true)
    .body_scrollable(true)
    .child(body)
    .footer(footer)
    .on_close(close_poll_dialog)
    .build(k, layer);
}
