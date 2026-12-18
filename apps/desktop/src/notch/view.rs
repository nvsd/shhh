//! How the island looks: one black shape around the camera, its wings, and under it the
//! composer, the drawer tabs and the open drawer.

use rune::tok::TextStyle;
use rune::{
    Align, Color, Cursor, Curve, Cx, Easing, El, KeyEvent, LoopSpec, Tx, col, el, icon, oklch, oklcha, row,
    spacer, text, text_input,
};
use shhh_core::Channel;

use super::{BAR, Drawer, Event, GAP, Island, LISTEN_WING, MAX_ROWS, Notch, OPEN_W, PEEK_WING, ROW, TABS, To};
use crate::ui::icons::Brand;

/// A slight overshoot, like the island on iPhone: it lands, then settles.
const GROW: Curve = Curve::tween(0.38, Easing::cubic(0.32, 1.25, 0.5, 1.0));
const SHRINK: Curve = Curve::tween(0.24, Easing::cubic(0.4, 0.0, 0.2, 1.0));
const FADE_IN: Curve = Curve::tween(0.2, Easing::EASE_OUT);
const FADE_OUT: Curve = Curve::tween(0.08, Easing::EASE_OUT);

// ── Look ────────────────────────────────────────────────────────────────────────────────────

const TITLE: TextStyle = TextStyle::new(13.0, 600.0).lh(18.0);
const BODY: TextStyle = TextStyle::new(13.0, 400.0).lh(18.0);
const META: TextStyle = TextStyle::new(11.0, 500.0).lh(14.0).features("'tnum' 1");
const INPUT: TextStyle = TextStyle::new(15.0, 400.0).lh(22.0);

/// The island is black in light and dark mode alike: it has to match the camera housing.
const BLACK: Color = Color::BLACK;
const INK: Color = Color::WHITE;
fn ink2() -> Color {
    oklcha(1.0, 0.0, 0.0, 0.62)
}
fn ink3() -> Color {
    oklcha(1.0, 0.0, 0.0, 0.4)
}
fn well() -> Color {
    oklch(0.24, 0.0, 0.0)
}
fn hover() -> Color {
    oklcha(1.0, 0.0, 0.0, 0.08)
}
fn accent() -> Color {
    oklch(0.72, 0.17, 152.0)
}
fn live() -> Color {
    oklch(0.66, 0.21, 25.0)
}

// ── View ────────────────────────────────────────────────────────────────────────────────────

/// The island's size in each state.
fn island_size(s: &Notch) -> (f32, f32) {
    let (nw, nh) = s.notch;
    match s.island {
        Island::Rest => (nw, nh),
        Island::Peek => (nw + 2.0 * PEEK_WING, nh),
        Island::Listening => (nw + 2.0 * LISTEN_WING, nh + 4.0),
        Island::Open { drawer, .. } => {
            let base = nh + 6.0 + BAR + GAP + TABS + 14.0;
            // An empty drawer still shows one line saying so.
            let rows = match drawer {
                None => 0,
                Some(Drawer::Inbox) => s.inbox.len().clamp(1, MAX_ROWS),
                Some(Drawer::Agents) => s.agents.len().clamp(1, MAX_ROWS),
                Some(Drawer::Chat) => s.chat.len().clamp(1, 4),
            };
            let drawer_h = if rows == 0 { 0.0 } else { rows as f32 * ROW + 8.0 };
            (OPEN_W, base + drawer_h)
        }
    }
}

pub fn view(s: &Notch, _cx: &mut Cx<Notch>) -> El {
    let mut root = el().key("notch").w_full().h_full();
    if s.stage {
        root = root.child(stage(s));
    }
    root.child(island(s))
}

