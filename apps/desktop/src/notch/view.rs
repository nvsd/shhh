//! How the island looks: one black shape around the camera, its wings, and under it the
//! composer and the feed: one timeline of everything that came in.

use rune::tok::TextStyle;
use rune::{
    Align, Color, Cursor, Curve, Cx, Easing, El, KeyEvent, LoopSpec, Shadow, Tx, col, el, icon, oklch, oklcha,
    row, spacer, text, text_input,
};

use super::sign_in::{self, SignIn};
use crate::ui::icons::Brand;
use super::{act, detail, BAR, Drawer, Entry, Event, GAP, Island, ItemId, OnCall, LISTEN_WING, MAX_ROWS, Notch, OPEN_W, PEEK_WING, ROW, TABS, To, compose};

/// A slight overshoot, like the island on iPhone: it lands, then settles.
const GROW: Curve = Curve::tween(0.38, Easing::cubic(0.32, 1.25, 0.5, 1.0));
const SHRINK: Curve = Curve::tween(0.24, Easing::cubic(0.4, 0.0, 0.2, 1.0));
const FADE_IN: Curve = Curve::tween(0.2, Easing::EASE_OUT);
const FADE_OUT: Curve = Curve::tween(0.08, Easing::EASE_OUT);

// ── Look ────────────────────────────────────────────────────────────────────────────────────

pub(super) const TITLE: TextStyle = TextStyle::new(13.0, 600.0).lh(18.0);
pub(super) const BODY: TextStyle = TextStyle::new(13.0, 400.0).lh(18.0);
pub(super) const META: TextStyle = TextStyle::new(11.0, 500.0).lh(14.0).features("'tnum' 1");
const INPUT: TextStyle = TextStyle::new(15.0, 400.0).lh(22.0);

/// The island is black in light and dark mode alike: it has to match the camera housing.
pub(super) const BLACK: Color = Color::BLACK;
pub(super) const INK: Color = Color::WHITE;
pub(super) fn ink2() -> Color {
    oklcha(1.0, 0.0, 0.0, 0.62)
}
pub(super) fn ink3() -> Color {
    oklcha(1.0, 0.0, 0.0, 0.4)
}
pub(super) fn well() -> Color {
    oklch(0.24, 0.0, 0.0)
}
pub(super) fn hover() -> Color {
    oklcha(1.0, 0.0, 0.0, 0.08)
}
pub(super) fn accent() -> Color {
    oklch(0.72, 0.17, 152.0)
}
/// An unread message's text, a little brighter than one already read.
fn ink1() -> Color {
    oklcha(1.0, 0.0, 0.0, 0.86)
}
/// The dot on something unread.
fn fresh() -> Color {
    oklch(0.7, 0.16, 250.0)
}
fn live() -> Color {
    oklch(0.66, 0.21, 25.0)
}

// ── View ────────────────────────────────────────────────────────────────────────────────────

/// The width the island drops down to when a message arrives.
const ARRIVAL_W: f32 = 420.0;
/// The most chat lines shown under a sign-in.
const UNDER_SIGN_IN: usize = 2;

/// The island's size in each state.
fn island_size(s: &Notch) -> (f32, f32) {
    let (nw, nh) = s.notch;
    match s.island {
        Island::Rest => (nw, nh),
        Island::Peek { .. } => (nw + 2.0 * PEEK_WING, nh),
        Island::Listening | Island::Connecting | Island::Talking => (nw + 2.0 * LISTEN_WING, nh + 4.0),
        Island::Arrival { .. } | Island::Problem { .. } => (ARRIVAL_W, nh + ROW + 8.0),
        Island::Open { drawer, .. } => {
            let base = nh + 6.0 + BAR + GAP + TABS + 14.0;
            let listing = compose::menu(&s.input.text).is_some();
            if !listing && s.page().is_some() {
                return (OPEN_W, base + detail::HEAD + detail::BODY_H + 8.0);
            }
            // An empty drawer or list still shows one line saying so.
            let rows = match drawer {
                _ if listing => s.options().len().clamp(1, MAX_ROWS),
                None => 0,
                Some(Drawer::Feed) => s.timeline().len().clamp(1, MAX_ROWS),
                Some(Drawer::Chat) if s.sign_in != SignIn::Idle => s.chat.len().min(UNDER_SIGN_IN),
                // As tall as a full feed, so opening it never slips out from under the pointer.
                Some(Drawer::Chat) => MAX_ROWS,
            };
            let card = if listing || drawer != Some(Drawer::Chat) { 0.0 } else { s.sign_in.height() + GAP };
            let drawer_h = if rows == 0 && card == 0.0 { 0.0 } else { rows as f32 * ROW + 8.0 + card };
            (OPEN_W, base + drawer_h)
        }
    }
}

