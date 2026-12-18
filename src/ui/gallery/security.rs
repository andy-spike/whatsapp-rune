use super::*;

fn qr_card(width: usize, runs: &[(usize, usize, usize)]) -> El {
    let modules = width + QR_QUIET_ZONE * 2;
    let module = (QR_TARGET / modules as f32).floor().max(2.0);
    let side = module * modules as f32;
    let mut canvas = el().size(side, side);
    for &(y, x, len) in runs {
        canvas = canvas.child(
            el().pin(
                Some((x + QR_QUIET_ZONE) as f32 * module),
                Some((y + QR_QUIET_ZONE) as f32 * module),
                None,
                None,
            )
            .size(len as f32 * module, module)
            .fill(Color::BLACK),
        );
    }
    el().key("security-qr")
        .role("image")
        .label("Security code QR")
        .size(QR_TARGET, QR_TARGET)
        .radius(12.0)
        .center()
        .fill(Color::WHITE)
        .child(canvas)
}

pub fn security_code_overlay(s: &AppUiState, t: &WhatsAppTheme, layer: &mut Vec<El>) {
    let Some(state) = s.contacts.security_code.as_ref() else {
        return;
    };
    let k = &t.kit;
    let target = if state.name.trim().is_empty() {
        state.user.to_string()
    } else {
        state.name.clone()
    };
    let mut body = col()
        .key("security-code-body")
        .w_full()
        .gap(14.0)
        .items_center()
        .child(
            text(format!(
                "Compare this 60-digit code with {target}. It should match on both devices.",
            ))
            .font(typo::UI)
            .color(t.text_secondary)
            .wrap()
            .w_full()
            .align(rune::Align::Center),
        );
    let groups = security_code_groups(&state.digits);
    if state.is_loading() {
        body = body.child(
            col()
                .key("security-code-loading")
                .py(32.0)
                .gap(12.0)
                .center()
                .child(Spinner::new().size(24.0).color(t.accent).build(k))
                .child(
                    text("Loading security code…")
                        .font(typo::UI)
                        .color(t.text_secondary),
                ),
        );
    } else if groups.len() == 12 {
        let mut grid = col()
            .key("security-code-grid")
            .w_full()
            .gap(10.0)
            .py(4.0);
        let code_font = TextStyle::new(18.0, 500.0).mono().tracking(0.6);
        for (row_index, chunk) in groups.chunks(3).enumerate() {
            let mut line = row().w_full().gap(8.0);
            for (column, group) in chunk.iter().enumerate() {
                let index = row_index * 3 + column;
                line = line.child(
                    el().key(format!("security-group-{index}"))
                        .grow(1.0)
                        .center()
                        .child(text(group.clone()).font(code_font).color(t.text)),
                );
            }
            grid = grid.child(line);
        }
        body = body.child(grid);
        if let Some(data) = state.qr_data.as_deref().filter(|data| !data.is_empty())
            && let Some((width, runs)) = crate::ui::linking::qr_runs(data)
        {
            body = body.child(qr_card(width, &runs));
        }
    } else {
        body = body.child(
            text("Couldn't load the security code.")
                .font(typo::UI)
                .color(t.danger),
        );
        let user = state.user.clone();
        let name = state.name.clone();
        body = body.child(
            el().key("security-retry").child(
                Button::new("Try again")
                    .variant(ButtonVariant::Ghost)
                    .on_press(move |s: &mut AppUiState| {
                        s.open_security_code(user.clone(), name.clone());
                    })
                    .build(k),
            ),
        );
    }
    let footer = row()
        .w_full()
        .gap(8.0)
        .child(el().grow(1.0))
        .child(
            el().key("security-close").child(
                Button::new("Close")
                    .variant(ButtonVariant::Ghost)
                    .on_press(close_security_code)
                    .build(k),
            ),
        );
    Dialog::new("verify-security-code", "Verify security code")
        .open(true)
        .width(460.0)
        .fit()
        .body_padded(true)
        .child(body)
        .footer(footer)
        .on_close(close_security_code)
        .build(k, layer);
}