/// A wallpaper and a menu bar, so a headless render reads like a Mac screen.
fn stage(s: &Notch) -> El {
    let bar = row()
        .key("menu-bar")
        .pin(Some(0.0), Some(0.0), Some(0.0), None)
        .h(s.notch.1)
        .px(16.0)
        .gap(18.0)
        .center_y()
        .fill(oklcha(0.98, 0.0, 0.0, 0.55))
        .child(text("Finder").font(TITLE).color(oklch(0.2, 0.0, 0.0)))
        .child(text("File").font(BODY).color(oklch(0.2, 0.0, 0.0)))
        .child(text("Edit").font(BODY).color(oklch(0.2, 0.0, 0.0)))
        .child(text("View").font(BODY).color(oklch(0.2, 0.0, 0.0)))
        .child(spacer())
        .child(text("Thu 11:08 AM").font(BODY).color(oklch(0.2, 0.0, 0.0)));
    el().key("stage")
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .fill(oklch(0.62, 0.09, 250.0))
        .child(bar)
}

fn island(s: &Notch) -> El {
    let (w, h) = island_size(s);
    let open = matches!(s.island, Island::Open { .. });
    let radius = match s.island {
        Island::Rest => 10.0,
        Island::Peek | Island::Listening => 16.0,
        Island::Open { .. } => 28.0,
    };
    let growing = !matches!(s.island, Island::Rest);
    let mut shape = col()
        .key("island")
        .role("group")
        .label("Shhh")
        .pin(Some((s.canvas_w - w) / 2.0), Some(0.0), None, None)
        .w(w)
        .h(h)
        .fill(BLACK)
        .corners([0.0, 0.0, radius, radius])
        .clip_corners([0.0, 0.0, radius, radius])
        .frame_motion(if growing { GROW } else { SHRINK })
        .hit()
        .on_hover_change(|s: &mut Notch, inside: bool, tx: &mut Tx| {
            let event = if inside { Event::Enter } else { Event::Leave { now: tx.clock() } };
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
        Island::Peek => (mark(ink2()), count(s.inbox.len())),
        Island::Listening => (
            el().size(10.0, 10.0).radius(5.0).fill(live()).looping(LoopSpec::opacity(1.2, 0.0, 0.6, 1.0)),
            waveform(),
        ),
        Island::Open { .. } => (
            row().gap(6.0).center_y().child(mark(INK)).child(text("Shhh").font(TITLE).color(INK)),
            agents_glance(s),
        ),
    };
    let visible = !matches!(s.island, Island::Rest);
    row()
        .key("wings")
        .w_full()
        .h(nh)
        .px(16.0)
        .center_y()
        .opacity(if visible { 1.0 } else { 0.0 })
        .opacity_motion(if visible { FADE_IN } else { FADE_OUT })
        .instant_changes()
        .child(row().key("wing-left").grow(1.0).shrink().center_y().child(left))
        .child(el().key("camera").w(nw).h(nh))
        .child(row().key("wing-right").grow(1.0).shrink().center_y().child(spacer()).child(right))
}

fn mark(color: Color) -> El {
    icon(Brand::of(Channel::Ai, "").mark_mono(), 16.0).color(color)
}

fn count(n: usize) -> El {
    row()
        .key("count")
        .h(18.0)
        .min_w(18.0)
        .px(6.0)
        .radius(9.0)
        .center()
        .fill(accent())
        .child(text(n.to_string()).font(META).color(BLACK))
}

fn waveform() -> El {
    let mut bars = row().key("waveform").role("img").label("Listening").h(16.0).gap(3.0).center_y();
    for (i, h) in [8.0, 14.0, 10.0, 16.0, 7.0].into_iter().enumerate() {
        bars = bars.child(
            el().w(3.0)
                .h(h)
                .radius(1.5)
                .fill(live())
                .looping(LoopSpec::scale(0.5 + 0.11 * i as f64, 0.07 * i as f64, 0.5, 1.0)),
        );
    }
    bars
}

fn agents_glance(s: &Notch) -> El {
    let busy = s.agents.iter().filter(|a| a.busy).count();
    row()
        .gap(6.0)
        .center_y()
        .child(
            el().size(6.0, 6.0)
                .radius(3.0)
                .fill(accent())
                .looping(LoopSpec::opacity(1.6, 0.0, 0.4, 1.0)),
        )
        .child(text(format!("{busy} working")).font(META).color(ink2()))
}

/// Everything under the camera: composer, tabs, drawer. Only drawn while open.
fn body(s: &Notch) -> El {
    let Island::Open { drawer, .. } = s.island else {
        return col().key("body").w_full().opacity(0.0).inert();
    };
    col()
        .key("body")
        .w_full()
        .px(14.0)
        .pt(6.0)
        .gap(GAP)
        .opacity(1.0)
        .opacity_motion(FADE_IN)
        .child(composer(s))
        .child(tabs(s, drawer))
        .child(match drawer {
            None => el().key("drawer"),
            Some(Drawer::Inbox) => inbox(s),
            Some(Drawer::Agents) => agents(s),
            Some(Drawer::Chat) => chat(s),
        })
}

fn composer(s: &Notch) -> El {
    let placeholder = match &s.to {
        To::Shhh => "Ask Shhh, or tell it who to message".to_owned(),
        To::Person { name, .. } => format!("Reply to {name}"),
    };
    let input = text_input(&s.input, INPUT)
        .key("input")
        .label("Message")
        .placeholder(placeholder, ink3())
        .color(INK)
        .single_line()
        .align_y(Align::Center)
        .grow(1.0)
        .shrink()
        .h(32.0)
        .on_edit(|s: &mut Notch| &mut s.input)
        .on_input_key(|s: &mut Notch, ev: &KeyEvent, tx: &mut Tx| s.key(ev, tx))
        .on_submit(|s: &mut Notch, tx: &mut Tx| s.send(tx));
    let mic = el()
        .key("mic")
        .role("button")
        .label("Talk to Shhh")
        .size(32.0, 32.0)
        .radius(16.0)
        .center()
        .cursor(Cursor::Pointer)
        .hover_fill(hover())
        .child(icon(&I_MIC, 18.0).color(INK))
        .on_press(|s: &mut Notch, tx: &mut Tx| s.on(Event::Mic, tx));
    let empty = !s.typing();
    let send = el()
        .key("send")
        .role("button")
        .label("Send")
        .disabled(empty)
        .size(32.0, 32.0)
        .radius(16.0)
        .center()
        .fill(INK)
        .opacity(if empty { 0.35 } else { 1.0 })
        .cursor(if empty { Cursor::Default } else { Cursor::Pointer })
        .child(icon(&I_SEND, 16.0).color(BLACK))
        .on_press(|s: &mut Notch, tx: &mut Tx| s.send(tx));
    row()
        .key("composer")
        .w_full()
        .h(BAR)
        .pl(16.0)
        .pr(6.0)
        .gap(4.0)
        .center_y()
        .radius(BAR / 2.0)
        .fill(well())
        .child(input)
        .child(if s.can_listen() { mic } else { el().key("mic") })
        .child(send)
}

fn tabs(s: &Notch, open: Option<Drawer>) -> El {
    let tab = |key: &'static str, label: String, d: Drawer| {
        let on = open == Some(d);
        row()
            .key(key)
            .role("tab")
            .label(label.clone())
            .h(TABS)
            .px(12.0)
            .radius(TABS / 2.0)
            .center()
            .fill(if on { well() } else { Color::TRANSPARENT })
            .hover_fill(hover())
            .cursor(Cursor::Pointer)
            .child(text(label).font(META).color(if on { INK } else { ink2() }))
            .on_press(move |s: &mut Notch, tx: &mut Tx| s.on(Event::Pick(d), tx))
    };
    row()
        .key("tabs")
        .w_full()
        .gap(4.0)
        .center_y()
        .child(tab("tab-inbox", format!("Inbox {}", s.inbox.len()), Drawer::Inbox))
        .child(tab("tab-agents", format!("Agents {}", s.agents.len()), Drawer::Agents))
        .child(tab("tab-chat", "Shhh".into(), Drawer::Chat))
        .child(spacer())
        .child(text("esc to fold").font(META).color(ink3()))
}