pub fn view(s: &Notch, _cx: &mut Cx<Notch>) -> El {
    let mut root = el().key("notch").w_full().h_full();
    if s.stage {
        root = root.child(stage(s));
    }
    root.child(glow(s)).child(island(s))
}

/// A soft light spilling out from behind the island: blue and breathing while Shhh listens,
/// a warm orange while a new message shows. Nothing glows at rest, and the glow only animates
/// while it shows.
fn glow(s: &Notch) -> El {
    let (w, h) = island_size(s);
    let color = match s.island {
        Island::Listening => Some(oklcha(0.68, 0.17, 255.0, 0.85)),
        Island::Talking | Island::Open { call: OnCall::Yes, .. } => Some(oklcha(0.72, 0.16, 165.0, 0.85)),
        Island::Arrival { .. } => Some(oklcha(0.76, 0.15, 55.0, 0.6)),
        Island::Problem { .. } => Some(oklcha(0.64, 0.21, 25.0, 0.7)),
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
        halo = halo
            .box_shadow(Shadow { x: 0.0, y: 6.0, blur: 36.0, spread: 2.0, color, inset: false })
            .box_shadow(Shadow { x: 0.0, y: 2.0, blur: 12.0, spread: 0.0, color: color.alpha(0.5), inset: false });
        if matches!(s.island, Island::Listening | Island::Talking) {
            halo = halo.looping(LoopSpec::opacity(2.4, 0.0, 0.55, 1.0));
        }
    }
    halo
}

