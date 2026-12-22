//! The island itself: one black shape around the camera, what its wings say, and what drops out
//! of it. Open, it holds the feed ([`list`]), the selected item ([`pane`]) and the bar ([`bar`]).

use rune::{
    Color, Cursor, Curve, Cx, Easing, El, KeyEvent, LoopSpec, Shadow, Tx, col, el, oklch, oklcha, row, spacer, text,
};

use super::item::{Item, Kind};
use super::look::{BLACK, BODY, INK, LABEL, META, blue, dot, key_cap, mark, muted, pink, red, soft, working_dot};
use super::nav::Width;
use super::{Event, Island, Notch, bar, list, pane};

/// A slight overshoot, like the island on iPhone: it lands, then settles.
const GROW: Curve = Curve::tween(0.3, Easing::cubic(0.32, 1.12, 0.5, 1.0));
const SHRINK: Curve = Curve::tween(0.2, Easing::cubic(0.4, 0.0, 0.2, 1.0));
const FADE_IN: Curve = Curve::tween(0.14, Easing::EASE_OUT);
const FADE_OUT: Curve = Curve::tween(0.08, Easing::EASE_OUT);

/// How far each wing reaches past the camera when you hover.
const PEEK_WING: f32 = 112.0;
/// How far each wing reaches past the camera while listening.
const LISTEN_WING: f32 = 78.0;
/// The width the island drops down to when a message arrives.
const DROP_W: f32 = 520.0;
/// How far it drops.
const DROP_H: f32 = 48.0;
/// The list and the pane, from the island's edges.
const INSET: f32 = 10.0;

/// The island's size in each state.
fn island_size(s: &Notch) -> (f32, f32) {
    let (nw, nh) = s.notch;
    match s.island {
        Island::Rest => (nw, nh),
        Island::Peek { .. } => (nw + 2.0 * PEEK_WING, nh + 2.0),
        Island::Listening | Island::Connecting | Island::Talking => (nw + 2.0 * LISTEN_WING, nh + 4.0),
        Island::Arrival { .. } | Island::Problem { .. } => (DROP_W, nh + DROP_H),
        Island::Open { .. } => s.open,
    }
}

fn island_radius(s: &Notch) -> f32 {
    match s.island {
        Island::Rest => 10.0,
        Island::Peek { .. } | Island::Listening | Island::Connecting | Island::Talking => 16.0,
        Island::Arrival { .. } | Island::Problem { .. } => 22.0,
        Island::Open { .. } => 24.0,
    }
}

pub fn view(s: &Notch, _cx: &mut Cx<Notch>) -> El {
    let mut root = el().key("notch").w_full().h_full();
    if s.stage {
        root = root.child(stage(s));
    }
    root.child(glow(s)).child(island(s))
}

/// A soft light spilling out from behind the island while Shhh listens or talks, or something
/// drops down. Nothing glows otherwise, and it only animates while it shows.
fn glow(s: &Notch) -> El {
    let (w, h) = island_size(s);
    let color = match s.island {
        Island::Listening => Some(oklcha(0.68, 0.17, 258.0, 0.8)),
        Island::Talking => Some(oklcha(0.72, 0.2, 356.0, 0.7)),
        Island::Problem { .. } => Some(oklcha(0.64, 0.21, 25.0, 0.6)),
        _ => None,
    };
    let radius = island_radius(s);
    let mut halo = el()
        .key("glow")
        .pin(Some((s.canvas_w - w) / 2.0), Some(0.0), None, None)
        .w(w)
        .h(h)
        .fill(BLACK)
        .corners([0.0, 0.0, radius, radius])
        .frame_motion(if matches!(s.island, Island::Rest) { SHRINK } else { GROW })
        .opacity(if color.is_some() { 1.0 } else { 0.0 })
        .opacity_motion(if color.is_some() { FADE_IN } else { FADE_OUT })
        .inert();
    if let Some(color) = color {
        halo = halo.box_shadow(Shadow { x: 0.0, y: 6.0, blur: 36.0, spread: 2.0, color, inset: false });
        if matches!(s.island, Island::Listening | Island::Talking) {
            halo = halo.looping(LoopSpec::opacity(2.4, 0.0, 0.55, 1.0));
        }
    }
    halo
}

/// A wallpaper and a menu bar, so a headless render reads like a Mac screen.
fn stage(s: &Notch) -> El {
    let ink = oklch(0.2, 0.0, 0.0);
    let bar = row().key("menu-bar").pin(Some(0.0), Some(0.0), Some(0.0), None).h(s.notch.1).px(16.0).gap(18.0).center_y().fill(oklcha(0.98, 0.0, 0.0, 0.55));
    let bar = ["Finder", "File", "Edit", "View"].into_iter().fold(bar, |bar, word| bar.child(text(word).font(BODY).color(ink)));
    el().key("stage")
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .fill(oklch(0.8, 0.07, 258.0))
        .child(bar.child(spacer()).child(text("Thu 11:08 AM").font(BODY).color(ink)))
}