fn drawer_list(key: &'static str) -> El {
    col().key(key).w_full().pb(8.0)
}

fn line(key: String, lead: El, title: &str, body: &str, meta: El) -> El {
    row()
        .key(key)
        .w_full()
        .h(ROW)
        .px(8.0)
        .gap(12.0)
        .center_y()
        .radius(14.0)
        .hover_fill(hover())
        .child(el().size(32.0, 32.0).radius(16.0).center().fill(well()).child(lead))
        .child(
            col()
                .grow(1.0)
                .shrink()
                .child(text(title.to_owned()).font(TITLE).color(INK).truncate())
                .child(text(body.to_owned()).font(BODY).color(ink2()).truncate()),
        )
        .child(meta)
}

/// The one line an empty drawer shows.
fn empty(list: El, says: &str) -> El {
    list.child(row().h(ROW - 6.0).px(8.0).center_y().child(text(says.to_owned()).font(BODY).color(ink3())))
}

fn inbox(s: &Notch) -> El {
    let list = drawer_list("inbox");
    if s.inbox.is_empty() {
        return empty(list, "Nothing is waiting for you.");
    }
    let replying = match &s.to {
        To::Person { name, .. } => Some(name.as_str()),
        To::Shhh => None,
    };
    s.inbox.iter().take(MAX_ROWS).enumerate().fold(list, |list, (i, r)| {
        let on = replying == Some(r.title.as_str());
        let item = line(
            format!("inbox-{i}"),
            icon(r.brand.mark(), 16.0),
            &r.title,
            &r.body,
            text(r.time.clone()).font(META).color(ink3()),
        )
        .role("button")
        .label(format!("Reply to {}", r.title))
        .cursor(Cursor::Pointer)
        .on_press(move |s: &mut Notch, tx: &mut Tx| s.reply_to(i, tx));
        list.child(if on { item.fill(well()) } else { item })
    })
}

