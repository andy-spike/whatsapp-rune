//! Device linking QR / pairing-code screen (owned by Wave 1C).
//!
//! The QR matrix is drawn natively: each row's contiguous dark modules become one rect, so a
//! typical WhatsApp code (~50×50 modules) costs a few hundred instances instead of thousands.

use rune::tok::type_;
use rune::{Color, Cx, El, TextEdit, TextStyle, col, el, icon, oklch, row, text};
use rune_kit::{Button, ButtonVariant, Spinner, TextInput, glyphs};

use crate::bridge::UiCommand;
use crate::domain::{AuthPrompt, ConnectionState};
use crate::theme::WhatsAppTheme;
use crate::ui::state::AppUiState;

/// Light modules around the code, as the QR spec asks.
const QUIET_ZONE: usize = 4;
/// Target edge of the QR card's drawing area, in points.
const QR_TARGET: f32 = 264.0;

/// One horizontal run of dark modules: `(row, first column, length)`.
pub type QrRun = (usize, usize, usize);

/// Encodes `data` and returns the module width and the dark runs, row by row.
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
    let content = if s.pairing_phone_mode {
        phone_mode(s, t)
    } else {
        qr_mode(s, t)
    };

    let card = row()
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
        .child(content);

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
        .child(
            row()
                .gap(6.0)
                .center_y()
                .child(icon(&glyphs::LOCK, 12.0).color(t.text_secondary))
                .child(
                    text("Your personal messages are end-to-end encrypted")
                        .font(type_::LABEL)
                        .color(t.text_secondary),
                ),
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
                .child(text("W").font(TextStyle::new(15.0, 800.0)).color(t.on_accent)),
        )
        .child(
            text("WhatsApp")
                .font(TextStyle::new(17.0, 700.0).tracking(-0.2))
                .color(t.text),
        )
}

fn instructions(s: &AppUiState, t: &WhatsAppTheme) -> El {
    let steps: [&str; 4] = if s.pairing_phone_mode {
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
                                .font(TextStyle::new(12.0, 600.0))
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
                .font(TextStyle::new(24.0, 600.0).tracking(-0.3).lh(30.0))
                .color(t.text)
                .wrap(),
        )
        .child(
            text("Settings → Linked Devices → Link a Device")
                .font(type_::BODY)
                .color(t.text_secondary)
                .wrap(),
        )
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

// ---------------------------------------------------------------------------------------------
// QR mode

fn qr_mode(s: &AppUiState, t: &WhatsAppTheme) -> El {
    let panel = match &s.auth {
        AuthPrompt::QrCode { data, .. } => match qr_runs(data) {
            Some((width, runs)) => qr_card(width, &runs),
            None => error_panel("Couldn't draw the QR code.", t),
        },
        AuthPrompt::Error(message) => error_panel(message, t),
        AuthPrompt::None | AuthPrompt::PairingCode { .. } => waiting_panel(&s.connection, t),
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
                s.pairing_phone_mode = true;
                s.phone_input.focused = true;
            },
        ))
}

fn qr_card(width: usize, runs: &[QrRun]) -> El {
    let modules = width + QUIET_ZONE * 2;
    let module = (QR_TARGET / modules as f32).floor().max(2.0);
    let side = module * modules as f32;
    // Always black on white, whatever the theme: phone cameras need the contrast.
    let ink = oklch(0.17, 0.0, 0.0);
    let mut canvas = el()
        .key("qr-code")
        .role("image")
        .label("QR code for linking this device")
        .size(side, side)
        .radius(12.0)
        .fill(oklch(1.0, 0.0, 0.0));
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
    canvas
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
        .child(text(label).font(type_::BODY).color(t.text_secondary))
        .child(
            el().key("qr-retry").pt(4.0).child(
                Button::new("Retry")
                    .variant(ButtonVariant::Outline)
                    .on_press(|s: &mut AppUiState| s.dispatch(UiCommand::Connect))
                    .build(&t.kit),
            ),
        )
}

