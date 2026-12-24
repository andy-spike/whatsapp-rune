use rune::{Color, Cx, El, TextEdit, TextStyle, col, el, icon, oklch, row, text};
use rune_kit::{Button, ButtonVariant, Spinner, TextInput, glyphs};

use crate::domain::{AuthPrompt, ConnectionState};
use crate::theme::WhatsAppTheme;
use crate::ui::state::{AppUiState, LinkNotice, SessionEvent};
use crate::ui::typo;

const QUIET_ZONE: usize = 4;
const QR_TARGET: f32 = 264.0;

pub type QrRun = (usize, usize, usize);

pub fn qr_runs(data: &str) -> Option<(usize, Vec<QrRun>)> {
    let code = qrcode::QrCode::new(data.as_bytes()).ok()?;
    let width = code.width();
    let colors = code.to_colors();
    let mut runs = Vec::new();
    for y in 0..width {
        let mut x = 0;
        while x < width {
            if colors[y * width + x] == qrcode::Color::Dark {
                let start = x;
                while x < width && colors[y * width + x] == qrcode::Color::Dark {
                    x += 1;
                }
                runs.push((y, start, x - start));
            } else {
                x += 1;
            }
        }
    }
    Some((width, runs))
}

pub fn linking_view(s: &AppUiState, t: &WhatsAppTheme, _cx: &mut Cx<AppUiState>) -> El {
    let card = match s.session.link_notice {
        LinkNotice::Unread => link_notice_card(t),
        LinkNotice::Accepted => col()
            .w_full()
            .gap(20.0)
            .items_center()
            .child(linking_card(s, t))
            .child(encryption_note(t)),
    };

    col()
        .key("linking")
        .w_full()
        .h_full()
        .fill(t.chat_bg)
        .padding(32.0)
        .gap(20.0)
        .center()
        .child(brand(t))
        .child(card)
}

fn encryption_note(t: &WhatsAppTheme) -> El {
    row()
        .gap(6.0)
        .center_y()
        .child(icon(&glyphs::LOCK, 12.0).color(t.text_secondary))
        .child(
            text("Your personal messages are end-to-end encrypted")
                .font(typo::LABEL)
                .color(t.text_secondary),
        )
}

fn linking_card(s: &AppUiState, t: &WhatsAppTheme) -> El {
    let content = if s.session.is_pairing_phone() {
        phone_mode(s, t)
    } else {
        qr_mode(s, t)
    };
    row()
        .key("linking-card")
        .w_full()
        .max_w(880.0)
        .padding(40.0)
        .gap(48.0)
        .radius(18.0)
        .fill(t.sidebar)
        .border(1.0, t.separator)
        .shadow(12.0, 40.0, t.tok.shadow_soft)
        .child(instructions(s, t))
        .child(content)
}

const LINK_NOTICES: [(&str, &str); 3] = [
    (
        "This isn't an official app",
        "It isn't made by, connected to or endorsed by WhatsApp or Meta.",
    ),
    (
        "Your account could be restricted",
        "WhatsApp doesn't allow unofficial apps and may limit or ban accounts that use them.",
    ),
    (
        "Messages on this computer aren't encrypted",
        "Your chats are saved here so they open quickly. Anyone who can read your files can read them.",
    ),
];

fn link_notice_card(t: &WhatsAppTheme) -> El {
    let mut points = col().w_full().gap(18.0);
    for (title, detail) in LINK_NOTICES {
        points = points.child(
            col()
                .w_full()
                .gap(3.0)
                .child(
                    text(title)
                        .font(typo::HEADING)
                        .color(t.text)
                        .wrap()
                        .w_full(),
                )
                .child(
                    text(detail)
                        .font(TextStyle::new(14.0, 400.0).lh(20.0))
                        .color(t.text_secondary)
                        .wrap()
                        .w_full(),
                ),
        );
    }
    col()
        .key("link-notice")
        .w_full()
        .max_w(560.0)
        .padding(36.0)
        .gap(24.0)
        .radius(18.0)
        .fill(t.sidebar)
        .border(1.0, t.separator)
        .shadow(12.0, 40.0, t.tok.shadow_soft)
        .child(
            text("Before you link your phone")
                .font(typo::DISPLAY)
                .color(t.text)
                .wrap(),
        )
        .child(points)
        .child(
            Button::new("I understand, continue")
                .variant(ButtonVariant::Submit)
                .on_press(|s: &mut AppUiState| {
                    s.session_step(SessionEvent::AcceptLinkNotice);
                })
                .build(&t.kit)
                .key("link-notice-accept")
                .w_full(),
        )
}