fn agents(s: &Notch) -> El {
    let list = drawer_list("agents");
    if s.agents.is_empty() {
        return empty(list, "No coding agents are running.");
    }
    s.agents.iter().take(MAX_ROWS).enumerate().fold(list, |list, (i, a)| {
        let dot = el().size(8.0, 8.0).radius(4.0).fill(if a.busy { accent() } else { oklch(0.8, 0.15, 85.0) });
        let dot = if a.busy { dot.looping(LoopSpec::opacity(1.6, 0.0, 0.4, 1.0)) } else { dot };
        list.child(line(
            format!("agent-{i}"),
            icon(a.brand.mark_mono(), 16.0).color(INK),
            &a.name,
            &a.task,
            row().gap(6.0).center_y().child(dot).child(text(a.status.clone()).font(META).color(ink2())),
        ))
    })
}

fn chat(s: &Notch) -> El {
    let mut list = drawer_list("chat");
    if s.chat.is_empty() {
        return empty(list, if s.can_listen() { "Type or tap the mic. Shhh answers here." } else { "Type and Shhh answers here." });
    }
    let start = s.chat.len().saturating_sub(4);
    for (i, said) in s.chat.iter().enumerate().skip(start) {
        let bubble = el()
            .max_w(OPEN_W - 120.0)
            .shrink()
            .px(12.0)
            .py(8.0)
            .radius(16.0)
            .fill(if said.mine { INK } else { well() })
            .child(text(said.text.clone()).font(BODY).color(if said.mine { BLACK } else { INK }).wrap().shrink());
        let mut r = row().key(format!("said-{i}")).w_full().h(ROW).center_y();
        r = if said.mine { r.child(spacer()).child(bubble) } else { r.child(bubble).child(spacer()) };
        list = list.child(r);
    }
    list
}

macro_rules! stroke_icon {
    ($name:ident, $id:literal, $d:literal) => {
        static $name: rune::Icon = rune::Icon {
            name: $id,
            view: 24.0,
            body: concat!(
                r#"<path d=""#,
                $d,
                r#"" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"/>"#
            ),
        };
    };
}

stroke_icon!(I_SEND, "notch-send", "M12 19V5M5 12l7-7 7 7");
stroke_icon!(
    I_MIC,
    "notch-mic",
    "M12 3a3 3 0 0 1 3 3v6a3 3 0 0 1 -6 0v-6a3 3 0 0 1 3 -3zM5 11a7 7 0 0 0 14 0M12 18v3"
);