fn island_radius(s: &Notch) -> f32 {
    match s.island {
        Island::Rest => 10.0,
        Island::Peek { .. } | Island::Listening | Island::Connecting | Island::Talking => 16.0,
        Island::Arrival { .. } | Island::Problem { .. } => 24.0,
        Island::Open { .. } => 28.0,
    }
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
    let radius = island_radius(s);
    let growing = !matches!(s.island, Island::Rest);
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
        .frame_motion(if growing { GROW } else { SHRINK })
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
        Island::Peek { .. } => (newest(s), count(s.alerts.len() + s.inbox.len())),
        Island::Arrival { .. } => (newest(s), text("now").font(META).color(ink3())),
        Island::Problem { .. } => (el().size(10.0, 10.0).radius(5.0).fill(bad()), text("now").font(META).color(ink3())),
        Island::Listening => (
            el().size(10.0, 10.0).radius(5.0).fill(live()).looping(LoopSpec::opacity(1.2, 0.0, 0.6, 1.0)),
            waveform(live(), "Listening"),
        ),
        Island::Connecting => (
            el().size(10.0, 10.0).radius(5.0).fill(ink3()),
            text("Connecting…").font(META).color(ink3()),
        ),
        Island::Talking => (
            el().size(10.0, 10.0).radius(5.0).fill(talk()).looping(LoopSpec::opacity(1.2, 0.0, 0.6, 1.0)),
            waveform(talk(), "Talking"),
        ),
        Island::Open { .. } => (el(), agents_glance(s)),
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

/// The green of a spoken conversation, beside dictation's [`live`] colour.
fn talk() -> Color {
    oklch(0.78, 0.16, 165.0)
}

fn waveform(color: Color, label: &'static str) -> El {
    let mut bars = row().key("waveform").role("img").label(label).h(16.0).gap(3.0).center_y();
    for (i, h) in [8.0, 14.0, 10.0, 16.0, 7.0].into_iter().enumerate() {
        bars = bars.child(
            el().w(3.0)
                .h(h)
                .radius(1.5)
                .fill(color)
                .looping(LoopSpec::scale(0.5 + 0.11 * i as f64, 0.07 * i as f64, 0.5, 1.0)),
        );
    }
    bars
}

fn agents_glance(s: &Notch) -> El {
    let busy: usize = s.agents.iter().map(super::Agent::working).sum();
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

/// Everything under the camera: composer, the line under it, the feed. Only drawn while open.
fn body(s: &Notch) -> El {
    let drawer = match s.island {
        Island::Open { drawer, .. } => drawer,
        Island::Arrival { .. } => return arrival(s),
        Island::Problem { .. } => return problem(s),
        _ => return col().key("body").w_full().opacity(0.0).inert(),
    };
    let listing = compose::menu(&s.input.text).is_some();
    col()
        .key("body")
        .w_full()
        .px(14.0)
        .pt(6.0)
        .gap(GAP)
        .opacity(1.0)
        .opacity_motion(FADE_IN)
        .child(composer(s))
        .child(heading(s, drawer))
        .child(match drawer {
            _ if listing => compose::list(s),
            _ if s.page().is_some() => detail::view(s),
            None => el().key("drawer"),
            Some(Drawer::Feed) => feed(s),
            Some(Drawer::Chat) => chat(s),
        })
}

/// The newest message, dropped down out of the notch. Clicking it replies.
fn arrival(s: &Notch) -> El {
    let Some(r) = s.inbox.first() else { return col().key("body").w_full() };
    col()
        .key("body")
        .w_full()
        .px(14.0)
        .opacity(1.0)
        .opacity_motion(FADE_IN)
        .child(line("arrival".into(), Some(r.brand), &r.title, &r.body, el()))
}

/// Something stopped working: what, in a line. A click opens the Chat drawer with the rest.
fn problem(s: &Notch) -> El {
    col()
        .key("body")
        .w_full()
        .px(14.0)
        .opacity(1.0)
        .opacity_motion(FADE_IN)
        .child(line("problem".into(), None, "Something isn't working", &s.problem, el()))
}

fn bad() -> Color {
    oklcha(0.64, 0.21, 25.0, 1.0)
}

fn composer(s: &Notch) -> El {
    let placeholder = match (&s.to, s.sign_in.secret_label()) {
        (_, Some(label)) => label.to_owned(),
        (To::Shhh, None) if s.project_without_coordinator() => "Connect Claude Projects to talk to the coordinator".to_owned(),
        (To::Shhh, None) => "Ask anything, / for commands, @ for people and places".to_owned(),
        (To::Person { name, .. }, None) => format!("Reply to {name}"),
        (To::New { name, go: crate::directory::Go::Agent(_) }, None) => format!("Give {name} a task"),
        (To::New { name, go: crate::directory::Go::Chat(_) }, None) => format!("Ask {name}"),
        (To::New { name, .. }, None) => format!("Message {name}"),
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
        .on_submit(|s: &mut Notch, tx: &mut Tx| s.submit(tx));
    let input = if s.sign_in.secret_label().is_some() { input.secure() } else { input };
    let mic = el()
        .key("mic")
        .role("button")
        .label("Dictate")
        .size(32.0, 32.0)
        .radius(16.0)
        .center()
        .cursor(Cursor::Pointer)
        .hover_fill(hover())
        .child(icon(&I_MIC, 18.0).color(INK))
        .on_press(|s: &mut Notch, tx: &mut Tx| s.on(Event::Mic, tx));
    let empty = !s.typing();
    // Nothing typed: the round button starts a conversation instead of sending.
    if empty && s.sign_in.secret_label().is_none() {
        let talk = el()
            .key("send")
            .role("button")
            .label(if matches!(s.island, Island::Open { call: OnCall::Yes | OnCall::Connecting, .. }) { "Hang up" } else { "Talk" })
            .size(32.0, 32.0)
            .radius(16.0)
            .center()
            .fill(if matches!(s.island, Island::Open { call: OnCall::Yes, .. }) { talk() } else { INK })
            .cursor(Cursor::Pointer)
            .child(icon(&I_WAVE, 16.0).color(BLACK))
            .on_press(|s: &mut Notch, tx: &mut Tx| s.on(Event::Talk, tx));
        return composer_row(input, if s.can_listen() { mic } else { el().key("mic") }, talk);
    }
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
    composer_row(input, if s.can_listen() { mic } else { el().key("mic") }, send)
}

fn composer_row(input: El, mic: El, button: El) -> El {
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
        .child(mic)
        .child(button)
}

/// The line under the composer: where you are on the left (the feed, or Shhh's conversation
/// with the way back to it), the model pickers on the right.
fn heading(s: &Notch, open: Option<Drawer>) -> El {
    let chip = |key: &'static str, label: String, on: bool| {
        row()
            .key(key)
            .role("button")
            .label(label.clone())
            .h(TABS)
            .px(12.0)
            .radius(TABS / 2.0)
            .center()
            .fill(if on { well() } else { Color::TRANSPARENT })
            .hover_fill(hover())
            .cursor(Cursor::Pointer)
            .child(text(label).font(META).color(if on { INK } else { ink2() }))
    };
    let left = match open {
        // In Shhh's conversation: back to the feed.
        Some(Drawer::Chat) => row()
            .gap(4.0)
            .center_y()
            .child(chip("to-feed", "‹ Feed".into(), false).on_press(|s: &mut Notch, tx: &mut Tx| {
                s.on(Event::Show(Drawer::Feed), tx);
                tx.focus("input", false);
            }))
            .child(text("Shhh").font(META).color(INK)),
        // An item's own header has the way back.
        _ if s.page().is_some() => row(),
        // The feed, or the bare composer with the way back to it.
        _ => {
            let n = s.timeline().len();
            let label = if n == 0 { "Feed".to_owned() } else { format!("Feed {n}") };
            row().child(chip("to-feed", label, open == Some(Drawer::Feed)).on_press(|s: &mut Notch, tx: &mut Tx| {
                s.on(Event::Show(Drawer::Feed), tx);
                tx.focus("input", false);
            }))
        }
    };
    row()
        .key("heading")
        .w_full()
        .gap(4.0)
        .center_y()
        .child(left)
        .child(act::undo(s, TABS).unwrap_or_else(el))
        .child(spacer())
        .child(model_chip("pick-voice", "/voice", s.voice_chip()))
        .child(model_chip("pick-ask", "/ask", s.ask_chip()))
}

/// A model picker: shows what's in use, and pressing it lists the choices under the composer.
fn model_chip(key: &'static str, command: &'static str, label: String) -> El {
    row()
        .key(key)
        .role("button")
        .label(label.clone())
        .h(TABS)
        .px(10.0)
        .radius(TABS / 2.0)
        .center()
        .hover_fill(hover())
        .cursor(Cursor::Pointer)
        .child(text(format!("{label} ▾")).font(META).color(ink2()))
        .on_press(move |s: &mut Notch, tx: &mut Tx| {
            s.input.replace_text(command);
            s.sel = 0;
            tx.focus("input", false);
        })
}

fn drawer_list(key: &'static str) -> El {
    col().key(key).w_full().pb(8.0)
}

/// A drawer list that scrolls once it holds more than [`MAX_ROWS`] rows.
pub(super) fn scrolling_list(key: &'static str, rows: usize) -> El {
    let list = drawer_list(key);
    if rows > MAX_ROWS { list.h(MAX_ROWS as f32 * ROW + 8.0).scroll(rune::ScrollSpec::default()) } else { list }
}

/// A drawer row: its service's logo, a title and one line under it, with `meta` at the end.
fn line(key: String, lead: Option<Brand>, title: &str, body: &str, meta: El) -> El {
    line_led(key, lead.and_then(logo), title, body, meta)
}

/// [`line`] led by `lead` instead of a service's logo.
fn line_led(key: String, lead: Option<El>, title: &str, body: &str, meta: El) -> El {
    let mut r = row()
        .key(key)
        .w_full()
        .h(ROW)
        .px(8.0)
        .gap(12.0)
        .center_y()
        .radius(14.0)
        .hover_fill(hover());
    if let Some(l) = lead {
        r = r.child(l);
    }
    r
        .child(
            col()
                .grow(1.0)
                .shrink()
                .child(text(title.to_owned()).font(TITLE).color(INK).truncate())
                .child(text(body.to_owned()).font(BODY).color(ink2()).truncate()),
        )
        .child(meta)
}

/// A service's logo in its circle. Services without a logo of their own get none: the
/// generic robot mark is never drawn.
pub(super) fn logo(brand: Brand) -> Option<El> {
    (!matches!(brand, Brand::Ai | Brand::Other))
        .then(|| el().size(32.0, 32.0).radius(16.0).center().fill(well()).child(icon(brand.mark(), 16.0)))
}

/// The newest waiting message's logo, in the hover wing.
fn newest(s: &Notch) -> El {
    match s.inbox.first() {
        Some(r) if !matches!(r.brand, Brand::Ai | Brand::Other) => icon(r.brand.mark(), 14.0),
        _ => el(),
    }
}

/// The one line an empty drawer shows.
fn empty(list: El, says: &str) -> El {
    list.child(row().h(ROW - 6.0).px(8.0).center_y().child(text(says.to_owned()).font(BODY).color(ink3())))
}

/// The feed: every row in one timeline, newest first. Clicking a row opens it.
fn feed(s: &Notch) -> El {
    let entries = s.timeline();
    let list = scrolling_list("feed", entries.len());
    if entries.is_empty() {
        return empty(list, "Nothing yet. Messages, agents and Shhh's answers show up here.");
    }
    let marked = s.on_feed().then(|| s.marked_at(&entries));
    entries.into_iter().enumerate().fold(list, |list, (i, entry)| {
        let Some(id) = s.id_of(entry) else { return list };
        let Some((item, on)) = feed_row(s, &id, entry) else { return list };
        let item = if on || marked == Some(i) || s.picking(&id) { item.fill(well()) } else { item };
        list.child(item.cursor(Cursor::Pointer).hover_fill(well()).on_press(move |s: &mut Notch, tx: &mut Tx| s.open_item_by(&id, tx)))
    })
}

/// One row of the feed, and whether the composer is writing to it.
fn feed_row(s: &Notch, id: &ItemId, entry: Entry) -> Option<(El, bool)> {
    let key = id.row_key();
    Some(match entry {
        Entry::Alert(j) => {
            let a = s.alerts.get(j)?;
            let fix = row().h(24.0).px(10.0).radius(12.0).center().fill(live()).child(text("Sign in again").font(META).color(INK));
            (line(key, Some(a.brand), &a.name, &a.why, fix).role("button").label(format!("Sign {} in again", a.name)), false)
        }
        Entry::Message(j) => {
            let r = s.inbox.get(j)?;
            let item = item_line(s, id, r.brand, &r.title, &r.body, r.unread, text(r.time.clone()).font(META).color(ink3()));
            (item.label(format!("Open {}", r.title)), s.to.is_reply_in(&r.thread))
        }
        Entry::Agent(j) => {
            let a = s.agents.get(j)?;
            let dot = el().size(8.0, 8.0).radius(4.0).fill(if a.busy { accent() } else { oklch(0.8, 0.15, 85.0) });
            let dot = if a.busy { dot.looping(LoopSpec::opacity(1.6, 0.0, 0.4, 1.0)) } else { dot };
            let status = row().gap(6.0).center_y().child(dot).child(text(a.status.clone()).font(META).color(ink2()));
            let item = item_line(s, id, a.brand, &a.name, &a.task, a.unread(), status);
            (item.label(format!("Open {}", a.name)), a.thread().is_some_and(|t| s.to.is_reply_in(t)))
        }
        Entry::Shhh => {
            let last = s.chat.last().map_or_else(String::new, |said| if said.mine { format!("You: {}", said.text) } else { said.text.clone() });
            let when = crate::ui::time::age(s.chat_at, shhh_core::now_unix());
            let mark = el().size(32.0, 32.0).radius(16.0).center().fill(well()).child(icon(&I_WAVE, 16.0).color(INK));
            let item = line_led(key, Some(mark), "Shhh", &last, text(when).font(META).color(ink3()));
            (item.role("button").label("Open the chat with Shhh"), false)
        }
    })
}

/// A row with actions: a dot by its title while it is unread, and under the pointer (or while it
/// asks how long to put it off) what can be done to it, in place of `meta`.
fn item_line(s: &Notch, id: &ItemId, brand: Brand, title: &str, body: &str, unread: bool, meta: El) -> El {
    let picking = s.picking(id);
    let dot = if unread { el().key("unread").role("img").label("Unread").size(7.0, 7.0).radius(3.5).fill(fresh()) } else { el() };
    let words = col()
        .grow(1.0)
        .shrink()
        .child(row().w_full().gap(6.0).center_y().child(text(title.to_owned()).font(TITLE).color(INK).truncate().shrink()).child(dot))
        .child(text(body.to_owned()).font(BODY).color(if unread { ink1() } else { ink2() }).truncate());
    let actions = row().key("over").pin(None, Some(0.0), Some(0.0), None).h(ROW).pl(12.0).pr(8.0).center_y().radius(14.0).fill(well()).child(act::strip(s, id));
    let mut item = row().key(id.row_key()).role("button").w_full().h(ROW).px(8.0).gap(12.0).center_y().radius(14.0).hover_group_pointer();
    if let Some(l) = logo(brand) {
        item = item.child(l);
    }
    item.child(words)
        .child(meta.group_opacity(if picking { 0.0 } else { 1.0 }, 0.0))
        .child(actions.group_opacity(if picking { 1.0 } else { 0.0 }, 1.0))
}

fn chat(s: &Notch) -> El {
    let mut list = drawer_list("chat");
    let shown = if s.sign_in == SignIn::Idle {
        MAX_ROWS
    } else {
        list = list.child(sign_in::card(s, INK, ink2(), well())).child(el().h(GAP));
        UNDER_SIGN_IN
    };
    if s.chat.is_empty() && s.sign_in == SignIn::Idle {
        return empty(list, if s.can_listen() { "Type or tap the mic. Answers show up here." } else { "Type a question. Answers show up here." });
    }
    let start = s.chat.len().saturating_sub(shown);
    for (i, said) in s.chat.iter().enumerate().skip(start) {
        let bubble = el()
            .max_w(OPEN_W - 120.0)
            .shrink()
            .px(12.0)
            .py(8.0)
            .radius(16.0)
            .fill(if said.mine { INK } else { well() })
            .child(text(said.text.clone()).font(BODY).color(if said.mine { BLACK } else { INK }).wrap().max_lines(2).shrink());
        let mut r = row().key(format!("said-{i}")).w_full().h(ROW).center_y();
        r = if said.mine { r.child(spacer()).child(bubble) } else { r.child(bubble).child(spacer()) };
        list = list.child(r);
    }
    list
}

macro_rules! stroke_icon {
    ($name:ident, $id:literal, $d:literal) => {
        pub(super) static $name: rune::Icon = rune::Icon {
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
stroke_icon!(I_WAVE, "notch-wave", "M4 10v4M8 7v10M12 4v16M16 7v10M20 10v4");
stroke_icon!(
    I_MIC,
    "notch-mic",
    "M12 3a3 3 0 0 1 3 3v6a3 3 0 0 1 -6 0v-6a3 3 0 0 1 3 -3zM5 11a7 7 0 0 0 14 0M12 18v3"
);
stroke_icon!(I_ARCHIVE, "notch-archive", "M4 5h16v4H4zM6 9v10h12V9M10 13h4");
stroke_icon!(I_CLOCK, "notch-clock", "M12 4a8 8 0 1 0 0 16a8 8 0 1 0 0 -16zM12 8v4l3 2");
stroke_icon!(I_READ, "notch-read", "M5 12.5l4.5 4.5L19 7.5");
stroke_icon!(I_UNREAD, "notch-unread", "M12 8a4 4 0 1 0 0 8a4 4 0 1 0 0 -8z");
stroke_icon!(I_CLOSE, "notch-close", "M7 7l10 10M17 7L7 17");
stroke_icon!(I_UP, "notch-up", "M6 15l6-6 6 6");
stroke_icon!(I_DOWN, "notch-down", "M6 9l6 6 6-6");