fn brand(t: &WhatsAppTheme) -> El {
    row()
        .gap(10.0)
        .center_y()
        .child(
            el().size(28.0, 28.0)
                .radius(14.0)
                .center()
                .fill(t.accent)
                .child(
                    text("W")
                        .font(TextStyle::new(15.0, 800.0))
                        .color(t.on_accent),
                ),
        )
        .child(
            text("WhatsApp")
                .font(TextStyle::new(17.0, 700.0).tracking(-0.2))
                .color(t.text),
        )
}

fn instructions(s: &AppUiState, t: &WhatsAppTheme) -> El {
    let steps: [&str; 4] = if s.session.is_pairing_phone() {
        [
            "Open WhatsApp on your phone",
            "Tap Menu or Settings and select Linked Devices",
            "Tap Link a device, then Link with phone number instead",
            "Enter the 8-character code shown here",
        ]
    } else {
        [
            "Open WhatsApp on your phone",
            "Tap Menu or Settings and select Linked Devices",
            "Tap Link a device",
            "Point your phone at this screen to scan the code",
        ]
    };
    let mut list = col().gap(16.0).pt(8.0);
    for (i, step) in steps.iter().enumerate() {
        list = list.child(
            row()
                .w_full()
                .gap(12.0)
                .items_start()
                .child(
                    el().size(24.0, 24.0)
                        .radius(12.0)
                        .center()
                        .border(1.0, t.separator)
                        .child(
                            text((i + 1).to_string())
                                .font(typo::CAPTION_STRONG)
                                .color(t.text_secondary),
                        ),
                )
                .child(
                    text(*step)
                        .font(TextStyle::new(15.0, 400.0).lh(22.0))
                        .color(t.text)
                        .wrap()
                        .grow(1.0)
                        .shrink()
                        .min_w(0.0),
                ),
        );
    }
    col()
        .key("linking-instructions")
        .grow(1.0)
        .shrink()
        .min_w(0.0)
        .gap(8.0)
        .child(
            text("Link WhatsApp on your phone")
                .font(typo::DISPLAY)
                .color(t.text)
                .wrap(),
        )
        .child(el().h(8.0))
        .child(list)
}

fn mode_toggle(label: &str, key: &str, t: &WhatsAppTheme, f: fn(&mut AppUiState)) -> El {
    el().key(key.to_owned()).child(
        Button::new(label.to_owned())
            .variant(ButtonVariant::Ghost)
            .on_press(f)
            .build(&t.kit),
    )
}

fn qr_mode(s: &AppUiState, t: &WhatsAppTheme) -> El {
    let panel = match &s.session.auth {
        AuthPrompt::QrCode { data, .. } => match qr_runs(data) {
            Some((width, runs)) => qr_card(width, &runs),
            None => error_panel("Couldn't draw the QR code.", t),
        },
        AuthPrompt::Error(message) => error_panel(message, t),
        AuthPrompt::None | AuthPrompt::PairingCode { .. } => {
            waiting_panel(&s.session.connection, t)
        }
    };
    col()
        .key("qr-mode")
        .gap(14.0)
        .items_center()
        .child(panel)
        .child(mode_toggle(
            "Link with phone number instead",
            "use-phone",
            t,
            |s: &mut AppUiState| {
                s.session_step(SessionEvent::ChoosePhone);
            },
        ))
}

