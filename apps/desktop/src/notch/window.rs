//! The island's place on the screen: the overlay it draws in, the shortcut that opens it from any
//! app, whose the keyboard is, and headless renders on a fake Mac screen.

use std::sync::OnceLock;
use std::time::Duration;

use rune::{
    Align, App, AppSpec, DisplayTarget, KeyPolicy, OverlayHandle, OverlayInput, OverlayLevel, OverlayOptions,
    OverlayPlacement, OverlaySpec, RunOptions, ScreenEdge, Tx, WindowSpec, el,
};

use super::{Event, FALLBACK_NOTCH, Notch, OPEN, SIZE, STAGE, Source, poll, view};

/// The overlay, for what reaches it from outside its own events.
static HANDLE: OnceLock<OverlayHandle<Notch>> = OnceLock::new();
/// How long folding takes to draw, in seconds, before the keyboard goes back.
const FOLD: f64 = 0.3;

/// Rune's own headless flags: with one of these, Shhh renders instead of opening.
pub const HEADLESS: [&str; 12] = [
    "--snap", "--tree", "--trace", "--script", "--frames", "--strip", "--video", "--duration",
    "--until-idle", "--first-pixels", "--list-scenes", "--list-windows",
];

/// The island as an ordinary window on a fake Mac screen: what headless renders use.
pub fn app_spec() -> AppSpec<Notch> {
    AppSpec {
        poll: Some(poll),
        scenes: &[
            ("rest", |s| *s = Notch::scene("rest")),
            ("peek", |s| *s = Notch::scene("peek")),
            ("arrival", |s| *s = Notch::scene("arrival")),
            ("open", |s| *s = Notch::scene("open")),
            ("reply", |s| *s = Notch::scene("reply")),
            ("thread", |s| *s = Notch::scene("thread")),
            ("agent", |s| *s = Notch::scene("agent")),
            ("agent-full", |s| *s = Notch::scene("agent-full")),
            ("choice", |s| *s = Notch::scene("choice")),
            ("project", |s| *s = Notch::scene("project")),
            ("project-full", |s| *s = Notch::scene("project-full")),
            ("project-local", |s| *s = Notch::scene("project-local")),
            ("project-thread", |s| *s = Notch::scene("project-thread")),
            ("project-thread-full", |s| *s = Notch::scene("project-thread-full")),
            ("ask", |s| *s = Notch::scene("ask")),
            ("alert", |s| *s = Notch::scene("alert")),
            ("shhh", |s| *s = Notch::scene("shhh")),
            ("clear", |s| *s = Notch::scene("clear")),
            ("keys", |s| *s = Notch::scene("keys")),
            ("later", |s| *s = Notch::scene("later")),
            ("sent", |s| *s = Notch::scene("sent")),
            ("slash", |s| *s = Notch::scene("slash")),
            ("at", |s| *s = Notch::scene("at")),
            ("at-search", |s| *s = Notch::scene("at-search")),
            ("at-server", |s| *s = Notch::scene("at-server")),
            ("sign-in", |s| *s = Notch::scene("sign-in")),
            ("secret", |s| *s = Notch::scene("secret")),
            ("listening", |s| *s = Notch::scene("listening")),
            ("talking", |s| *s = Notch::scene("talking")),
            ("on-call", |s| *s = Notch::scene("on-call")),
            ("problem", |s| *s = Notch::scene("problem")),
        ],
        ..AppSpec::new("Shhh", STAGE, Notch::staged, view)
    }
}

/// The notched display and the size of its camera housing, if there is one.
fn find_notch(displays: &[rune::Display]) -> Option<(DisplayTarget, (f32, f32))> {
    displays.iter().find_map(|d| {
        let top = d.safe_area()[0];
        let left = d.auxiliary_top_left_area()?;
        let right = d.auxiliary_top_right_area()?;
        let width = right[0] - (left[0] + left[2]);
        (top > 0.0 && width > 0.0).then(|| {
            let target = d.id.clone().map_or(DisplayTarget::Primary, DisplayTarget::Id);
            (target, (width as f32, top))
        })
    })
}

