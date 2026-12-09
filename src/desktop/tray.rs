//! StatusNotifierItem tray with a rasterized icon: no image files needed at runtime.

use std::sync::mpsc::{self, Receiver};

use rune::{Tray, TrayEvent, TrayIcon, TrayItem, TraySpec};

use super::APP_ID;

const TITLE: &str = "WhatsApp";
const SHOW: &str = "show";
const HIDE: &str = "hide";
const QUIT: &str = "quit";

const EMERALD: [u8; 3] = [0x00, 0xa8, 0x84];
const OFFLINE: [u8; 3] = [0x8a, 0x96, 0x9c];
const WHITE: [u8; 3] = [0xff, 0xff, 0xff];
const RED: [u8; 3] = [0xf1, 0x3b, 0x4f];

/// Pixel sizes offered to the tray host.
const SIZES: [u32; 2] = [32, 64];
/// Samples per pixel side, for anti-aliasing.
const SAMPLES: u32 = 4;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrayAction {
    ShowWindow,
    HideWindow,
    ToggleWindow,
    Quit,
}

fn in_circle(x: f32, y: f32, cx: f32, cy: f32, r: f32) -> bool {
    (x - cx).powi(2) + (y - cy).powi(2) <= r * r
}

fn in_triangle(p: (f32, f32), a: (f32, f32), b: (f32, f32), c: (f32, f32)) -> bool {
    let side = |a: (f32, f32), b: (f32, f32)| (b.0 - a.0) * (p.1 - a.1) - (b.1 - a.1) * (p.0 - a.0);
    let (x, y, z) = (side(a, b), side(b, c), side(c, a));
    (x >= 0.0 && y >= 0.0 && z >= 0.0) || (x <= 0.0 && y <= 0.0 && z <= 0.0)
}

/// Colour at a point of the unit square, or `None` where transparent.
fn sample(x: f32, y: f32, body: [u8; 3], unread: bool) -> Option<[u8; 3]> {
    if unread {
        if in_circle(x, y, 0.77, 0.23, 0.21) {
            return Some(RED);
        }
        // A clear ring keeps the dot crisp against the bubble.
        if in_circle(x, y, 0.77, 0.23, 0.28) {
            return None;
        }
    }
    let bubble = in_circle(x, y, 0.52, 0.48, 0.44)
        || in_triangle((x, y), (0.04, 0.96), (0.13, 0.64), (0.36, 0.87));
    if !bubble {
        return None;
    }
    let dot = [0.31, 0.52, 0.73]
        .iter()
        .any(|&cx| in_circle(x, y, cx, 0.50, 0.075));
    Some(if dot { WHITE } else { body })
}

/// Straight (not premultiplied) RGBA, `size × size × 4` bytes.
fn rasterize(size: u32, unread: bool, connected: bool) -> Vec<u8> {
    let body = if connected { EMERALD } else { OFFLINE };
    let step = 1.0 / (size * SAMPLES) as f32;
    let mut out = Vec::with_capacity((size * size * 4) as usize);
    for py in 0..size {
        for px in 0..size {
            let mut sum = [0u32; 3];
            let mut hits = 0u32;
            for sy in 0..SAMPLES {
                for sx in 0..SAMPLES {
                    let x = ((px * SAMPLES + sx) as f32 + 0.5) * step;
                    let y = ((py * SAMPLES + sy) as f32 + 0.5) * step;
                    if let Some(rgb) = sample(x, y, body, unread) {
                        for (total, channel) in sum.iter_mut().zip(rgb) {
                            *total += u32::from(channel);
                        }
                        hits += 1;
                    }
                }
            }
            for total in sum {
                out.push(total.checked_div(hits).unwrap_or(0) as u8);
            }
            out.push((hits * 255 / (SAMPLES * SAMPLES)) as u8);
        }
    }
    out
}

fn icon(unread: u32, connected: bool) -> TrayIcon {
    let [small, large] = SIZES;
    TrayIcon::rgba(small, small, rasterize(small, unread > 0, connected)).with_rgba(
        large,
        large,
        rasterize(large, unread > 0, connected),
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
    // No `icon_name`: hosts would prefer it over the pixels and hide the unread dot.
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
    fn icon_has_valid_dimensions_and_the_unread_dot_changes_pixels() {
        for size in SIZES {
            let plain = rasterize(size, false, true);
            let unread = rasterize(size, true, true);
            assert_eq!(plain.len(), (size * size * 4) as usize);
            assert_eq!(unread.len(), plain.len());
            assert_ne!(plain, unread);
            assert_ne!(plain, rasterize(size, false, false));
            assert_eq!(pixel(&plain, size, 0, 0)[3], 0);
            let (x, y) = (size * 77 / 100, size * 23 / 100);
            assert_eq!(pixel(&unread, size, x, y), [0xf1, 0x3b, 0x4f, 0xff]);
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
