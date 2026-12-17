//! System tray / macOS menu bar icon for keeping Shhh running in the background.

use rune::{AppHandle, Tray, TrayEvent, TrayIcon, TrayItem, TraySpec};

use crate::State;

const ICON_SIZE: u32 = 32;

/// Creates the menu bar / system tray icon wired to `handle`.
///
/// Must be called on the main thread (required by macOS `NSStatusBar`).
pub fn create(handle: AppHandle<State>, unread: u32) -> Option<Tray> {
    let icon = build_icon();
    let spec = TraySpec::new("app.shhh.desktop", "", icon)
        .tooltip(tooltip_for(unread))
        .menu(menu_items());
    let tray = Tray::new(spec, move |ev| match ev {
        TrayEvent::Activate { token } => match token {
            Some(tok) => handle.activate(tok),
            None => handle.open(),
        },
        TrayEvent::Menu(id) => match id.as_str() {
            "open" => handle.open(),
            "settings" => {
                handle.update(|s, _| s.open_settings());
                handle.open();
            }
            "quit" => handle.quit(),
            _ => {}
        },
        _ => {}
    })
    .ok()?;
    update_unread(&tray, unread);
    Some(tray)
}

/// Keeps the tray title and tooltip in sync with the unread count.
pub fn update_unread(tray: &Tray, unread: u32) {
    let title = if unread == 0 {
        String::new()
    } else if unread > 99 {
        "99+".to_owned()
    } else {
        unread.to_string()
    };
    tray.set_title(title);
    tray.set_tooltip(tooltip_for(unread));
}

fn tooltip_for(unread: u32) -> String {
    match unread {
        0 => "Shhh".to_owned(),
        1 => "Shhh — 1 unread".to_owned(),
        n => format!("Shhh — {n} unread"),
    }
}

fn menu_items() -> Vec<TrayItem> {
    vec![
        TrayItem::action("open", "Open Shhh"),
        TrayItem::action("settings", "Settings…"),
        TrayItem::Separator,
        TrayItem::action("quit", "Quit Shhh"),
    ]
}

/// Draws a crisp 32×32 monochrome template chat-bubble icon for the menu bar / tray.
fn build_icon() -> TrayIcon {
    let w = ICON_SIZE as usize;
    let h = ICON_SIZE as usize;
    let mut rgba = vec![0u8; w * h * 4];

    // Centered rounded speech bubble with a small bottom-left tail, rendered with smooth AA.
    let cx = 16.0_f32;
    let cy = 14.5_f32;
    let hx = 10.5_f32;
    let hy = 8.0_f32;
    let r = 5.5_f32;

    for y in 0..h {
        for x in 0..w {
            let px = x as f32 + 0.5;
            let py = y as f32 + 0.5;

            // Signed distance to rounded rectangle (main bubble).
            let dx = (px - cx).abs() - (hx - r);
            let dy = (py - cy).abs() - (hy - r);
            let outside = dx.max(0.0).hypot(dy.max(0.0));
            let inside = dx.max(dy).min(0.0);
            let d_rect = outside + inside - r;

            // Small triangular tail at bottom-left of the bubble.
            let d_tail = sd_triangle((px, py), (7.5, 19.0), (13.0, 21.5), (6.5, 25.5));

            // Hollow out three tiny horizontal dots inside the bubble so it reads cleanly at 16pt.
            let d_bubble = d_rect.min(d_tail);
            let d_dot = ((px - 11.5).hypot(py - cy) - 1.5)
                .min((px - 16.0).hypot(py - cy) - 1.5)
                .min((px - 20.5).hypot(py - cy) - 1.5);
            let d = d_bubble.max(-d_dot);

            let cov = (0.5 - d).clamp(0.0, 1.0);
            let alpha = (cov * 255.0).round() as u8;
            let i = (y * w + x) * 4;
            rgba[i] = 255;
            rgba[i + 1] = 255;
            rgba[i + 2] = 255;
            rgba[i + 3] = alpha;
        }
    }

    TrayIcon::rgba(ICON_SIZE, ICON_SIZE, rgba).template(true)
}

fn sd_triangle(p: (f32, f32), a: (f32, f32), b: (f32, f32), c: (f32, f32)) -> f32 {
    let e0 = (b.0 - a.0, b.1 - a.1);
    let e1 = (c.0 - b.0, c.1 - b.1);
    let e2 = (a.0 - c.0, a.1 - c.1);
    let v0 = (p.0 - a.0, p.1 - a.1);
    let v1 = (p.0 - b.0, p.1 - b.1);
    let v2 = (p.0 - c.0, p.1 - c.1);

    let proj = |v: (f32, f32), e: (f32, f32)| -> (f32, f32) {
        let denom = e.0 * e.0 + e.1 * e.1;
        let t = ((v.0 * e.0 + v.1 * e.1) / denom).clamp(0.0, 1.0);
        (v.0 - e.0 * t, v.1 - e.1 * t)
    };
    let pq0 = proj(v0, e0);
    let pq1 = proj(v1, e1);
    let pq2 = proj(v2, e2);

    let s = (e0.0 * e2.1 - e0.1 * e2.0).signum();
    let d0 = (pq0.0 * pq0.0 + pq0.1 * pq0.1, s * (v0.0 * e0.1 - v0.1 * e0.0));
    let d1 = (pq1.0 * pq1.0 + pq1.1 * pq1.1, s * (v1.0 * e1.1 - v1.1 * e1.0));
    let d2 = (pq2.0 * pq2.0 + pq2.1 * pq2.1, s * (v2.0 * e2.1 - v2.1 * e2.0));
    let dist_sq = d0.0.min(d1.0).min(d2.0);
    let side = d0.1.min(d1.1).min(d2.1);
    -dist_sq.sqrt() * side.signum()
}