fn qr_card(width: usize, runs: &[QrRun]) -> El {
    let modules = width + QUIET_ZONE * 2;
    let module = (QR_TARGET / modules as f32).floor().max(2.0);
    let side = module * modules as f32;
    let ink = oklch(0.17, 0.0, 0.0);
    let mut canvas = el().size(side, side);
    for &(y, x, len) in runs {
        canvas = canvas.child(
            el().pin(
                Some((x + QUIET_ZONE) as f32 * module),
                Some((y + QUIET_ZONE) as f32 * module),
                None,
                None,
            )
            .size(len as f32 * module, module)
            .fill(ink),
        );
    }
    el().key("qr-code")
        .role("image")
        .label("QR code for linking this device")
        .size(QR_TARGET, QR_TARGET)
        .radius(12.0)
        .center()
        .fill(oklch(1.0, 0.0, 0.0))
        .child(canvas)
}

fn square_panel(key: &str, t: &WhatsAppTheme) -> El {
    col()
        .key(key.to_owned())
        .size(QR_TARGET, QR_TARGET)
        .radius(12.0)
        .padding(20.0)
        .gap(12.0)
        .center()
        .fill(t.row_selected)
}

fn waiting_panel(connection: &ConnectionState, t: &WhatsAppTheme) -> El {
    let label = match connection {
        ConnectionState::Connecting => "Connecting…",
        _ => "Generating QR code…",
    };
    square_panel("qr-waiting", t)
        .child(Spinner::new().size(28.0).color(t.accent).build(&t.kit))
        .child(text(label).font(typo::UI).color(t.text_secondary))
        .child(
            el().key("qr-retry").child(
                Button::new("Try again")
                    .variant(ButtonVariant::Ghost)
                    .on_press(|s: &mut AppUiState| {
                        s.session_step(SessionEvent::Connect);
                    })
                    .build(&t.kit),
            ),
        )
}

fn error_panel(message: &str, t: &WhatsAppTheme) -> El {
    square_panel("qr-error", t)
        .child(icon(&glyphs::WARNING, 26.0).color(t.danger))
        .child(
            text("Couldn't link this device")
                .font(typo::HEADING)
                .color(t.text),
        )
        .child(
            text(message.to_owned())
                .font(typo::UI)
                .color(t.text_secondary)
                .wrap()
                .align(rune::Align::Center)
                .max_lines(4),
        )
        .child(
            el().key("auth-try-again").child(
                Button::new("Try again")
                    .variant(ButtonVariant::Submit)
                    .on_press(|s: &mut AppUiState| {
                        s.session_step(SessionEvent::ClearAuthAndConnect);
                    })
                    .build(&t.kit),
            ),
        )
}

pub fn normalize_phone(input: &str) -> String {
    input
        .chars()
        .filter(char::is_ascii_digit)
        .take(15)
        .collect()
}

pub fn sanitize_phone_input(input: &str) -> String {
    let mut out = String::new();
    let mut digits = 0usize;
    let mut separator = false;
    for ch in input.chars() {
        match ch {
            '+' => {
                if out.is_empty() {
                    out.push('+');
                }
            }
            '0'..='9' => {
                out.push(ch);
                digits += 1;
                separator = false;
            }
            ' ' | '-' if digits > 0 && !separator => {
                out.push(ch);
                separator = true;
            }
            _ => {}
        }
    }
    out
}

fn sanitize_phone_state(s: &mut AppUiState) {
    let clean = sanitize_phone_input(&s.session.phone_input.text);
    if clean != s.session.phone_input.text {
        let focused = s.session.phone_input.focused;
        s.session.phone_input = TextEdit::new(clean);
        s.session.phone_input.focused = focused;
    }
}

fn submit_phone(s: &mut AppUiState) {
    s.session_step(SessionEvent::SubmitPhone);
}

fn back_to_qr(s: &mut AppUiState) {
    s.session_step(SessionEvent::ChooseQr);
}

fn phone_mode(s: &AppUiState, t: &WhatsAppTheme) -> El {
    let panel = match &s.session.auth {
        AuthPrompt::PairingCode { code } => pairing_code_panel(s, code, t),
        other => phone_entry_panel(s, other, t),
    };
    col()
        .gap(14.0)
        .items_center()
        .child(
            el().key("phone-mode-frame")
                .h(QR_TARGET)
                .center()
                .child(panel),
        )
        .child(mode_toggle("Use QR code instead", "use-qr", t, back_to_qr))
}