fn error_panel(message: &str, t: &WhatsAppTheme) -> El {
    square_panel("qr-error", t)
        .child(icon(&glyphs::WARNING, 26.0).color(t.danger))
        .child(
            text("Couldn't link this device")
                .font(type_::TITLE)
                .color(t.text),
        )
        .child(
            text(message.to_owned())
                .font(type_::BODY)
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
                        s.auth = AuthPrompt::None;
                        s.dispatch(UiCommand::Connect);
                    })
                    .build(&t.kit),
            ),
        )
}

// ---------------------------------------------------------------------------------------------
// Phone-number pairing mode

/// Digits only: what `RequestPairingCode` expects.
pub fn normalize_phone(input: &str) -> String {
    input.chars().filter(char::is_ascii_digit).collect()
}

fn submit_phone(s: &mut AppUiState) {
    let phone = normalize_phone(&s.phone_input.text);
    if phone.len() < 7 {
        return;
    }
    s.auth = AuthPrompt::None;
    s.dispatch(UiCommand::RequestPairingCode { phone });
}

fn back_to_qr(s: &mut AppUiState) {
    s.pairing_phone_mode = false;
    s.phone_input = TextEdit::default();
    if matches!(s.auth, AuthPrompt::PairingCode { .. }) {
        s.auth = AuthPrompt::None;
    }
    s.dispatch(UiCommand::CancelPairingCode);
}

fn phone_mode(s: &AppUiState, t: &WhatsAppTheme) -> El {
    let k = &t.kit;
    let mut panel = col().key("phone-mode").w(QR_TARGET + 40.0).gap(14.0);

    match &s.auth {
        AuthPrompt::PairingCode { code } => {
            panel = panel
                .child(
                    text("Enter this code on your phone")
                        .font(TextStyle::new(16.0, 600.0))
                        .color(t.text),
                )
                .child(pairing_code_tiles(code, t))
                .child(
                    text(format!("Linking +{}", normalize_phone(&s.phone_input.text)))
                        .font(type_::BODY)
                        .color(t.text_secondary),
                );
        }
        other => {
            let digits = normalize_phone(&s.phone_input.text);
            let input = TextInput::new(&s.phone_input)
                .placeholder("Country code + number (e.g. 15551234567)")
                .label("Phone number")
                .leading(text("+").font(TextStyle::new(15.0, 500.0)).color(t.text_secondary))
                .large()
                .width(None)
                .invalid(matches!(other, AuthPrompt::Error(_)))
                .on_edit(|s: &mut AppUiState| &mut s.phone_input)
                .on_submit(|s: &mut AppUiState, _tx| submit_phone(s))
                .build(k);
            panel = panel
                .child(
                    text("Enter your phone number")
                        .font(TextStyle::new(16.0, 600.0))
                        .color(t.text),
                )
                .child(
                    text("We'll show a code to type into WhatsApp on your phone.")
                        .font(type_::BODY)
                        .color(t.text_secondary)
                        .wrap(),
                )
                .child(el().key("phone-input").w_full().child(input));
            if let AuthPrompt::Error(message) = other {
                panel = panel.child(error_banner(message, t));
            }
            panel = panel.child(
                el().key("phone-submit").w_full().child(
                    Button::new("Get code")
                        .variant(ButtonVariant::Submit)
                        .on_press(submit_phone)
                        .build(k)
                        .w_full()
                        .opacity(if digits.len() >= 7 { 1.0 } else { 0.55 }),
                ),
            );
        }
    }

    col()
        .gap(14.0)
        .items_center()
        .child(panel)
        .child(mode_toggle("Use QR code instead", "use-qr", t, back_to_qr))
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
                .font(type_::BODY)
                .color(t.text)
                .wrap()
                .grow(1.0)
                .shrink()
                .min_w(0.0),
        )
}

/// The pairing code as tiles: "ABCD-EFGH" → `ABCD` · `EFGH`, one monospace tile per char.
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
        .gap(6.0)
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

#[cfg(test)]
mod tests {
    use super::*;
    use rune::{Env, Runtime};

    fn view(s: &AppUiState, cx: &mut Cx<AppUiState>) -> El {
        let t = WhatsAppTheme::new(cx.system_dark());
        linking_view(s, &t, cx)
    }

