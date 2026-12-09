//! Monochrome black-and-white WhatsApp StatusNotifierItem tray icon with unread count badge.

use std::sync::mpsc::{self, Receiver};

use rune::{Tray, TrayEvent, TrayIcon, TrayItem, TraySpec};

use super::APP_ID;

const TITLE: &str = "WhatsApp";
const SHOW: &str = "show";
const HIDE: &str = "hide";
const QUIT: &str = "quit";

/// Antialiased 8-bit alpha masks rasterized from the official Simple Icons WhatsApp SVG.
const MASK_32: &[u8; 32 * 32] = include_bytes!("../../assets/tray-32.alpha");
const MASK_64: &[u8; 64 * 64] = include_bytes!("../../assets/tray-64.alpha");

/// Pixel sizes offered to the tray host.
const SIZES: [u32; 2] = [32, 64];

const WHITE: [u8; 3] = [0xff, 0xff, 0xff];
const BLACK: [u8; 3] = [0x00, 0x00, 0x00];

/// Compact 3×5 monochrome bitmap font (3 bits per row, MSB left) for sharp unread digits.
const GLYPH_W: usize = 3;
const GLYPH_H: usize = 5;

fn glyph_bits(ch: char) -> [u8; GLYPH_H] {
    match ch {
        '0' => [0b111, 0b101, 0b101, 0b101, 0b111],
        '1' => [0b010, 0b110, 0b010, 0b010, 0b111],
        '2' => [0b111, 0b001, 0b111, 0b100, 0b111],
        '3' => [0b111, 0b001, 0b111, 0b001, 0b111],
        '4' => [0b101, 0b101, 0b111, 0b001, 0b001],
        '5' => [0b111, 0b100, 0b111, 0b001, 0b111],
        '6' => [0b111, 0b100, 0b111, 0b101, 0b111],
        '7' => [0b111, 0b001, 0b010, 0b010, 0b010],
        '8' => [0b111, 0b101, 0b111, 0b101, 0b111],
        '9' => [0b111, 0b101, 0b111, 0b001, 0b111],
        '+' => [0b000, 0b010, 0b111, 0b010, 0b000],
        _ => [0; GLYPH_H],
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrayAction {
    ShowWindow,
    HideWindow,
    ToggleWindow,
    Quit,
}

fn badge_label(unread: u32) -> String {
    match unread {
        0 => String::new(),
        1..=99 => unread.to_string(),
        _ => "99+".to_owned(),
    }
}

/// Signed distance to a horizontal stadium (pill) centred at `(cx, cy)` with half-width `hw`
/// and radius `r` (`hw >= r`). Negative inside, positive outside.
fn sdf_pill(x: f32, y: f32, cx: f32, cy: f32, hw: f32, r: f32) -> f32 {
    let dx = ((x - cx).abs() - (hw - r)).max(0.0);
    let dy = y - cy;
    (dx * dx + dy * dy).sqrt() - r
}

/// Straight (not premultiplied) monochrome black-and-white RGBA, `size × size × 4` bytes.
fn rasterize(size: u32, unread: u32, connected: bool) -> Vec<u8> {
    let mask: &[u8] = match size {
        32 => MASK_32,
        64 => MASK_64,
        _ => unreachable!("unsupported tray icon size: {size}"),
    };
    let scale = (size / 32) as usize;
    let logo_alpha_mul: f32 = if connected { 1.0 } else { 0.55 };

    let mut out = vec![0u8; (size * size * 4) as usize];
    for (i, &alpha) in mask.iter().enumerate() {
        let a = ((f32::from(alpha) * logo_alpha_mul).round() as u32).min(255) as u8;
        if a > 0 {
            let p = i * 4;
            out[p..p + 3].copy_from_slice(&WHITE);
            out[p + 3] = a;
        }
    }

    if unread == 0 {
        return out;
    }

    let label = badge_label(unread);
    let chars: Vec<char> = label.chars().collect();
    let count = chars.len();

    // Scale glyph pixels cleanly for 32px (1x or 2x) and 64px (2x or 4x).
    let glyph_px = if count <= 2 { 2 * scale } else { scale };
    let gap_px = scale.max(1);
    let text_w = count * GLYPH_W * glyph_px + count.saturating_sub(1) * gap_px;
    let text_h = GLYPH_H * glyph_px;

    let pad_x = (3 * scale) as f32;
    let pad_y = (3 * scale) as f32;
    let r = (text_h as f32 * 0.5 + pad_y).max(7.5 * scale as f32);
    let hw = (text_w as f32 * 0.5 + pad_x).max(r);
    let border = 1.6 * scale as f32;

    // Anchor pill in the top-right corner with 1px breathing room.
    let cx = size as f32 - hw - border - 0.5 * scale as f32;
    let cy = r + border + 0.5 * scale as f32;

    // Draw crisp black border + solid white fill over the top-right of the logo.
    for py in 0..size {
        for px in 0..size {
            let d = sdf_pill(px as f32 + 0.5, py as f32 + 0.5, cx, cy, hw, r);
            let p = ((py * size + px) * 4) as usize;
            if d <= 0.0 {
                // Solid white badge interior (anti-aliased against black border).
                let t = (-d).clamp(0.0, 1.0);
                let v = (t * 255.0).round() as u8;
                out[p..p + 3].copy_from_slice(&[v, v, v]);
                out[p + 3] = 255;
            } else if d <= border {
                // Solid black halo separating the white badge from the white WhatsApp logo.
                let cov = (border - d).clamp(0.0, 1.0);
                let a = (cov * 255.0).round() as u8;
                if a == 255 {
                    out[p..p + 3].copy_from_slice(&BLACK);
                    out[p + 3] = 255;
                } else {
                    // Blend black border over existing white logo pixel.
                    let inv = 1.0 - cov;
                    let dst_a = f32::from(out[p + 3]) / 255.0;
                    let out_a = cov + dst_a * inv;
                    if out_a > 0.0 {
                        let c = ((f32::from(out[p]) * dst_a * inv) / out_a).round() as u8;
                        out[p..p + 3].copy_from_slice(&[c, c, c]);
                        out[p + 3] = (out_a * 255.0).round().min(255.0) as u8;
                    }
                }
            }
        }
    }

    // Stamp crisp black digits centred inside the white badge.
    let origin_x = (cx - text_w as f32 * 0.5).round() as isize;
    let origin_y = (cy - text_h as f32 * 0.5).round() as isize;
    for (ci, ch) in chars.iter().enumerate() {
        let bits = glyph_bits(*ch);
        let gx = origin_x + (ci * (GLYPH_W * glyph_px + gap_px)) as isize;
        for (row, &mask_row) in bits.iter().enumerate() {
            for col in 0..GLYPH_W {
                if (mask_row >> (GLYPH_W - 1 - col)) & 1 == 0 {
                    continue;
                }
                for dy in 0..glyph_px {
                    for dx in 0..glyph_px {
                        let x = gx + (col * glyph_px + dx) as isize;
                        let y = origin_y + (row * glyph_px + dy) as isize;
                        if x >= 0 && y >= 0 && (x as u32) < size && (y as u32) < size {
                            let p = ((y as u32 * size + x as u32) * 4) as usize;
                            out[p..p + 3].copy_from_slice(&BLACK);
                            out[p + 3] = 255;
                        }
                    }
                }
            }
        }
    }

    out
}

fn icon(unread: u32, connected: bool) -> TrayIcon {
    let [small, large] = SIZES;
    TrayIcon::rgba(small, small, rasterize(small, unread, connected)).with_rgba(
        large,
        large,
        rasterize(large, unread, connected),
    )
}

fn tooltip(unread: u32, connected: bool) -> String {
    let status = match (connected, unread) {
        (false, _) => "Disconnected".to_owned(),
        (true, 0) => "Connected".to_owned(),
        (true, 1) => "1 unread message".to_owned(),
        (true, n) => format!("{n} unread messages"),
    };
    format!("{TITLE}: {status}")
}

fn menu(unread: u32, connected: bool, window_visible: bool) -> Vec<TrayItem> {
    let toggle = if window_visible {
        TrayItem::action(HIDE, "Hide window")
    } else {
        TrayItem::action(SHOW, "Show window")
    };
    vec![
        TrayItem::action("status", tooltip(unread, connected)).enabled(false),
        TrayItem::Separator,
        toggle,
        TrayItem::action(QUIT, "Quit"),
    ]
}

pub fn build_tray_spec(unread: u32, connected: bool, window_visible: bool) -> TraySpec {
    // No `icon_name`: hosts would prefer it over the pixels and hide the unread badge.
    TraySpec::new(APP_ID, TITLE, icon(unread, connected))
        .tooltip(tooltip(unread, connected))
        .menu(menu(unread, connected, window_visible))
}

/// Refreshes a live tray after the unread count, connection or window visibility changed.
pub fn update_tray(tray: &Tray, unread: u32, connected: bool, window_visible: bool) {
    // The generated bitmaps always match their size, so this cannot fail on validation.
    let _ = tray.set_icon(icon(unread, connected));
    tray.set_tooltip(tooltip(unread, connected));
    tray.set_menu(menu(unread, connected, window_visible));
}

fn action_for(event: &TrayEvent) -> Option<TrayAction> {
    match event {
        TrayEvent::Activate { .. } => Some(TrayAction::ToggleWindow),
        TrayEvent::Menu(id) => match id.as_str() {
            SHOW => Some(TrayAction::ShowWindow),
            HIDE => Some(TrayAction::HideWindow),
            QUIT => Some(TrayAction::Quit),
            _ => None,
        },
        _ => None,
    }
}

/// `None` without a session bus. A bus with no tray host still succeeds: check
/// `Tray::host_shown` before hiding the only window. Drop the `Tray` to remove the icon.
pub fn spawn_tray(
    unread: u32,
    connected: bool,
    wake: Option<rune::Waker>,
) -> Option<(Tray, Receiver<TrayAction>)> {
    let (tx, rx) = mpsc::channel();
    let tray = Tray::new(build_tray_spec(unread, connected, true), move |event| {
        if let Some(action) = action_for(&event)
            && tx.send(action).is_ok()
            && let Some(wake) = &wake
        {
            wake();
        }
    })
    .ok()?;
    Some((tray, rx))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pixel(rgba: &[u8], size: u32, x: u32, y: u32) -> &[u8] {
        let at = ((y * size + x) * 4) as usize;
        &rgba[at..at + 4]
    }

    #[test]
    fn icon_is_strictly_monochrome_and_reflects_unread_counts() {
        for size in SIZES {
            let plain = rasterize(size, 0, true);
            let one = rasterize(size, 1, true);
            let twelve = rasterize(size, 12, true);
            let offline = rasterize(size, 0, false);

            assert_eq!(plain.len(), (size * size * 4) as usize);
            assert_eq!(one.len(), plain.len());
            assert_ne!(plain, one);
            assert_ne!(one, twelve);
            assert_ne!(plain, offline);
            // Corner stays transparent.
            assert_eq!(pixel(&plain, size, 0, 0)[3], 0);
            // Every pixel across all variants is strictly monochrome (R == G == B).
            for img in [&plain, &one, &twelve, &offline] {
                for px in img.as_chunks::<4>().0 {
                    assert_eq!(px[0], px[1]);
                    assert_eq!(px[1], px[2]);
                }
            }
            // Unread badge contains both crisp white fill and crisp black ink.
            assert!(
                one.as_chunks::<4>()
                    .0
                    .contains(&[0xff, 0xff, 0xff, 0xff])
            );
            assert!(
                one.as_chunks::<4>()
                    .0
                    .contains(&[0x00, 0x00, 0x00, 0xff])
            );
        }
    }

    #[test]
    fn spec_reflects_state() {
        // `TraySpec`'s fields are private; `Debug` is the only way to read them back.
        let visible = format!("{:?}", build_tray_spec(2, true, true));
        assert!(visible.contains("2 unread messages"));
        assert!(visible.contains("Hide window") && !visible.contains("Show window"));
        let hidden = format!("{:?}", build_tray_spec(0, false, false));
        assert!(hidden.contains("Disconnected") && hidden.contains("Show window"));
    }

    #[test]
    fn events_become_actions() {
        let activate = TrayEvent::Activate { token: None };
        assert_eq!(action_for(&activate), Some(TrayAction::ToggleWindow));
        let pick = |id: &str| action_for(&TrayEvent::Menu(id.into()));
        assert_eq!(pick(SHOW), Some(TrayAction::ShowWindow));
        assert_eq!(pick(HIDE), Some(TrayAction::HideWindow));
        assert_eq!(pick(QUIT), Some(TrayAction::Quit));
        assert_eq!(pick("status"), None);
    }
}
