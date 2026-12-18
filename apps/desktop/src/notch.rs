//! Notch mode: the composer and its drawers grow out of the MacBook's camera notch, the way
//! "Dynamic Island for Mac" apps do, instead of floating over the desktop.
//!
//! `cargo run -p shhh-app -- --notch` opens it at the top of the screen, on sample data.
//! `cargo run -p shhh-app -- --notch --snap target/notch.png --scene open` renders one state
//! headless; `--list-scenes` names them.
//!
//! The island is one black shape that always touches the top edge of the screen. At rest it is
//! exactly the notch, so it can't be seen. Hovering widens it into two wings beside the camera,
//! clicking opens the composer under the camera with its drawers below it, and the mic shrinks
//! it back to a listening pill. Every change of shape is one transition of [`Island`].

use rune::tok::TextStyle;
use rune::{
    Align, App, AppSpec, Color, Cursor, Curve, Cx, DisplayTarget, Easing, El, Key, KeyEvent, KeyPolicy,
    LoopSpec, OverlayInput, OverlayLevel, OverlayOptions, OverlayPlacement, OverlaySpec, RunOptions,
    ScreenEdge, TextEdit, Tx, WindowSpec, col, el, icon, oklch, oklcha, row, spacer, text, text_input,
};
use shhh_core::Channel;
use std::time::Duration;

use crate::ui::icons::Brand;

// ── Geometry ────────────────────────────────────────────────────────────────────────────────

/// The notch on a 14" and 16" MacBook Pro, used when the screen has none (an external display,
/// a headless render) so the island still has something to grow out of.
const FALLBACK_NOTCH: (f32, f32) = (185.0, 32.0);
/// How far each wing reaches past the camera when you hover.
const PEEK_WING: f32 = 52.0;
/// How far each wing reaches past the camera while listening.
const LISTEN_WING: f32 = 72.0;
/// The open island's width.
const OPEN_W: f32 = 560.0;
/// The composer row under the camera.
const BAR: f32 = 44.0;
/// One row in a drawer.
const ROW: f32 = 56.0;
/// The drawer tabs.
const TABS: f32 = 28.0;
const GAP: f32 = 10.0;
/// The transparent canvas the island draws in. Only the island takes clicks.
pub const SIZE: (f32, f32) = (OPEN_W + 80.0, 480.0);
/// The fake screen headless renders draw on: wide enough for a menu bar either side.
const STAGE: (f32, f32) = (1000.0, 480.0);
/// How long the pointer may be gone before an open island with nothing typed folds away.
const LEAVE_GRACE: f64 = 0.5;

/// A slight overshoot, like the island on iPhone: it lands, then settles.
const GROW: Curve = Curve::tween(0.38, Easing::cubic(0.32, 1.25, 0.5, 1.0));
const SHRINK: Curve = Curve::tween(0.24, Easing::cubic(0.4, 0.0, 0.2, 1.0));
const FADE_IN: Curve = Curve::tween(0.2, Easing::EASE_OUT);
const FADE_OUT: Curve = Curve::tween(0.08, Easing::EASE_OUT);

// ── State machine ───────────────────────────────────────────────────────────────────────────

/// What the open island shows under the composer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Drawer {
    /// What came to you.
    Inbox,
    /// Coding agents at work.
    Agents,
    /// Your conversation with Shhh.
    Chat,
}

/// Where the pointer is, while the island is open.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Pointer {
    Inside,
    /// Gone since `at` (seconds on the app clock).
    Gone { at: f64 },
}