fn island(s: &Notch) -> El {
    let (w, h) = island_size(s);
    let open = matches!(s.island, Island::Open { .. });
    let radius = island_radius(s);
    let mut shape = col()
        .key("island")
        .role("group")
        .label("Notch")
        .pin(Some((s.canvas_w - w) / 2.0), Some(0.0), None, None)
        .w(w)
        .h(h)
        .fill(BLACK)
        .corners([0.0, 0.0, radius, radius])
        .clip_corners([0.0, 0.0, radius, radius])
        .frame_motion(if matches!(s.island, Island::Rest) { SHRINK } else { GROW })
        .hit()
        .on_hover_change(|s: &mut Notch, inside: bool, tx: &mut Tx| {
            let now = tx.clock();
            let event = if inside { Event::Enter { now } } else { Event::Leave { now } };
            s.on(event, tx);
        })
        .child(wings(s));
    if !open {
        shape = shape.cursor(Cursor::Pointer).on_press(|s: &mut Notch, tx: &mut Tx| s.on(Event::Press, tx));
    }
    shape.child(body(s))
}

/// The strip level with the camera: something on each side of it, nothing under it.
fn wings(s: &Notch) -> El {
    let (nw, nh) = s.notch;
    let (left, right) = match s.island {
        Island::Rest => (el(), el()),
        Island::Peek { .. } | Island::Open { .. } | Island::Arrival { .. } => (needing(s), working(s)),
        Island::Problem { .. } => (text("Something isn't working").font(META).color(red()), el()),
        Island::Listening => (dot(red()).looping(LoopSpec::opacity(1.2, 0.0, 0.6, 1.0)), waveform(blue(), "Listening")),
        Island::Connecting => (dot(muted()), text("Connecting…").font(META).color(muted())),
        Island::Talking => (dot(pink()).looping(LoopSpec::opacity(1.2, 0.0, 0.6, 1.0)), waveform(pink(), "Talking")),
    };
    let visible = !matches!(s.island, Island::Rest);
    row()
        .key("wings")
        .w_full()
        .h(nh)
        .px(18.0)
        .center_y()
        .opacity(if visible { 1.0 } else { 0.0 })
        .opacity_motion(if visible { FADE_IN } else { FADE_OUT })
        .instant_changes()
        .child(row().key("wing-left").grow(1.0).shrink().center_y().child(left))
        .child(el().key("camera").w(nw).h(nh))
        .child(row().key("wing-right").grow(1.0).shrink().center_y().child(spacer()).child(right))
}

fn needing(s: &Notch) -> El {
    match s.needing() {
        0 => text("All clear").font(META).color(muted()),
        1 => text("1 needs you").font(META).color(pink()),
        n => text(format!("{n} need you")).font(META).color(pink()),
    }
}

fn working(s: &Notch) -> El {
    let busy = s.working();
    let line = row().gap(7.0).center_y();
    if busy == 0 { line } else { line.child(working_dot()).child(text(format!("{busy} working")).font(META).color(muted())) }
}

impl Notch {
    /// How many coding agents are working.
    pub(super) fn working(&self) -> usize {
        self.items.iter().map(Item::working).sum()
    }
}

fn waveform(color: Color, label: &'static str) -> El {
    let bars = row().key("waveform").role("img").label(label).h(16.0).gap(3.0).center_y();
    [8.0, 14.0, 10.0, 16.0, 7.0].into_iter().enumerate().fold(bars, |bars, (i, h)| {
        bars.child(el().w(3.0).h(h).radius(1.5).fill(color).looping(LoopSpec::scale(0.5 + 0.11 * i as f64, 0.07 * i as f64, 0.5, 1.0)))
    })
}

/// Everything under the camera.
fn body(s: &Notch) -> El {
    let body = col().key("body").w_full().opacity_motion(FADE_IN);
    match s.island {
        Island::Open { .. } => body.opacity(1.0).grow(1.0).shrink().child(open(s)),
        Island::Arrival { .. } => match s.newest() {
            Some(it) => {
                let shhh = matches!(it.kind, Kind::Ask(_));
                body.opacity(1.0).child(drop(mark(it.brand, shhh), &it.who, &it.line).child(key_cap(&crate::choices::shortcut_keys())))
            }
            None => body,
        },
        Island::Problem { .. } => body.opacity(1.0).child(drop(dot(red()), "", &s.problem)),
        _ => body.opacity(0.0).inert(),
    }
}

/// One line, dropped down out of the notch.
fn drop(lead: El, who: &str, says: &str) -> El {
    row()
        .key("drop")
        .w_full()
        .h(DROP_H - 8.0)
        .px(18.0)
        .gap(10.0)
        .center_y()
        .child(lead)
        .children((!who.is_empty()).then(|| text(who.to_owned()).font(LABEL).color(INK).max_w(200.0).truncate()))
        .child(text(says.to_owned()).font(BODY).color(soft()).grow(1.0).shrink().truncate())
}

/// The list and the pane. The whole of it takes the keyboard while letters are commands.
fn open(s: &Notch) -> El {
    let pane = col()
        .key("pane")
        .grow(1.0)
        .shrink()
        .h_full()
        .radius(16.0)
        .clip_corners([16.0; 4])
        .fill(super::look::pane())
        .child(pane::view(s))
        .child(bar::view(s));
    let both = row()
        .key("keys")
        .role("group")
        .label("Shhh")
        .w_full()
        .grow(1.0)
        .shrink()
        .px(INSET)
        .pt(6.0)
        .pb(INSET)
        .gap(8.0)
        .focusable(true)
        .focus_ring(0.0, 0.0, Color::TRANSPARENT)
        .on_key(|s: &mut Notch, ev: &KeyEvent, tx: &mut Tx| s.press_key(ev, tx));
    match s.width {
        Width::Split => both.child(list::view(s)).child(pane),
        Width::Full => both.child(pane),
    }
}