/// The open island's size on `display`: smaller than [`OPEN`] when the screen is.
fn open_size(displays: &[rune::Display], display: &DisplayTarget) -> (f32, f32) {
    let on = displays.iter().find(|d| match (display, &d.id) {
        (DisplayTarget::Id(wanted), Some(id)) => wanted == id,
        _ => false,
    });
    let Some(d) = on.or(displays.first()) else { return OPEN };
    let points = |pixels: u32| (f64::from(pixels) / d.scale) as f32;
    (OPEN.0.min(points(d.size.0) - 80.0), OPEN.1.min(points(d.size.1) - 120.0))
}

/// The shortcut, from any app: open the island, or fold it.
fn summon() {
    if let Some(handle) = HANDLE.get() {
        handle.update(|s: &mut Notch, tx: &mut Tx| {
            s.on(Event::Summon, tx);
            tx.animated();
        });
    }
}

/// Whose the keyboard is.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Keys {
    /// The app the person is in.
    Elsewhere,
    /// The open island's.
    Here,
    /// The island is folding: it goes back at `at` (seconds on the app clock).
    Leaving { at: f64 },
}

impl Notch {
    /// The open island takes the keyboard, without bringing Shhh in front of the app in use.
    pub(super) fn take_keys(&mut self) {
        self.keys = Keys::Here;
        if let Some(handle) = HANDLE.get() {
            handle.request_keys();
        }
    }

    /// Hand the keyboard back once the island has folded.
    pub(super) fn give_keys_back(&mut self, tx: &mut Tx) {
        if self.keys != Keys::Elsewhere {
            self.keys = Keys::Leaving { at: tx.clock() + FOLD };
            tx.wake_after(Duration::from_secs_f64(FOLD));
        }
    }

    /// macOS gives the keyboard back only when the window that has it goes, so the folded island
    /// (exactly the notch, so nobody can see it) is hidden and shown again.
    pub(super) fn poll_keys(&mut self, now: f64) {
        if matches!(self.keys, Keys::Leaving { at } if now >= at) {
            self.keys = Keys::Elsewhere;
            if let Some(handle) = HANDLE.get() {
                handle.hide();
                let again = handle.clone();
                handle.after_hidden(move |_, _| again.show());
            }
        }
    }
}

/// Grow Shhh out of the notch on your accounts.
pub fn run_live() {
    open(Notch::live);
}

/// Grow Shhh out of the notch on sample data. Headless flags render the fake screen instead.
pub fn run() {
    if std::env::args().any(|arg| HEADLESS.contains(&arg.as_str())) {
        rune::run(app_spec());
        return;
    }
    open(Notch::demo);
}

fn open(make: fn((f32, f32)) -> Notch) {
    rune::run_windows_with(RunOptions { accessory: true }, move |displays| {
        let (display, notch) = find_notch(displays).unwrap_or((DisplayTarget::Primary, FALLBACK_NOTCH));
        let open = open_size(displays, &display);
        let size = (open.0 + SIZE.0 - OPEN.0, open.1 + SIZE.1 - OPEN.1);
        let shortcut = crate::choices::shortcut();
        let mut app = App::new(AppSpec::new("Shhh", (1.0, 1.0), || (), |_, _| el())).windowless().global_shortcut(&shortcut, |_, _| summon());
        let spec = OverlaySpec::new("Shhh", size, view)
            .options(OverlayOptions {
                placement: Some(OverlayPlacement::Edge {
                    edge: ScreenEdge::Top,
                    margin: 0.0,
                    align: Align::Center,
                    inset: 0.0,
                }),
                display,
                // Above the menu bar, which sits at the main-menu level just under Status.
                level: OverlayLevel::AboveStatus,
                keys: KeyPolicy::OnDemand,
                input: OverlayInput::Regions,
                ..OverlayOptions::default()
            })
            .setup(|s: &mut Notch, waker| {
                s.talk.set_waker(waker.clone());
                s.web.set_waker(waker.clone());
                crate::problems::set_waker(waker.clone());
                crate::harness::asks::set_waker(waker.clone());
                if let Source::Live(feed) = &s.source {
                    feed.set_waker(waker);
                }
            })
            .poll(poll);
        let handle = app.overlay(spec, Notch { open, canvas_w: size.0, ..make(notch) });
        handle.show();
        let _ = HANDLE.set(handle);
        vec![WindowSpec::from_app("shhh", app)]
    });
}