/// The island's shape, and so what it shows.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Island {
    /// Exactly the notch: invisible.
    Rest,
    /// Wings beside the camera: what is waiting, at a glance.
    Peek,
    /// The composer under the camera, with a drawer below it when one is chosen.
    Open { drawer: Option<Drawer>, pointer: Pointer },
    /// A pill around the camera with a live waveform: Shhh is hearing you.
    Listening,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Event {
    Enter,
    Leave { now: f64 },
    Press,
    Escape,
    Mic,
    Pick(Drawer),
    Sent,
    /// A timer came due. `typing` says whether the composer holds text.
    Tick { now: f64, typing: bool },
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Effect {
    FocusInput,
    WakeAfter(f64),
    /// Listening ended: put what was heard in the composer.
    Transcribe,
}

/// The one transition function. Effects are returned for the caller to run.
pub fn step(island: &mut Island, event: Event) -> Vec<Effect> {
    use Island::*;
    let mut fx = Vec::new();
    let next = match (*island, event) {
        (Rest, Event::Enter) => Peek,
        (Peek, Event::Leave { .. }) => Rest,
        (Rest | Peek, Event::Press) => {
            fx.push(Effect::FocusInput);
            Open { drawer: Some(Drawer::Inbox), pointer: Pointer::Inside }
        }
        (Rest | Peek, Event::Mic) => Listening,
        (Open { drawer, .. }, Event::Enter) => Open { drawer, pointer: Pointer::Inside },
        (Open { drawer, .. }, Event::Leave { now }) => {
            fx.push(Effect::WakeAfter(LEAVE_GRACE));
            Open { drawer, pointer: Pointer::Gone { at: now } }
        }
        (Open { pointer: Pointer::Gone { at }, .. }, Event::Tick { now, typing: false }) if now - at >= LEAVE_GRACE => {
            Rest
        }
        (Open { drawer: Some(_), pointer }, Event::Escape) => Open { drawer: None, pointer },
        (Open { drawer: None, .. }, Event::Escape) => Rest,
        (Open { drawer, pointer }, Event::Pick(pick)) => {
            fx.push(Effect::FocusInput);
            Open { drawer: if drawer == Some(pick) { None } else { Some(pick) }, pointer }
        }
        (Open { pointer, .. }, Event::Sent) => {
            fx.push(Effect::FocusInput);
            Open { drawer: Some(Drawer::Chat), pointer }
        }
        (Open { .. }, Event::Mic) => Listening,
        (Listening, Event::Mic | Event::Press) => {
            fx.push(Effect::Transcribe);
            fx.push(Effect::FocusInput);
            Open { drawer: Some(Drawer::Chat), pointer: Pointer::Inside }
        }
        (Listening, Event::Escape) => Rest,
        (same, _) => same,
    };
    *island = next;
    fx
}

// ── Model ───────────────────────────────────────────────────────────────────────────────────

#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub channel: Channel,
    pub title: String,
    pub body: String,
    pub time: &'static str,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Agent {
    pub name: &'static str,
    pub task: &'static str,
    pub status: &'static str,
    pub busy: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Said {
    pub mine: bool,
    pub text: String,
}

pub struct Notch {
    pub island: Island,
    /// The camera housing, in points: width and height.
    pub notch: (f32, f32),
    pub input: TextEdit,
    pub inbox: Vec<Row>,
    pub agents: Vec<Agent>,
    pub chat: Vec<Said>,
    /// Shhh's demo answers, due at a time on the app clock.
    answers: Vec<(f64, String)>,
    /// Paint a menu bar and wallpaper behind the island, for headless renders.
    pub stage: bool,
    /// The width of the canvas the island is centred in.
    canvas_w: f32,
}

/// What the demo pretends it heard while listening.
const HEARD: &str = "Tell Priya I'm in for the cabin, and ask Claude Code how the tests are going";

impl Notch {
    pub fn demo(notch: (f32, f32)) -> Notch {
        Notch {
            island: Island::Rest,
            notch,
            input: TextEdit::default(),
            inbox: vec![
                Row {
                    channel: Channel::GoogleMessages,
                    title: "Priya".into(),
                    body: "Cabin weekend is the 9th–11th. Can you confirm by tonight?".into(),
                    time: "2m",
                },
                Row {
                    channel: Channel::Discord,
                    title: "Jordan · #dinner".into(),
                    body: "Thursday at 7 works, booking now".into(),
                    time: "14m",
                },
                Row {
                    channel: Channel::Email,
                    title: "GitHub".into(),
                    body: "Review requested on nvsd/shhh#5".into(),
                    time: "1h",
                },
            ],
            agents: vec![
                Agent { name: "Claude Code", task: "shhh: wire plugins into the app", status: "Running tests", busy: true },
                Agent { name: "Codex", task: "shhh-voice: Gemini Live session", status: "Waiting for you", busy: false },
            ],
            chat: Vec::new(),
            answers: Vec::new(),
            stage: false,
            canvas_w: SIZE.0,
        }
    }

    fn staged() -> Notch {
        Notch { stage: true, canvas_w: STAGE.0, ..Notch::demo(FALLBACK_NOTCH) }
    }

    fn scene(name: &str) -> Notch {
        let mut s = Notch::staged();
        s.island = match name {
            "peek" => Island::Peek,
            "open" => Island::Open { drawer: None, pointer: Pointer::Inside },
            "inbox" => Island::Open { drawer: Some(Drawer::Inbox), pointer: Pointer::Inside },
            "agents" => Island::Open { drawer: Some(Drawer::Agents), pointer: Pointer::Inside },
            "chat" => {
                s.chat.push(Said { mine: true, text: "What's left before the demo?".into() });
                s.chat.push(Said { mine: false, text: answer("What's left before the demo?") });
                Island::Open { drawer: Some(Drawer::Chat), pointer: Pointer::Inside }
            }
            "listening" => Island::Listening,
            _ => Island::Rest,
        };
        s.input.focused = matches!(s.island, Island::Open { .. });
        s
    }

    fn typing(&self) -> bool {
        !self.input.text.trim().is_empty()
    }

    /// Feed one event through the machine and run what it asks for.
    pub fn on(&mut self, event: Event, tx: &mut Tx) {
        for effect in step(&mut self.island, event) {
            match effect {
                Effect::FocusInput => tx.focus("input", false),
                Effect::WakeAfter(seconds) => tx.wake_after(Duration::from_secs_f64(seconds)),
                Effect::Transcribe => self.input.replace_text(HEARD),
            }
        }
    }

    fn send(&mut self, tx: &mut Tx) {
        let said = self.input.text.trim().to_owned();
        if said.is_empty() {
            return;
        }
        self.input.replace_text("");
        self.answers.push((tx.clock() + 0.9, answer(&said)));
        tx.wake_after(Duration::from_millis(900));
        self.chat.push(Said { mine: true, text: said });
        self.on(Event::Sent, tx);
    }

    fn key(&mut self, ev: &KeyEvent, tx: &mut Tx) -> bool {
        match ev.key {
            Key::Escape => self.on(Event::Escape, tx),
            _ => return false,
        }
        true
    }
}

/// A canned reply: the demo has no model behind it.
fn answer(said: &str) -> String {
    let lower = said.to_lowercase();
    if lower.contains("priya") {
        "Sent to Priya on Messages: \"I'm in for the cabin!\" Claude Code is on its last test file, 212 of 230 passing.".into()
    } else if lower.contains("demo") {
        "Two things: Priya wants a cabin answer tonight, and Codex is waiting on you in shhh-voice.".into()
    } else {
        format!("On it. (Notch demo: no model is connected, so this is a canned answer to \"{said}\".)")
    }
}

/// Runs Shhh's demo answers that are due. Returns whether anything changed.
pub fn poll(s: &mut Notch, clock: f64, tx: &mut Tx) -> bool {
    let mut changed = false;
    let mut i = 0;
    while i < s.answers.len() {
        if s.answers[i].0 <= clock {
            let (_, text) = s.answers.remove(i);
            s.chat.push(Said { mine: false, text });
            changed = true;
        } else {
            i += 1;
        }
    }
    if let Island::Open { pointer: Pointer::Gone { .. }, .. } = s.island {
        let before = s.island;
        let typing = s.typing();
        s.on(Event::Tick { now: clock, typing }, tx);
        changed |= s.island != before;
    }
    changed
}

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
            let rows = match drawer {
                None => 0,
                Some(Drawer::Inbox) => s.inbox.len(),
                Some(Drawer::Agents) => s.agents.len(),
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
    let input = text_input(&s.input, INPUT)
        .key("input")
        .label("Message")
        .placeholder("Ask Shhh, or tell it who to message", ink3())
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
        .child(mic)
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

fn inbox(s: &Notch) -> El {
    let mut list = drawer_list("inbox");
    for (i, r) in s.inbox.iter().enumerate() {
        list = list.child(line(
            format!("inbox-{i}"),
            icon(Brand::of(r.channel, "").mark(), 16.0),
            &r.title,
            &r.body,
            text(r.time).font(META).color(ink3()),
        ));
    }
    list
}

fn agents(s: &Notch) -> El {
    let mut list = drawer_list("agents");
    for (i, a) in s.agents.iter().enumerate() {
        let dot = el().size(8.0, 8.0).radius(4.0).fill(if a.busy { accent() } else { oklch(0.8, 0.15, 85.0) });
        let dot = if a.busy { dot.looping(LoopSpec::opacity(1.6, 0.0, 0.4, 1.0)) } else { dot };
        list = list.child(line(
            format!("agent-{i}"),
            mark(INK),
            a.name,
            a.task,
            row().gap(6.0).center_y().child(dot).child(text(a.status).font(META).color(ink2())),
        ));
    }
    list
}

fn chat(s: &Notch) -> El {
    let mut list = drawer_list("chat");
    if s.chat.is_empty() {
        return list.child(
            row().h(ROW - 6.0).px(8.0).center_y().child(
                text("Type or tap the mic. Shhh answers here.").font(BODY).color(ink3()),
            ),
        );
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

// ── Running it ──────────────────────────────────────────────────────────────────────────────

/// Notch mode as an ordinary window on a fake Mac screen: what headless renders use.
pub fn app_spec() -> AppSpec<Notch> {
    AppSpec {
        poll: Some(poll),
        scenes: &[
            ("rest", |s| *s = Notch::scene("rest")),
            ("peek", |s| *s = Notch::scene("peek")),
            ("open", |s| *s = Notch::scene("open")),
            ("inbox", |s| *s = Notch::scene("inbox")),
            ("agents", |s| *s = Notch::scene("agents")),
            ("chat", |s| *s = Notch::scene("chat")),
            ("listening", |s| *s = Notch::scene("listening")),
        ],
        ..AppSpec::new("Shhh notch", STAGE, Notch::staged, view)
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

/// Grow Shhh out of the notch on sample data. Headless flags render the fake screen instead.
pub fn run() {
    if std::env::args().any(|arg| crate::mini::HEADLESS.contains(&arg.as_str())) {
        rune::run(app_spec());
        return;
    }
    rune::run_windows_with(RunOptions { accessory: true }, |displays| {
        let (display, notch) = find_notch(displays).unwrap_or((DisplayTarget::Primary, FALLBACK_NOTCH));
        let mut app = App::new(AppSpec::new("Shhh", (1.0, 1.0), || (), |_, _| el())).windowless();
        let spec = OverlaySpec::new("Shhh notch", SIZE, view)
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
            .poll(poll);
        let handle = app.overlay(spec, Notch::demo(notch));
        handle.show();
        vec![WindowSpec::from_app("shhh-notch", app)]
    });
}