    fn runtime(s: AppUiState) -> Runtime<AppUiState> {
        let mut rt = Runtime::new(s, view, (1000.0, 720.0), Env::new(true, 2.0));
        rt.frame(0.0);
        rt
    }

    const QR_DATA: &str = "2@abcdefghijklmnopqrstuvwxyz0123456789ABCDEFG,someBase64PublicKey=,anotherKey=,adv=";

    #[test]
    fn qr_runs_merge_contiguous_modules() {
        let (width, runs) = qr_runs(QR_DATA).expect("encodes");
        assert!(width >= 21 && (width - 17) % 4 == 0, "valid QR width {width}");
        let code = qrcode::QrCode::new(QR_DATA.as_bytes()).unwrap();
        let dark = code
            .to_colors()
            .iter()
            .filter(|c| **c == qrcode::Color::Dark)
            .count();
        assert_eq!(runs.iter().map(|r| r.2).sum::<usize>(), dark);
        assert!(runs.len() < dark, "runs are merged");
        // Top-left finder pattern: a 7-module dark run on row 0.
        assert_eq!(runs[0], (0, 0, 7));
    }

    #[test]
    fn renders_qr_matrix_from_auth_prompt() {
        let s = AppUiState {
            connection: ConnectionState::Linking,
            auth: AuthPrompt::QrCode {
                data: QR_DATA.into(),
                expires_at: None,
            },
            ..AppUiState::default()
        };
        let rt = runtime(s);
        assert!(rt.find("qr-code").is_some());
        assert!(rt.find("qr-waiting").is_none());
    }

    #[test]
    fn waiting_state_offers_retry() {
        let mut rt = runtime(AppUiState::default());
        assert!(rt.find("qr-waiting").is_some());
        rt.click("qr-retry");
        assert_eq!(rt.state.dispatched_commands, vec![UiCommand::Connect]);
    }

    #[test]
    fn error_state_offers_try_again() {
        let s = AppUiState {
            auth: AuthPrompt::Error("Linking timed out".into()),
            ..AppUiState::default()
        };
        let mut rt = runtime(s);
        assert!(rt.find("qr-error").is_some());
        rt.click("auth-try-again");
        assert_eq!(rt.state.auth, AuthPrompt::None);
        assert_eq!(rt.state.dispatched_commands, vec![UiCommand::Connect]);
    }

    #[test]
    fn phone_mode_requests_and_shows_pairing_code() {
        let mut rt = runtime(AppUiState::default());
        rt.click("use-phone");
        assert!(rt.state.pairing_phone_mode);
        assert!(rt.find("phone-input").is_some());

        rt.paste("+1 (555) 123-4567");
        rt.frame(1.0 / 60.0);
        assert_eq!(rt.state.phone_input.text, "+1 (555) 123-4567");
        rt.click("phone-submit");
        assert_eq!(
            rt.state.dispatched_commands,
            vec![UiCommand::RequestPairingCode {
                phone: "15551234567".into()
            }]
        );

        rt.state.auth = AuthPrompt::PairingCode {
            code: "ABCD-EFGH".into(),
        };
        rt.invalidate();
        rt.frame(1.0 / 60.0);
        assert!(rt.find("pairing-code").is_some());

        rt.click("use-qr");
        assert!(!rt.state.pairing_phone_mode);
        assert_eq!(rt.state.auth, AuthPrompt::None);
        assert_eq!(
            rt.state.dispatched_commands.last(),
            Some(&UiCommand::CancelPairingCode)
        );
    }

    #[test]
    fn short_numbers_are_not_submitted() {
        let mut s = AppUiState {
            pairing_phone_mode: true,
            ..AppUiState::default()
        };
        s.phone_input = TextEdit::new("123");
        let mut rt = runtime(s);
        rt.click("phone-submit");
        assert!(rt.state.dispatched_commands.is_empty());
    }

    #[test]
    fn pairing_code_groups_by_four() {
        assert_eq!(pairing_code_groups("abcd-efgh"), ["ABCD", "EFGH"]);
        assert_eq!(pairing_code_groups("ABCDEFGH"), ["ABCD", "EFGH"]);
    }
}
