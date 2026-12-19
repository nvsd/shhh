//! Adding or signing back in to an account, inside the island: each step the backend asks for
//! (a browser page, a QR code, an emoji to tap, an API key) shows above the Shhh drawer, and
//! the composer answers a step that wants text.

use rune::tok::TextStyle;
use rune::{Color, Cursor, El, Tx, col, el, row, spacer, text};
use shhh_core::LoginStep;

use super::{Notch, ROW};

/// The step an active sign-in is on.
#[derive(Clone, Debug, PartialEq)]
pub enum Step {
    /// Asked for; the backend hasn't answered yet.
    Starting,
    /// Finishing in the browser Shhh opened.
    Browser,
    /// Finishing in a sign-in page (your browser's session, or Shhh's own window).
    Web,
    Qr { data: String, hint: String },
    /// The code was scanned; confirm on the phone.
    Confirming { name: String },
    Emoji { emoji: String },
    /// The composer takes this answer, masked.
    Secret { label: String, hint: String },
}

#[derive(Clone, Debug, PartialEq)]
pub enum SignIn {
    Idle,
    Active { who: &'static str, step: Step },
}

/// What a sign-in step asks the caller to do.
#[derive(Clone, Debug, PartialEq)]
pub enum Effect {
    OpenUrl(String),
    /// A line for the Shhh drawer.
    Note(String),
}

/// The one transition function: a sign-in starts, takes the backend's next step, or is
/// cancelled. Effects are returned for the caller to run.
pub fn advance(state: &mut SignIn, event: Event) -> Vec<Effect> {
    let mut fx = Vec::new();
    let next = match (std::mem::replace(state, SignIn::Idle), event) {
        (_, Event::Start { who }) => SignIn::Active { who, step: Step::Starting },
        (SignIn::Active { .. }, Event::Cancel) => {
            fx.push(Effect::Note("Sign-in cancelled.".into()));
            SignIn::Idle
        }
        (SignIn::Active { who, .. }, Event::Step(step)) => match step {
            LoginStep::OpenBrowser { url } => {
                fx.push(Effect::OpenUrl(url));
                SignIn::Active { who, step: Step::Browser }
            }
            LoginStep::WebSignIn { .. } => SignIn::Active { who, step: Step::Web },
            LoginStep::ShowQr { data, hint } => SignIn::Active { who, step: Step::Qr { data, hint } },
            LoginStep::Confirming { who: name } => SignIn::Active { who, step: Step::Confirming { name } },
            LoginStep::ConfirmEmoji { emoji } => SignIn::Active { who, step: Step::Emoji { emoji } },
            LoginStep::AskSecret { label, hint, url } => {
                if let Some(url) = url {
                    fx.push(Effect::OpenUrl(url));
                }
                SignIn::Active { who, step: Step::Secret { label, hint } }
            }
            LoginStep::Done(account) => {
                let name = if account.label.is_empty() { who.to_owned() } else { account.label };
                fx.push(Effect::Note(format!("{name} is connected.")));
                SignIn::Idle
            }
            LoginStep::Failed { reason } => {
                fx.push(Effect::Note(crate::plain::plain(Some(who), &reason, crate::plain::Context::SignIn)));
                SignIn::Idle
            }
        },
        (same, _) => same,
    };
    *state = next;
    fx
}

#[derive(Clone, Debug)]
pub enum Event {
    Start { who: &'static str },
    Step(LoginStep),
    Cancel,
}

impl SignIn {
    /// The secret the composer is asking for, if any.
    pub fn secret_label(&self) -> Option<&str> {
        match self {
            SignIn::Active { step: Step::Secret { label, .. }, .. } => Some(label),
            _ => None,
        }
    }

    /// The sign-in card's height in the island.
    pub fn height(&self) -> f32 {
        match self {
            SignIn::Idle => 0.0,
            SignIn::Active { step: Step::Qr { data, .. }, .. } => {
                let modules = qrcode::QrCode::new(data.as_bytes()).map_or(0, |c| c.width());
                // Padding, the title and hint, the gap, then the code in its quiet zone.
                20.0 + 36.0 + 10.0 + (modules as f32 + 4.0) * MODULE
            }
            SignIn::Active { .. } => ROW + 18.0,
        }
    }
}

// ── View ────────────────────────────────────────────────────────────────────────────────────

const TITLE: TextStyle = TextStyle::new(13.0, 600.0).lh(18.0);
const BODY: TextStyle = TextStyle::new(13.0, 400.0).lh(18.0);
const EMOJI: TextStyle = TextStyle::new(28.0, 400.0).lh(34.0);

/// One QR module, in points.
const MODULE: f32 = 4.0;

pub fn card(s: &Notch, ink: Color, ink2: Color, well: Color) -> El {
    let SignIn::Active { who, step } = &s.sign_in else { return el().key("sign-in") };
    let (title, body, extra) = match step {
        Step::Starting => (format!("Connecting {who}…"), String::new(), None),
        Step::Browser => (format!("Finish signing in to {who} in your browser"), "It connects on its own when you're done.".into(), None),
        Step::Web => (format!("Signing in to {who}"), "Finish in the page that opened. It connects on its own when you're done.".into(), None),
        Step::Qr { data, hint } => (format!("Scan to connect {who}"), hint.clone(), Some(qr(data, ink))),
        Step::Confirming { name } => (format!("Scanned by {name}"), "Confirm on your phone.".into(), None),
        Step::Emoji { emoji } => (
            format!("Connect {who}"),
            "On your phone, tap this one.".into(),
            Some(text(emoji.clone()).font(EMOJI).color(ink)),
        ),
        Step::Secret { label, hint } => (label.clone(), format!("{hint} Type it above and press Return."), None),
    };
    let cancel = el()
        .key("sign-in-cancel")
        .role("button")
        .label("Cancel sign-in")
        .px(10.0)
        .py(4.0)
        .radius(10.0)
        .cursor(Cursor::Pointer)
        .child(text("Cancel").font(BODY).color(ink2))
        .on_press(|s: &mut Notch, tx: &mut Tx| s.cancel_sign_in(tx));
    let head = row()
        .w_full()
        .gap(8.0)
        .center_y()
        .child(
            col()
                .grow(1.0)
                .shrink()
                .child(text(title).font(TITLE).color(ink).truncate())
                .child(text(body).font(BODY).color(ink2).wrap().shrink()),
        )
        .child(cancel);
    let mut card = col().key("sign-in").w_full().px(10.0).py(10.0).gap(10.0).radius(14.0).fill(well).child(head);
    if let Some(extra) = extra {
        card = card.child(row().w_full().child(spacer()).child(extra).child(spacer()));
    }
    card
}

/// The code as rows of dark runs on a light square, so it scans like a printed one.
fn qr(data: &str, light: Color) -> El {
    let Ok(code) = qrcode::QrCode::new(data.as_bytes()) else {
        return text(data.to_owned()).font(BODY).color(light);
    };
    let width = code.width();
    let colors = code.to_colors();
    let mut grid = col().key("qr").role("img").label("Sign-in QR code").px(2.0 * MODULE).py(2.0 * MODULE).fill(light);
    for y in 0..width {
        let mut line = row().h(MODULE);
        let mut x = 0;
        while x < width {
            let dark = colors[y * width + x] == qrcode::Color::Dark;
            let start = x;
            while x < width && (colors[y * width + x] == qrcode::Color::Dark) == dark {
                x += 1;
            }
            let run = el().w((x - start) as f32 * MODULE).h(MODULE);
            line = line.child(if dark { run.fill(Color::BLACK) } else { run });
        }
        grid = grid.child(line);
    }
    grid
}