fn pairing_code_panel(s: &AppUiState, code: &str, t: &WhatsAppTheme) -> El {
    col()
        .key("phone-mode")
        .w(QR_TARGET + 40.0)
        .gap(14.0)
        .child(
            text("Enter this code on your phone")
                .font(typo::HEADING)
                .color(t.text),
        )
        .child(pairing_code_tiles(code, t))
        .child(
            text(format!(
                "Linking +{}",
                normalize_phone(&s.session.phone_input.text)
            ))
            .font(typo::UI)
            .color(t.text_secondary)
            .w_full()
            .truncate(),
        )
}

fn phone_entry_panel(s: &AppUiState, auth: &AuthPrompt, t: &WhatsAppTheme) -> El {
    let k = &t.kit;
    let digits = normalize_phone(&s.session.phone_input.text);
    let input = TextInput::new(&s.session.phone_input)
        .placeholder("Country code and number")
        .label("Phone number")
        .leading(
            text("+")
                .font(TextStyle::new(15.0, 500.0))
                .color(t.text_secondary),
        )
        .large()
        .width(None)
        .invalid(matches!(auth, AuthPrompt::Error(_)))
        .on_edit(|s: &mut AppUiState| &mut s.session.phone_input)
        .on_change(|s: &mut AppUiState, _tx| {
            sanitize_phone_state(s);
            s.session_step(SessionEvent::PhoneInputEdited);
        })
        .on_submit(|s: &mut AppUiState, _tx| submit_phone(s))
        .build(k);

    let mut panel = col()
        .key("phone-mode")
        .w(QR_TARGET + 40.0)
        .gap(14.0)
        .child(
            text("Enter your phone number")
                .font(typo::HEADING)
                .color(t.text),
        )
        .child(
            text("We'll show a code to type into WhatsApp on your phone.")
                .font(typo::UI)
                .color(t.text_secondary)
                .wrap(),
        )
        .child(el().key("phone-input").w_full().child(input));
    if let AuthPrompt::Error(message) = auth {
        panel = panel.child(error_banner(message, t));
    }
    panel.child(
        el().key("phone-submit").w_full().child(
            Button::new("Get code")
                .variant(ButtonVariant::Submit)
                .disabled(digits.len() < 7)
                .on_press(submit_phone)
                .build(k)
                .w_full(),
        ),
    )
}

fn error_banner(message: &str, t: &WhatsAppTheme) -> El {
    let tint = if t.dark {
        oklch(0.30, 0.06, 25.0)
    } else {
        oklch(0.95, 0.03, 25.0)
    };
    row()
        .key("auth-error")
        .role("alert")
        .w_full()
        .px(12.0)
        .py(10.0)
        .gap(8.0)
        .radius(8.0)
        .fill(tint)
        .child(icon(&glyphs::WARNING, 15.0).color(t.danger))
        .child(
            text(message.to_owned())
                .font(typo::UI)
                .color(t.text)
                .wrap_anywhere()
                .max_lines(3)
                .grow(1.0)
                .shrink()
                .min_w(0.0),
        )
}

pub fn pairing_code_groups(code: &str) -> Vec<String> {
    let clean: Vec<char> = code
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .map(|c| c.to_ascii_uppercase())
        .collect();
    clean.chunks(4).map(|c| c.iter().collect()).collect()
}

fn pairing_code_tiles(code: &str, t: &WhatsAppTheme) -> El {
    let tile_fill: Color = t.row_selected;
    let mut tiles = row()
        .key("pairing-code")
        .role("text")
        .label(format!("Pairing code {code}"))
        .gap(4.0)
        .center_y();
    for (g, group) in pairing_code_groups(code).iter().enumerate() {
        if g > 0 {
            tiles = tiles.child(el().w(10.0).h(2.0).radius(1.0).fill(t.text_secondary));
        }
        for ch in group.chars() {
            tiles = tiles.child(
                el().size(32.0, 44.0)
                    .radius(8.0)
                    .center()
                    .fill(tile_fill)
                    .border(1.0, t.separator)
                    .child(
                        text(ch.to_string())
                            .font(TextStyle::new(22.0, 600.0).mono())
                            .color(t.text),
                    ),
            );
        }
    }
    tiles
}
