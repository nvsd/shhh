//! Mini mode: a composer that floats above every other window, with a drawer that grows up
//! from behind it for what came to you and one that grows down for what you are doing.
//!
//! `cargo run -p shhh-app -- --mini` opens it over your desktop, on sample data.
//! `cargo run -p shhh-app -- --mini --snap target/mini.png --scene message --theme dark`
//! renders one state headless; `--list-scenes` names them.
//!
//! Invariant: the composer never moves. Both drawers are anchored 24 points behind it and
//! only their far edge travels, so a drawer opening or closing can't shift what you type in.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use rune::tok::TextStyle;
use rune::{
    Align, App, AppHandle, AppSpec, Color, Cursor, Curve, Cx, Easing, El, Icon, Key, KeyEvent,
    KeyPolicy, LoopSpec, OverlayInput, OverlayLevel, OverlayOptions, OverlayPlacement, OverlaySpec,
    RunOptions, ScreenEdge, Shadow, TextDecoration, TextEdit, Tx, WindowSpec, col, el, icon,
    oklch, oklcha, row, spacer, text, text_input,
};
use shhh_core::{Channel, ThreadId};

// ── Geometry ────────────────────────────────────────────────────────────────────────────────

/// The composer's width.
pub const WIDTH: f32 = 480.0;
/// The composer's height at one line.
pub const BAR: f32 = 48.0;
/// Clear space around the composer for its shadow.
const PAD: f32 = 28.0;
/// Room above the composer for the top drawer (messages, `/` commands, `@` people).
const TOP_ROOM: f32 = 360.0;
/// Room below the composer for short status pills.
const BOTTOM_ROOM: f32 = 92.0;
/// How far a drawer tucks behind the composer: half the composer, so its square end hides.
const TUCK: f32 = BAR / 2.0;
/// The transparent canvas mini mode draws in. Only the composer and open drawers take clicks.
pub const SIZE: (f32, f32) = (WIDTH + 2.0 * PAD, TOP_ROOM + BAR + BOTTOM_ROOM);

const OPEN: Curve = Curve::tween(0.2, Easing::cubic(0.2, 0.0, 0.0, 1.0));
const CLOSE: Curve = Curve::tween(0.15, Easing::cubic(0.4, 0.0, 1.0, 1.0));
const QUICK: Curve = Curve::tween(0.1, Easing::EASE_OUT);

// ── Model ───────────────────────────────────────────────────────────────────────────────────

/// Who the composer sends to.
#[derive(Clone, Debug, PartialEq)]
pub struct Dest {
    pub channel: Channel,
    pub name: String,
    pub sub: String,
    pub thread_id: Option<ThreadId>,
}

impl Dest {
    pub fn new(channel: Channel, name: &str, sub: &str) -> Dest {
        Dest { channel, name: name.to_owned(), sub: sub.to_owned(), thread_id: None }
    }

    pub fn thread(channel: Channel, name: &str, sub: &str, thread_id: ThreadId) -> Dest {
        Dest { channel, name: name.to_owned(), sub: sub.to_owned(), thread_id: Some(thread_id) }
    }

    pub fn ai() -> Dest {
        Dest::new(Channel::Ai, "AI", "")
    }

    pub fn is_ai(&self) -> bool {
        self.channel == Channel::Ai
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Message,
    Ai,
    Alert,
}

/// One line in the top drawer: something they said, or your reply.
#[derive(Clone, Debug, PartialEq)]
pub struct Line {
    pub text: String,
    pub mine: bool,
    /// "Sending", then "Sent", on your own lines.
    pub meta: &'static str,
}

impl Line {
    fn theirs(text: &str) -> Line {
        Line { text: text.to_owned(), mine: false, meta: "" }
    }
}

/// What the top drawer shows: a message, an AI result or an alert.
#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    pub id: u64,
    pub kind: Kind,
    pub channel: Channel,
    pub name: String,
    pub sub: String,
    pub time: &'static str,
    /// Who a reply goes to. Alerts have nobody.
    pub reply: Option<Dest>,
    pub lines: Vec<Line>,
    pub thinking: bool,
    /// What `/draft` proposes as the reply.
    pub draft: Option<String>,
    /// An alert's one action.
    pub action: Option<&'static str>,
}

/// Drawer colours, with the meanings Seven Years gives them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    Plain,
    /// What went wrong, and the fix.
    Red,
    /// Worth knowing before you send.
    Yellow,
    /// A fact about where you're typing.
    Blue,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Bottom {
    Slash,
    At,
    Status,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Glyph {
    Send,
    Close,
    Add,
    Reply,
    Hold,
    Ai,
    Alert,
    Open,
    Spinner,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Status {
    pub text: String,
    pub undo: bool,
    pub glyph: Glyph,
    pub tone: Tone,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Command {
    Hold,
    CatchUp,
    Draft,
    New,
    Open,
    Sample,
}

/// A row in the bottom drawer's list.
#[derive(Clone, Debug, PartialEq)]
pub struct Opt {
    pub key: String,
    pub label: String,
    pub sub: String,
    pub shortcut: &'static str,
    pub glyph: Option<Glyph>,
    pub channel: Option<Channel>,
    pub pick: Pick,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Pick {
    Run(Command),
    To(Dest),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sample {
    Text,
    Mention,
    Result,
    Alert,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Timer {
    Arrive(Sample),
    MarkSent(u64),
    Answer(u64),
    CaughtUp(u64),
    CloseTop(u64),
    CloseStatus(u64),
    ShowNext,
}

#[derive(Default)]
struct LiveMirror {
    seeded: bool,
    dests: Vec<Dest>,
    seen_activity: HashMap<ThreadId, u64>,
    pending_items: Vec<Item>,
}

pub struct Mini {
    pub input: TextEdit,
    /// The text is an AI draft you haven't touched: it shows in the AI colour.
    pub draft: bool,
    pub dest: Dest,
    /// You chose the destination yourself, so an arriving message must not replace it.
    pub picked: bool,
    pub top: Option<Item>,
    pub top_open: bool,
    /// What arrived while you were busy or holding, oldest first.
    pub queue: Vec<Item>,
    pub bottom: Bottom,
    pub bottom_open: bool,
    pub sel: usize,
    pub query: String,
    pub status: Option<Status>,
    /// Hold is on: nothing opens the top drawer until you turn it off.
    pub hold: bool,
    /// Sample data: a first text arrives after launch, and `/sample` sends more.
    pub demo: bool,
    /// Paint a desktop-coloured backdrop, for headless renders. The floating bar has none.
    pub stage: bool,
    /// The full window, opened by `/open`.
    pub main: Option<AppHandle<crate::State>>,
    live: Option<Arc<Mutex<LiveMirror>>>,
    last_sync: f64,
    started: bool,
    next_id: u64,
    status_seq: u64,
    sample_turn: usize,
    timers: Vec<(f64, Timer)>,
}

impl Default for Mini {
    fn default() -> Self {
        let mut input = TextEdit::default();
        input.focused = true;
        Mini {
            input,
            draft: false,
            dest: Dest::ai(),
            picked: false,
            top: None,
            top_open: false,
            queue: Vec::new(),
            bottom: Bottom::Status,
            bottom_open: false,
            sel: 0,
            query: String::new(),
            status: None,
            hold: false,
            demo: false,
            stage: false,
            main: None,
            live: None,
            last_sync: -10.0,
            started: false,
            next_id: 0,
            status_seq: 0,
            sample_turn: 0,
            timers: Vec::new(),
        }
    }
}

fn jordan() -> Dest {
    Dest::new(Channel::GoogleMessages, "Jordan Ellis", "Google Messages")
}

fn help() -> Dest {
    Dest::new(Channel::Discord, "#help", "Discord · Rune")
}

const CATCH_UP: &str = "Jordan confirmed dinner Thursday at 7. Priya needs a date for the cabin by tonight. Nothing else needs you.";

impl Mini {
    /// Mini mode on sample data.
    pub fn demo() -> Mini {
        Mini { demo: true, ..Mini::default() }
    }

    fn staged() -> Mini {
        Mini { stage: true, ..Mini::demo() }
    }

    pub fn text(&self) -> &str {
        &self.input.text
    }

    fn set_text(&mut self, text: &str) {
        self.input.replace_text(text);
    }

    fn make(&mut self, sample: Sample) -> Item {
        self.next_id += 1;
        let id = self.next_id;
        match sample {
            Sample::Text => Item {
                id,
                kind: Kind::Message,
                channel: Channel::GoogleMessages,
                name: "Jordan Ellis".into(),
                sub: "Google Messages".into(),
                time: "now",
                reply: Some(jordan()),
                lines: vec![Line::theirs("are we still doing dinner thursday?")],
                thinking: false,
                draft: Some("Yes, still on. 7 at the usual place?".into()),
                action: None,
            },
            Sample::Mention => Item {
                id,
                kind: Kind::Message,
                channel: Channel::Discord,
                name: "#help".into(),
                sub: "Discord · Rune".into(),
                time: "now",
                reply: Some(help()),
                lines: vec![Line::theirs("mika: @you does the snap flag work on Linux?")],
                thinking: false,
                draft: Some("Yes. Pass --snap out.png and it works.".into()),
                action: None,
            },
            Sample::Result => Item {
                id,
                kind: Kind::Ai,
                channel: Channel::Ai,
                name: "Catch up".into(),
                sub: String::new(),
                time: "now",
                reply: Some(Dest::ai()),
                lines: vec![Line::theirs(CATCH_UP)],
                thinking: false,
                draft: None,
                action: None,
            },
            Sample::Alert => Item {
                id,
                kind: Kind::Alert,
                channel: Channel::Email,
                name: "Work mail is signed out.".into(),
                sub: String::new(),
                time: "",
                reply: None,
                lines: Vec::new(),
                thinking: false,
                draft: None,
                action: Some("Sign in again"),
            },
        }
    }

    /// A list (commands or people) is open under the composer.
    pub fn menu_open(&self) -> bool {
        self.bottom_open && self.bottom != Bottom::Status
    }

    /// You are in the middle of something, so new arrivals wait behind the count.
    pub fn busy(&self) -> bool {
        !self.input.text.is_empty() || self.picked || self.menu_open()
    }

    /// The rows the open list shows, filtered by what you typed after `/` or `@`.
    pub fn options(&self) -> Vec<Opt> {
        let q = self.query.as_str();
        match self.bottom {
            Bottom::Slash => {
                let mut all = vec![
                    ("hold", "Hold", "Keep everything back until 8:00 AM", "⌘⇧H", Glyph::Hold, Command::Hold),
                    ("catchup", "Catch up", "AI sums up what you missed", "", Glyph::Ai, Command::CatchUp),
                    ("draft", "Draft a reply", "AI writes, you send", "⌘J", Glyph::Ai, Command::Draft),
                    ("new", "New message", "Pick who it goes to", "⌘N", Glyph::Add, Command::New),
                    ("open", "Open Shhh", "The full window", "⌘O", Glyph::Open, Command::Open),
                ];
                if self.demo {
                    all.push(("sample", "Sample", "Something arrives: a text, a mention, a result, an alert", "", Glyph::Reply, Command::Sample));
                }
                all.into_iter()
                    .filter(|(id, label, ..)| id.starts_with(q) || label.to_lowercase().contains(q))
                    .map(|(id, label, sub, shortcut, glyph, cmd)| Opt {
                        key: format!("opt-{id}"),
                        label: label.to_owned(),
                        sub: sub.to_owned(),
                        shortcut,
                        glyph: Some(glyph),
                        channel: None,
                        pick: Pick::Run(cmd),
                    })
                    .collect()
            }
            Bottom::At => {
                if !self.demo
                    && let Some(live) = &self.live
                {
                    let mut list: Vec<Dest> = live
                        .lock()
                        .unwrap()
                        .dests
                        .iter()
                        .filter(|d| {
                            q.is_empty()
                                || d.name.to_lowercase().contains(q)
                                || d.sub.to_lowercase().contains(q)
                        })
                        .take(8)
                        .cloned()
                        .collect();
                    if q.is_empty() || "ai".contains(q) {
                        list.push(Dest::ai());
                    }
                    return list
                        .into_iter()
                        .enumerate()
                        .map(|(i, dest)| {
                            let sub = if dest.is_ai() && dest.thread_id.is_none() {
                                "Ask anything".to_owned()
                            } else {
                                dest.sub.clone()
                            };
                            Opt {
                                key: format!("opt-live-{i}"),
                                label: dest.name.clone(),
                                sub,
                                shortcut: "",
                                glyph: (dest.is_ai() && dest.thread_id.is_none()).then_some(Glyph::Ai),
                                channel: (!(dest.is_ai() && dest.thread_id.is_none())).then_some(dest.channel),
                                pick: Pick::To(dest),
                            }
                        })
                        .collect();
                }
                let people = [
                    ("jordan", "Text · (555) 013-2290", jordan()),
                    ("family", "Text · Mom, Dad, Riley", Dest::new(Channel::GoogleMessages, "Family", "Google Messages")),
                    ("help", "Discord · Rune", help()),
                    ("priya", "Email · work", Dest::new(Channel::Email, "Priya Raman", "Email · work")),
                    ("ai", "Ask anything", Dest::ai()),
                ];
                people
                    .into_iter()
                    .filter(|(_, _, dest)| dest.name.to_lowercase().contains(q))
                    .map(|(id, sub, dest)| Opt {
                        key: format!("opt-{id}"),
                        label: dest.name.clone(),
                        sub: sub.to_owned(),
                        shortcut: "",
                        glyph: dest.is_ai().then_some(Glyph::Ai),
                        channel: (!dest.is_ai()).then_some(dest.channel),
                        pick: Pick::To(dest),
                    })
                    .collect()
            }
            Bottom::Status => Vec::new(),
        }
    }

    fn later(&mut self, tx: &mut Tx, seconds: f64, timer: Timer) {
        let due = tx.clock() + seconds;
        self.timers.push((due, timer));
        tx.wake_after(Duration::from_secs_f64(seconds));
    }

    /// Something arrived. It opens the top drawer, unless you are busy, holding, or already
    /// looking at something: then it waits behind the count.
    pub fn incoming(&mut self, item: Item) {
        if self.hold || self.top_open || self.busy() {
            self.queue.push(item);
        } else {
            self.show(item);
        }
    }

    fn show(&mut self, item: Item) {
        if let Some(reply) = &item.reply {
            self.dest = reply.clone();
        }
        self.top = Some(item);
        self.top_open = true;
    }

    /// Later: close the top drawer and go back to AI. The next one waiting follows.
    pub fn dismiss(&mut self, tx: &mut Tx) {
        self.top_open = false;
        self.dest = Dest::ai();
        self.picked = false;
        self.later(tx, 0.38, Timer::ShowNext);
    }

    /// Show the oldest one waiting.
    pub fn next(&mut self) {
        if self.queue.is_empty() {
            return;
        }
        let item = self.queue.remove(0);
        self.show(item);
    }

    /// The text changed under your hands: open the right list for `/` and `@`.
    pub fn typed(&mut self) {
        self.draft = false;
        self.sel = 0;
        let v = self.input.text.as_str();
        let found = if let Some(rest) = v.strip_prefix('/') {
            Some((Bottom::Slash, rest.to_lowercase()))
        } else {
            at_query(v).map(|q| (Bottom::At, q.to_lowercase()))
        };
        match found {
            Some((bottom, query)) => {
                self.bottom = bottom;
                self.query = query;
                self.bottom_open = true;
            }
            None => {
                self.query.clear();
                if self.bottom != Bottom::Status {
                    self.bottom_open = false;
                }
            }
        }
    }

    /// Keys the composer takes before the text field does.
    pub fn key(&mut self, ev: &KeyEvent, tx: &mut Tx) -> bool {
        let count = self.options().len();
        if let Some(by) = crate::ctrl_np(ev)
            && self.menu_open()
            && count > 0
        {
            self.sel = (self.sel + count).wrapping_add_signed(by as isize) % count;
            return true;
        }
        match ev.key {
            Key::Down if self.menu_open() && count > 0 => self.sel = (self.sel + 1) % count,
            Key::Up if self.menu_open() && count > 0 => self.sel = (self.sel + count - 1) % count,
            Key::Tab if self.menu_open() => self.pick(self.sel, tx),
            Key::Escape => self.escape(tx),
            _ => return false,
        }
        true
    }

    /// Escape backs out one step at a time: the list, then what you typed, then the drawer.
    pub fn escape(&mut self, tx: &mut Tx) {
        if self.bottom_open {
            self.bottom_open = false;
            if self.bottom == Bottom::Slash {
                self.set_text("");
            }
        } else if !self.input.text.is_empty() || self.picked {
            self.set_text("");
            self.draft = false;
            self.picked = false;
            self.dest = match &self.top {
                Some(Item { reply: Some(reply), .. }) if self.top_open => reply.clone(),
                _ => Dest::ai(),
            };
        } else if self.top_open {
            self.dismiss(tx);
            return;
        }
        self.later(tx, 0.4, Timer::ShowNext);
    }

    /// Enter picks from an open list, and sends otherwise.
    pub fn enter(&mut self, tx: &mut Tx) {
        if self.menu_open() {
            self.pick(self.sel, tx);
        } else {
            self.send(tx);
        }
    }

    pub fn pick(&mut self, index: usize, tx: &mut Tx) {
        let Some(opt) = self.options().into_iter().nth(index) else { return };
        match opt.pick {
            Pick::Run(cmd) => self.run(cmd, tx),
            Pick::To(dest) => {
                let kept = match self.input.text.rfind('@') {
                    Some(at) => self.input.text[..at].to_owned(),
                    None => String::new(),
                };
                self.set_text(&kept);
                self.dest = dest;
                self.picked = true;
                self.bottom_open = false;
            }
        }
    }

    fn say(&mut self, tx: &mut Tx, text: &str, undo: bool, glyph: Glyph, tone: Tone) {
        self.set_text("");
        self.draft = false;
        self.status = Some(Status { text: text.to_owned(), undo, glyph, tone });
        self.bottom = Bottom::Status;
        self.bottom_open = true;
        self.status_seq += 1;
        self.later(tx, 2.8, Timer::CloseStatus(self.status_seq));
    }

    pub fn run(&mut self, cmd: Command, tx: &mut Tx) {
        match cmd {
            Command::Hold => {
                self.hold = !self.hold;
                if self.hold {
                    self.say(tx, "Holding until 8:00 AM. Messages wait here.", true, Glyph::Hold, Tone::Blue);
                } else {
                    self.say(tx, "Hold is off.", false, Glyph::Hold, Tone::Plain);
                    self.later(tx, 0.3, Timer::ShowNext);
                }
            }
            Command::CatchUp => {
                let mut item = self.make(Sample::Result);
                item.lines.clear();
                item.thinking = true;
                let id = item.id;
                self.set_text("");
                self.bottom_open = false;
                self.show(item);
                self.later(tx, 1.2, Timer::CaughtUp(id));
            }
            Command::Draft => {
                let draft = match &self.top {
                    Some(item) if self.top_open && item.kind == Kind::Message => {
                        Some((item.draft.clone().unwrap_or_else(|| "Sounds good.".into()), item.reply.clone()))
                    }
                    _ => None,
                };
                match draft {
                    Some((text, reply)) => {
                        self.set_text(&text);
                        self.draft = true;
                        self.bottom_open = false;
                        if let Some(reply) = reply {
                            self.dest = reply;
                        }
                    }
                    None => self.say(tx, "Nothing to reply to yet.", false, Glyph::Alert, Tone::Yellow),
                }
            }
            Command::New => {
                self.set_text("@");
                self.draft = false;
                self.bottom = Bottom::At;
                self.bottom_open = true;
                self.query.clear();
                self.sel = 0;
            }
            Command::Open => {
                if let Some(main) = &self.main {
                    main.open();
                    main.focus();
                }
                self.say(tx, "Opening the full window.", false, Glyph::Open, Tone::Plain);
            }
            Command::Sample => {
                let order = [Sample::Mention, Sample::Result, Sample::Alert, Sample::Text];
                let sample = order[self.sample_turn % order.len()];
                self.sample_turn += 1;
                self.set_text("");
                self.bottom_open = false;
                self.later(tx, 0.6, Timer::Arrive(sample));
            }
        }
    }

    /// Send what you typed to the destination. Your line joins the top drawer.
    pub fn send(&mut self, tx: &mut Tx) {
        let body = self.input.text.trim().to_owned();
        if body.is_empty() {
            return;
        }
        let sent_live = if !self.demo
            && let Some(main) = self.main.clone()
        {
            if let Some(tid) = self.dest.thread_id.clone() {
                let text = body.clone();
                main.update(move |state, stx| {
                    state.select(tid);
                    let n = text.len();
                    state.draft.text = text;
                    state.draft.anchor = n;
                    state.draft.focus = n;
                    state.send(stx);
                });
                true
            } else if self.dest.is_ai() {
                let text = body.clone();
                let main_open = main.clone();
                main.update(move |state, stx| {
                    if let Some(acc) = state
                        .accounts
                        .iter()
                        .find(|a| a.channel == Channel::Ai && crate::model::chat_name(&a.id).is_some())
                        .map(|a| a.id.clone())
                    {
                        state.new_chat(acc, text, stx);
                        main_open.open();
                        main_open.focus();
                    }
                });
                true
            } else {
                false
            }
        } else {
            false
        };
        let ai = self.dest.is_ai() && self.dest.thread_id.is_none();
        let mine = Line { text: body, mine: true, meta: if ai { "" } else { "Sending" } };
        let same = match &self.top {
            Some(item) => self.top_open && item.kind != Kind::Alert && item.reply.as_ref() == Some(&self.dest),
            None => false,
        };
        let item = match self.top.take() {
            Some(mut item) if same => {
                item.lines.push(mine);
                let extra = item.lines.len().saturating_sub(2);
                item.lines.drain(..extra);
                item.thinking = ai;
                item
            }
            _ => {
                self.next_id += 1;
                Item {
                    id: self.next_id,
                    kind: if ai { Kind::Ai } else { Kind::Message },
                    channel: self.dest.channel,
                    name: self.dest.name.clone(),
                    sub: self.dest.sub.clone(),
                    time: "now",
                    reply: Some(self.dest.clone()),
                    lines: vec![mine],
                    thinking: ai,
                    draft: None,
                    action: None,
                }
            }
        };
        let id = item.id;
        self.set_text("");
        self.draft = false;
        self.picked = false;
        self.bottom_open = false;
        self.top = Some(item);
        self.top_open = true;
        if ai && !sent_live {
            self.later(tx, 1.1, Timer::Answer(id));
        } else {
            self.later(tx, 0.6, Timer::MarkSent(id));
            self.later(tx, 2.8, Timer::CloseTop(id));
        }
    }

    fn fire(&mut self, timer: Timer, tx: &mut Tx) {
        match timer {
            Timer::Arrive(sample) => {
                let item = self.make(sample);
                self.incoming(item);
            }
            Timer::MarkSent(id) => {
                if let Some(item) = self.top.as_mut().filter(|item| item.id == id) {
                    for line in item.lines.iter_mut().filter(|line| line.meta == "Sending") {
                        line.meta = "Sent";
                    }
                }
            }
            Timer::Answer(id) => {
                if let Some(item) = self.top.as_mut().filter(|item| item.id == id) {
                    item.thinking = false;
                    item.lines.push(Line::theirs("A sample answer. Mini mode isn't connected to your AI yet."));
                    let extra = item.lines.len().saturating_sub(2);
                    item.lines.drain(..extra);
                }
            }
            Timer::CaughtUp(id) => {
                if let Some(item) = self.top.as_mut().filter(|item| item.id == id) {
                    item.thinking = false;
                    item.lines = vec![Line::theirs(CATCH_UP)];
                }
            }
            Timer::CloseTop(id) => {
                let showing = self.top.as_ref().is_some_and(|item| item.id == id);
                if self.top_open && showing && self.input.text.is_empty() {
                    self.dismiss(tx);
                }
            }
            Timer::CloseStatus(seq) => {
                if self.bottom == Bottom::Status && self.status_seq == seq {
                    self.bottom_open = false;
                }
            }
            Timer::ShowNext => {
                if !self.hold && !self.top_open && !self.busy() {
                    self.next();
                }
            }
        }
    }

    fn scene(name: &str) -> Mini {
        let mut s = Mini::staged();
        s.started = true;
        let mut text_item = s.make(Sample::Text);
        let mention = s.make(Sample::Mention);
        match name {
            "message" => {
                s.show(text_item);
                s.queue.push(mention);
            }
            "replied" => {
                text_item.lines.push(Line { text: "yes! 7 at the usual place?".into(), mine: true, meta: "Sent" });
                s.show(text_item);
            }
            "draft" => {
                let draft = text_item.draft.clone().unwrap_or_default();
                s.show(text_item);
                s.set_text(&draft);
                s.draft = true;
            }
            "slash" => {
                s.set_text("/");
                s.typed();
            }
            "at" => {
                s.set_text("@");
                s.typed();
            }
            "both" => {
                s.show(mention);
                s.set_text("/dr");
                s.typed();
            }
            "ai" => {
                let result = s.make(Sample::Result);
                s.show(result);
                s.dest = Dest::ai();
            }
            "alert" => {
                let alert = s.make(Sample::Alert);
                s.show(alert);
            }
            "hold" => {
                s.hold = true;
                s.queue = vec![text_item, mention];
                s.status = Some(Status {
                    text: "Holding until 8:00 AM. Messages wait here.".into(),
                    undo: true,
                    glyph: Glyph::Hold,
                    tone: Tone::Blue,
                });
                s.bottom = Bottom::Status;
                s.bottom_open = true;
            }
            _ => {}
        }
        s
    }
}

/// The `@query` being typed at the end of `text`, if any: an `@` at the start or after a
/// space, with no space after it.
fn at_query(text: &str) -> Option<&str> {
    let at = text.rfind('@')?;
    let before_ok = text[..at].chars().next_back().is_none_or(char::is_whitespace);
    let rest = &text[at + 1..];
    (before_ok && !rest.contains(char::is_whitespace)).then_some(rest)
}

/// Runs the timers that are due. Returns whether anything changed.
pub fn poll(s: &mut Mini, clock: f64, tx: &mut Tx) -> bool {
    let mut changed = false;
    if s.demo && !s.started {
        s.started = true;
        s.later(tx, 1.4, Timer::Arrive(Sample::Text));
    }
    if !s.demo
        && let (Some(main), Some(live)) = (s.main.clone(), s.live.clone())
    {
        let pending: Vec<Item> = {
            let mut m = live.lock().unwrap();
            std::mem::take(&mut m.pending_items)
        };
        for mut item in pending {
            s.next_id += 1;
            item.id = s.next_id;
            s.incoming(item);
            changed = true;
        }
        if clock - s.last_sync >= 1.5 {
            s.last_sync = clock;
            let mirror = live.clone();
            main.update(move |state, _| {
                let mut m = mirror.lock().unwrap();
                let mut threads: Vec<_> = state
                    .convos
                    .iter()
                    .filter(|t| !t.archived)
                    .collect();
                threads.sort_by(|a, b| b.last_activity.cmp(&a.last_activity));

                m.dests = threads
                    .iter()
                    .take(40)
                    .map(|t| {
                        let sub = if !t.subtitle.is_empty() {
                            t.subtitle.clone()
                        } else {
                            crate::ui::icons::Brand::of(t.channel, t.account.as_str()).name().to_owned()
                        };
                        Dest::thread(t.channel, &t.title, &sub, t.id.clone())
                    })
                    .collect();

                if !m.seeded {
                    if !threads.is_empty() {
                        for t in &threads {
                            m.seen_activity.insert(t.id.clone(), t.last_activity);
                        }
                        m.seeded = true;
                    }
                    return;
                }

                for t in threads.iter().take(20) {
                    let prev = m.seen_activity.insert(t.id.clone(), t.last_activity);
                    let is_new = prev.is_none_or(|p| t.last_activity > p);
                    if is_new && t.unread > 0 && !t.preview_from_me && !t.preview.trim().is_empty() {
                        let sub = if !t.subtitle.is_empty() {
                            t.subtitle.clone()
                        } else {
                            crate::ui::icons::Brand::of(t.channel, t.account.as_str()).name().to_owned()
                        };
                        let dest = Dest::thread(t.channel, &t.title, &sub, t.id.clone());
                        m.pending_items.push(Item {
                            id: 0,
                            kind: if t.channel == Channel::Ai { Kind::Ai } else { Kind::Message },
                            channel: t.channel,
                            name: t.title.clone(),
                            sub,
                            time: "now",
                            reply: Some(dest),
                            lines: vec![Line::theirs(&t.preview)],
                            thinking: false,
                            draft: None,
                            action: None,
                        });
                    }
                }
            });
            tx.wake_after(Duration::from_millis(1600));
        }
    }
    loop {
        let due = s.timers.iter().position(|(due, _)| *due <= clock + 1e-6);
        let Some(index) = due else { break };
        let (_, timer) = s.timers.remove(index);
        s.fire(timer, tx);
        changed = true;
    }
    if changed {
        // Nothing the person did caused this change, and it should still grow in.
        tx.animated();
    }
    changed
}

// ── Look: the Seven Years composer and its drawers ──────────────────────────────────────────

struct Look {
    ink: Color,
    ink2: Color,
    ink3: Color,
    on_ink: Color,
    stage: Color,
    composer: Color,
    tray: Color,
    line: Color,
    hover: Color,
    active: Color,
    ai: Color,
    unread: Color,
    red: Color,
    yellow: Color,
    blue: Color,
    tint: f32,
    shadows: [Shadow; 2],
    dark: bool,
}

fn encode(v: f32) -> f32 {
    if v <= 0.003_130_8 { 12.92 * v } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 }
}

fn decode(v: f32) -> f32 {
    if v <= 0.040_45 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
}

/// `top` painted over an opaque `base`, blended the way CSS blends (in encoded sRGB).
fn over(top: Color, base: Color) -> Color {
    let mix = |t: f32, b: f32| decode(encode(t) * top.a + encode(b) * (1.0 - top.a));
    Color { r: mix(top.r, base.r), g: mix(top.g, base.g), b: mix(top.b, base.b), a: 1.0 }
}

fn shadow(y: f32, blur: f32, alpha: f32) -> Shadow {
    Shadow { x: 0.0, y, blur, spread: 0.0, color: Color::BLACK.alpha(alpha), inset: false }
}

fn look(dark: bool) -> Look {
    if dark {
        let surface = oklch(0.177, 0.007, 258.37);
        Look {
            ink: oklch(0.99, 0.0, 0.0),
            ink2: oklcha(0.99, 0.0, 0.0, 0.72),
            ink3: oklcha(0.99, 0.0, 0.0, 0.58),
            on_ink: surface,
            stage: oklch(0.401, 0.006, 258.34),
            composer: over(oklcha(0.284, 0.006, 258.36, 0.8), surface),
            tray: over(oklcha(0.93, 0.003, 247.86, 0.1), surface),
            line: oklcha(0.93, 0.003, 247.86, 0.15),
            hover: oklcha(0.93, 0.003, 247.86, 0.04),
            active: oklcha(0.93, 0.003, 247.86, 0.1),
            ai: oklch(0.594, 0.245, 294.11),
            unread: oklch(0.653, 0.258, 355.57),
            red: oklch(0.635, 0.242, 23.73),
            yellow: oklch(0.707, 0.174, 63.99),
            blue: oklch(0.619, 0.206, 255.51),
            tint: 0.18,
            shadows: [shadow(1.0, 2.0, 0.30), shadow(14.0, 36.0, 0.40)],
            dark,
        }
    } else {
        let surface = oklch(0.97, 0.003, 264.54);
        Look {
            ink: oklch(0.206, 0.0, 0.0),
            ink2: oklcha(0.206, 0.0, 0.0, 0.72),
            ink3: oklcha(0.206, 0.0, 0.0, 0.62),
            on_ink: oklch(1.0, 0.0, 0.0),
            stage: oklch(0.8, 0.007, 255.48),
            composer: over(oklcha(0.991, 0.002, 247.84, 0.8), surface),
            tray: over(oklcha(0.121, 0.004, 245.47, 0.08), surface),
            line: oklcha(0.121, 0.004, 245.47, 0.15),
            hover: oklcha(0.121, 0.004, 245.47, 0.04),
            active: oklcha(0.121, 0.004, 245.47, 0.08),
            ai: oklch(0.549, 0.228, 294.32),
            unread: oklch(0.6, 0.244, 355.79),
            red: oklch(0.584, 0.235, 23.74),
            yellow: oklch(0.668, 0.164, 64.33),
            blue: oklch(0.589, 0.209, 255.49),
            tint: 0.12,
            shadows: [shadow(1.0, 2.0, 0.06), shadow(10.0, 28.0, 0.08)],
            dark,
        }
    }
}

impl Look {
    fn surface(&self) -> Color {
        if self.dark { oklch(0.177, 0.007, 258.37) } else { oklch(0.97, 0.003, 264.54) }
    }

    /// A drawer's fill and the colour of its text, icon and link.
    fn tone(&self, tone: Tone) -> (Color, Option<Color>) {
        let tinted = |c: Color| (over(c.alpha(self.tint), self.surface()), Some(c));
        match tone {
            Tone::Plain => (self.tray, None),
            Tone::Red => tinted(self.red),
            Tone::Yellow => tinted(self.yellow),
            Tone::Blue => tinted(self.blue),
        }
    }

    fn channel(&self, channel: Channel) -> Color {
        let hex = |light: u32, dark: u32| {
            let v = if self.dark { dark } else { light };
            let part = |shift: u32| decode(((v >> shift) & 0xff) as f32 / 255.0);
            Color { r: part(16), g: part(8), b: part(0), a: 1.0 }
        };
        match channel {
            Channel::GoogleMessages => hex(0x1A73E8, 0x8AB4F8),
            Channel::GoogleFi => hex(0x188038, 0x81C995),
            Channel::Discord => hex(0x5865F2, 0x949CF7),
            Channel::Email => hex(0xEA4335, 0xF28B82),
            Channel::Ai => self.ai,
            Channel::Other => self.ink3,
        }
    }
}

const ROW_TITLE: TextStyle = TextStyle::new(14.0, 400.0).lh(20.0);
const ROW_TITLE_STRONG: TextStyle = TextStyle::new(14.0, 500.0).lh(20.0);
const META: TextStyle = TextStyle::new(12.0, 400.0).lh(16.0);
const META_STRONG: TextStyle = TextStyle::new(12.0, 500.0).lh(16.0);
const MESSAGE: TextStyle = TextStyle::new(15.0, 400.0).lh(24.0);
const BODY_STRONG: TextStyle = TextStyle::new(13.0, 500.0).lh(18.0);
const CAPTION_STRONG: TextStyle = TextStyle::new(11.0, 600.0).lh(16.0).features("'tnum' 1");
const SHORTCUT: TextStyle = TextStyle::new(11.0, 400.0).lh(16.0).mono();

// Seven Years icons: a 24 box, 1.6 stroke, round caps and joins.
macro_rules! stroke_icon {
    ($name:ident, $id:literal, $d:literal) => {
        static $name: Icon = Icon {
            name: $id,
            view: 24.0,
            body: concat!(
                r#"<path d=""#,
                $d,
                r#"" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round"/>"#
            ),
        };
    };
}

macro_rules! fill_icon {
    ($name:ident, $id:literal, $d:literal) => {
        static $name: Icon = Icon {
            name: $id,
            view: 24.0,
            body: concat!(r#"<path d=""#, $d, r#"" fill="currentColor"/>"#),
        };
    };
}

stroke_icon!(I_SEND, "mini-send", "M12 19V5M5 12l7-7 7 7");
stroke_icon!(I_CLOSE, "mini-close", "M7 7l10 10M17 7 7 17");
stroke_icon!(I_ADD, "mini-add", "M12 5v14M5 12h14");
stroke_icon!(I_REPLY, "mini-reply", "M9 14 4 9l5-5M4 9h10a6 6 0 0 1 6 6v3");
stroke_icon!(I_HOLD, "mini-hold", "M9 6v12M15 6v12");
stroke_icon!(
    I_AI,
    "mini-ai",
    "M12 8V4H8M8 8h8a2 2 0 0 1 2 2v8a2 2 0 0 1 -2 2h-8a2 2 0 0 1 -2 -2v-8a2 2 0 0 1 2 -2zM2 14h2M20 14h2M15 13v2M9 13v2"
);
stroke_icon!(I_ALERT, "mini-alert", "M12 2a10 10 0 1 0 0 20 10 10 0 0 0 0-20ZM12 8v4M12 16h.01");
stroke_icon!(I_OPEN, "mini-open", "M7 7h10v10M7 17 17 7");
stroke_icon!(I_SPINNER, "mini-spinner", "M12 4a8 8 0 0 1 8 8");
stroke_icon!(I_GRIP, "mini-grip", "M9 6h.01M9 12h.01M9 18h.01M15 6h.01M15 12h.01M15 18h.01");
static L_FI: Icon = Icon {
    name: "mini-fi",
    view: 24.0,
    body: r##"<g transform="translate(-7.596 -7.596) scale(0.2613)"><path d="M100.5 32.9h-51c-6.7 0-12.2 5.5-12.2 12.2s5.5 12.2 12.2 12.2h51z" fill="#4caf50"/><circle cx="100.5" cy="45.1" r="12.2" fill="#2e7d32"/><path d="M69.5 63.9h-20v24.4h19.9c6.7 0 12.2-5.5 12.2-12.2s-5.4-12.2-12.1-12.2" fill="#fbc02d"/><path d="M37.3 104.9c0 6.7 5.5 12.2 12.2 12.2s12.2-5.5 12.2-12.2V76.1H37.3z" fill="#e53935"/><path d="M49.5 63.9c-6.7 0-12.2 5.5-12.2 12.2s5.5 12.2 12.2 12.2h12.2V76.1c0-6.7-5.5-12.2-12.2-12.2" fill="#fa7b17"/><path d="M112.7 76.1c0-6.7-5.5-12.2-12.2-12.2s-12.2 5.5-12.2 12.2v28.8c0 6.7 5.5 12.2 12.2 12.2s12.2-5.5 12.2-12.2z" fill="#1e88e5"/></g>"##,
};
// Official brand kit marks.
static L_MESSAGES: Icon = Icon {
    name: "mini-messages",
    view: 24.0,
    body: r##"<g transform="scale(0.046875)"><path d="M156.4 329.1C69.9 329.1 0 255.4 0 164.6S69.9 0 156.4 0h162.7c86.4 0 156.4 73.8 156.4 164.6s-69.9 164.6-156.4 164.6z" fill="#86a9ff"/><path d="M261.8 395.6V496c0 8.7-7 16-15.5 16-4.1 0-8.1-1.7-10.9-4.7L83 350.2c-29.9-30.5-46.4-72.3-46.4-115.6 0-89.1 69.9-161.4 156.4-161.4h162.7c86.4 0 156.4 72.4 156.4 161.4S442.1 396 355.6 396h-93.8z" fill="#578cff"/><path d="M155.6 329.1h163.1c86.6 0 156.7-75.5 156.7-168.4 0-11-1.1-21.6-2.8-32.2-28.5-34.1-70.1-55.4-116.2-55.4H193.3c-86.6 0-156.7 75.5-156.7 168.4 0 11 1.1 21.6 2.8 31.9 28.5 34.1 70.1 55.7 116.2 55.7" fill="#0057cc"/></g>"##,
};
fill_icon!(
    L_DISCORD,
    "mini-discord",
    "M20.317 4.3698a19.7913 19.7913 0 00-4.8851-1.5152.0741.0741 0 00-.0785.0371c-.211.3753-.4447.8648-.6083 1.2495-1.8447-.2762-3.68-.2762-5.4868 0-.1636-.3933-.4058-.8742-.6177-1.2495a.077.077 0 00-.0785-.037 19.7363 19.7363 0 00-4.8852 1.515.0699.0699 0 00-.0321.0277C.5334 9.0458-.319 13.5799.0992 18.0578a.0824.0824 0 00.0312.0561c2.0528 1.5076 4.0413 2.4228 5.9929 3.0294a.0777.0777 0 00.0842-.0276c.4616-.6304.8731-1.2952 1.226-1.9942a.076.076 0 00-.0416-.1057c-.6528-.2476-1.2743-.5495-1.8722-.8923a.077.077 0 01-.0076-.1277c.1258-.0943.2517-.1923.3718-.2914a.0743.0743 0 01.0776-.0105c3.9278 1.7933 8.18 1.7933 12.0614 0a.0739.0739 0 01.0785.0095c.1202.099.246.1981.3728.2924a.077.077 0 01-.0066.1276 12.2986 12.2986 0 01-1.873.8914.0766.0766 0 00-.0407.1067c.3604.698.7719 1.3628 1.225 1.9932a.076.076 0 00.0842.0286c1.961-.6067 3.9495-1.5219 6.0023-3.0294a.077.077 0 00.0313-.0552c.5004-5.177-.8382-9.6739-3.5485-13.6604a.061.061 0 00-.0312-.0286zM8.02 15.3312c-1.1825 0-2.1569-1.0857-2.1569-2.419 0-1.3332.9555-2.4189 2.157-2.4189 1.2108 0 2.1757 1.0952 2.1568 2.419 0 1.3332-.9555 2.4189-2.1569 2.4189zm7.9748 0c-1.1825 0-2.1569-1.0857-2.1569-2.419 0-1.3332.9554-2.4189 2.1569-2.4189 1.2108 0 2.1757 1.0952 2.1568 2.419 0 1.3332-.946 2.4189-2.1568 2.4189Z"
);
static L_MAIL: Icon = Icon {
    name: "mini-mail",
    view: 24.0,
    body: r##"<g transform="scale(0.046875)"><path d="M34.9 448h81.5V250.2L0 163v250.2C0 432.5 15.7 448 34.9 448" fill="#4285f4"/><path d="M395.6 448h81.5c19.3 0 34.9-15.7 34.9-34.9V163l-116.4 87.3" fill="#34a853"/><path d="M395.6 99v151.3L512 163v-46.5c0-43.2-49.3-67.8-83.8-41.9" fill="#fbbc04"/><path d="M116.4 250.2V99L256 203.7 395.6 99v151.3L256 355" fill="#ea4335"/><path d="M0 116.4V163l116.4 87.3V99L83.8 74.5C49.2 48.6 0 73.2 0 116.4" fill="#c5221f"/></g>"##,
};

fn glyph(g: Glyph, color: Color) -> El {
    let source = match g {
        Glyph::Send => &I_SEND,
        Glyph::Close => &I_CLOSE,
        Glyph::Add => &I_ADD,
        Glyph::Reply => &I_REPLY,
        Glyph::Hold => &I_HOLD,
        Glyph::Ai => &I_AI,
        Glyph::Alert => &I_ALERT,
        Glyph::Open => &I_OPEN,
        Glyph::Spinner => &I_SPINNER,
    };
    icon(source, 16.0).color(color)
}

fn logo(channel: Channel, k: &Look) -> El {
    let source = match channel {
        Channel::GoogleMessages => &L_MESSAGES,
        Channel::GoogleFi => &L_FI,
        Channel::Discord => &L_DISCORD,
        Channel::Email => &L_MAIL,
        Channel::Ai | Channel::Other => &I_AI,
    };
    icon(source, 16.0).color(k.channel(channel))
}

fn focus_input(_: &mut Mini, tx: &mut Tx) {
    tx.focus("input", false);
}

/// A Seven Years link button, size 24: underlined text in the drawer's colour.
fn link(key: &'static str, label: &'static str, color: Color) -> El {
    row().key(key).role("button").label(label).h(24.0).center_y().cursor(Cursor::Pointer).child(
        text(label)
            .font(META_STRONG)
            .color(color)
            .text_decoration(TextDecoration::underline(0..label.len())),
    )
}

/// A Seven Years icon button: round, `size` points across.
fn icon_button(key: &'static str, label: &'static str, g: Glyph, size: f32, ink: Color, k: &Look) -> El {
    el().key(key)
        .role("button")
        .label(label)
        .size(size, size)
        .radius(size / 2.0)
        .center()
        .cursor(Cursor::Pointer)
        .hover_fill(k.hover)
        .press_fill(k.active)
        .child(glyph(g, ink))
}

fn option_row(opt: &Opt, index: usize, active: bool, first: bool, k: &Look) -> El {
    let lead = match (opt.glyph, opt.channel) {
        (Some(g), _) => glyph(g, if g == Glyph::Ai { k.ai } else { k.ink2 }),
        (None, Some(channel)) => logo(channel, k),
        (None, None) => el().size(16.0, 16.0),
    };
    let mut r = row()
        .key(opt.key.clone())
        .role("option")
        .label(opt.label.clone())
        .w_full()
        .h(40.0)
        .pl(12.0)
        .pr(8.0)
        .gap(8.0)
        .center_y()
        .corners(if first { [20.0, 20.0, 12.0, 12.0] } else { [12.0; 4] })
        .cursor(Cursor::Pointer)
        .child(lead)
        .child(text(opt.label.clone()).font(ROW_TITLE_STRONG).color(k.ink))
        .child(text(opt.sub.clone()).font(META).color(k.ink3).truncate().grow(1.0).shrink());
    r = if active { r.fill(k.active) } else { r.hover_fill(k.hover) };
    if !opt.shortcut.is_empty() {
        r = r.child(text(opt.shortcut).font(SHORTCUT).color(k.ink3));
    }
    r.on_press(move |s: &mut Mini, tx: &mut Tx| {
        s.pick(index, tx);
        tx.focus("input", false);
    })
}

fn top_drawer(s: &Mini, k: &Look) -> El {
    let menu = s.menu_open();
    let msg_open = s.top_open && s.top.is_some();
    let open = menu || msg_open;
    let alert = !menu && s.top.as_ref().is_some_and(|item| item.kind == Kind::Alert);
    let (fill, colored) = k.tone(if alert { Tone::Red } else { Tone::Plain });
    let ink = colored.unwrap_or(k.ink);

    let body = if menu {
        let options = s.options();
        let count = options.len();
        let mut list = col().key("top-body").role("listbox").label("Commands").w_full().px(4.0).py(4.0);
        for (i, opt) in options.iter().enumerate() {
            list = list.child(option_row(opt, i, i == s.sel, i == 0, k));
        }
        if count == 0 {
            list = list.child(
                row().key("no-match").h(40.0).pl(12.0).center_y().child(text("Nothing matches.").font(ROW_TITLE).color(k.ink3)),
            );
        }
        list
    } else {
        let mut body = col().key("top-body").w_full();
        if let Some(item) = &s.top {
            let lead = match item.kind {
                Kind::Alert => glyph(Glyph::Alert, ink),
                Kind::Ai => glyph(Glyph::Ai, k.ai),
                Kind::Message => logo(item.channel, k),
            };
            let mut head = row()
                .key("top-head")
                .w_full()
                .min_h(40.0)
                .pl(16.0)
                .pr(8.0)
                .py(4.0)
                .gap(8.0)
                .center_y()
                .window_drag_only()
                .child(lead)
                .child(text(item.name.clone()).key("top-name").font(ROW_TITLE_STRONG).color(ink).truncate().shrink());
            if !item.sub.is_empty() {
                head = head.child(text(item.sub.clone()).font(META).color(k.ink3).truncate().shrink());
            }
            head = head.child(spacer());
            if let Some(action) = item.action {
                head = head.child(
                    el().pr(8.0).child(link("top-action", action, ink).on_press(|s: &mut Mini, tx: &mut Tx| {
                        s.dismiss(tx);
                        s.say(tx, "Opening Google sign-in in your browser.", false, Glyph::Open, Tone::Plain);
                        tx.focus("input", false);
                    })),
                );
            }
            if !item.time.is_empty() {
                head = head.child(text(item.time).font(META).color(k.ink3));
            }
            head = head.child(
                icon_button("later", "Later", Glyph::Close, 24.0, colored.unwrap_or(k.ink2), k).on_press(
                    |s: &mut Mini, tx: &mut Tx| {
                        s.dismiss(tx);
                        tx.focus("input", false);
                    },
                ),
            );
            body = body.child(head);
            for (i, line) in item.lines.iter().enumerate() {
                let mut r = row().key(format!("line-{}-{i}", item.id)).w_full().px(16.0).pb(8.0).gap(8.0);
                if line.mine {
                    r = r.child(el().pt(2.0).child(glyph(Glyph::Reply, k.ink2)));
                }
                r = r.child(
                    text(line.text.clone())
                        .font(ROW_TITLE)
                        .color(if line.mine { k.ink2 } else { k.ink })
                        .wrap()
                        .grow(1.0)
                        .shrink(),
                );
                if !line.meta.is_empty() {
                    r = r.child(el().pt(2.0).child(text(line.meta).key("line-meta").font(META).color(k.ink3)));
                }
                body = body.child(r);
            }
            if item.thinking {
                body = body.child(
                    row()
                        .key("thinking")
                        .w_full()
                        .px(16.0)
                        .pb(8.0)
                        .gap(8.0)
                        .center_y()
                        .child(glyph(Glyph::Spinner, k.ink2).looping(LoopSpec::rotation(0.8)))
                        .child(text("Thinking").font(ROW_TITLE).color(k.ink2)),
                );
            }
        }
        body
    };

    let mut drawer = col()
        .key("top-drawer")
        .role("group")
        .label(if menu { "Commands" } else if alert { "Alert" } else { "What came to you" })
        .pin(Some(PAD), None, Some(PAD), Some(SIZE.1 - TOP_ROOM - TUCK))
        .pb(TUCK)
        .corners([24.0, 24.0, 0.0, 0.0])
        .clip_corners([24.0, 24.0, 0.0, 0.0])
        .fill(fill)
        .border(0.5, k.line)
        .box_shadow(k.shadows[0])
        .box_shadow(k.shadows[1])
        .opacity(if open { 1.0 } else { 0.0 })
        .opacity_motion(if open { OPEN } else { CLOSE })
        .frame_motion(if open { OPEN } else { CLOSE })
        .child(body);
    drawer = if open { drawer.hit() } else { drawer.h(TUCK).inert() };
    drawer
}

fn bottom_drawer(s: &Mini, k: &Look) -> El {
    let status = s.status.as_ref().filter(|_| s.bottom == Bottom::Status);
    let (fill, colored) = k.tone(status.map_or(Tone::Plain, |status| status.tone));
    let ink = colored.unwrap_or(k.ink);
    let body = match status {
        Some(status) => {
            let mut r = row()
                .key("status")
                .w_full()
                .min_h(40.0)
                .pl(16.0)
                .pr(8.0)
                .py(4.0)
                .gap(8.0)
                .center_y()
                .child(glyph(status.glyph, colored.unwrap_or(k.ink2)))
                .child(text(status.text.clone()).key("status-text").font(ROW_TITLE).color(ink).grow(1.0).shrink());
            if status.undo {
                r = r.child(el().pr(8.0).child(link("undo", "Undo", ink).on_press(|s: &mut Mini, tx: &mut Tx| {
                    s.run(Command::Hold, tx);
                    tx.focus("input", false);
                })));
            }
            col().key("bottom-body").w_full().child(r)
        }
        None => col().key("bottom-body").w_full(),
    };
    let open = s.bottom_open && status.is_some();
    let mut drawer = col()
        .key("bottom-drawer")
        .role("group")
        .label("Status")
        .pin(Some(PAD), Some(TOP_ROOM + TUCK), Some(PAD), None)
        .pt(TUCK)
        .corners([0.0, 0.0, 24.0, 24.0])
        .clip_corners([0.0, 0.0, 24.0, 24.0])
        .fill(fill)
        .border(0.5, k.line)
        .box_shadow(k.shadows[0])
        .box_shadow(k.shadows[1])
        .opacity(if open { 1.0 } else { 0.0 })
        .opacity_motion(if open { OPEN } else { CLOSE })
        .frame_motion(if open { OPEN } else { CLOSE })
        .child(body);
    drawer = if open { drawer.hit() } else { drawer.h(TUCK).inert() };
    drawer
}

fn composer(s: &Mini, k: &Look) -> El {
    let ai = s.dest.is_ai();
    let replying = match &s.top {
        Some(item) => s.top_open && !ai && item.reply.as_ref() == Some(&s.dest),
        None => false,
    };
    let placeholder = if replying {
        format!("Reply to {}", s.dest.name)
    } else if ai {
        "Ask AI, / for commands, @ for people".to_owned()
    } else {
        format!("Message {}", s.dest.name)
    };
    let pick_dest = |s: &mut Mini, tx: &mut Tx| {
        s.run(Command::New, tx);
        tx.focus("input", false);
    };
    let dest = if ai {
        icon_button("dest", "Change who this goes to", Glyph::Ai, 32.0, k.ai, k).border(0.5, k.line).on_press(pick_dest)
    } else {
        row()
            .key("dest")
            .role("button")
            .label("Change who this goes to")
            .h(32.0)
            .max_w(176.0)
            .pl(8.0)
            .pr(12.0)
            .gap(6.0)
            .center_y()
            .radius(16.0)
            .border(0.5, k.line)
            .cursor(Cursor::Pointer)
            .hover_fill(k.hover)
            .press_fill(k.active)
            .child(logo(s.dest.channel, k))
            .child(text(s.dest.name.clone()).key("dest-name").font(BODY_STRONG).color(k.ink).truncate().shrink())
            .on_press(pick_dest)
    };
    let input = text_input(&s.input, MESSAGE)
        .key("input")
        .label("Message")
        .placeholder(placeholder, k.ink3)
        .color(if s.draft { k.ai } else { k.ink })
        .single_line()
        .align_y(Align::Center)
        .grow(1.0)
        .shrink()
        .h(32.0)
        .on_edit(|s: &mut Mini| &mut s.input)
        .on_input_change(|s: &mut Mini, _: &mut Tx| s.typed())
        .on_input_key(|s: &mut Mini, ev: &KeyEvent, tx: &mut Tx| s.key(ev, tx))
        .on_submit(|s: &mut Mini, tx: &mut Tx| s.enter(tx));
    let empty = s.input.text.trim().is_empty();
    let send = el()
        .key("send")
        .role("button")
        .label("Send")
        .disabled(empty)
        .size(32.0, 32.0)
        .radius(16.0)
        .center()
        .fill(k.ink)
        .opacity(if empty { 0.5 } else { 1.0 })
        .opacity_motion(QUICK)
        .cursor(if empty { Cursor::Default } else { Cursor::Pointer })
        .child(glyph(Glyph::Send, k.on_ink))
        .on_press(|s: &mut Mini, tx: &mut Tx| {
            s.send(tx);
            tx.focus("input", false);
        });
    let grip = el()
        .key("drag-grip")
        .role("group")
        .label("Move composer")
        .size(20.0, 32.0)
        .radius(10.0)
        .center()
        .cursor(Cursor::Grab)
        .hover_fill(k.hover)
        .child(icon(&I_GRIP, 14.0).color(k.ink3))
        .on_press(|_: &mut Mini, tx: &mut Tx| {
            tx.drag_window();
        });
    let mut bar = row()
        .key("composer")
        .role("group")
        .label("Mini mode")
        .pin(Some(PAD), Some(TOP_ROOM), Some(PAD), None)
        .h(BAR)
        .padding(8.0)
        .gap(6.0)
        .center_y()
        .radius(BAR / 2.0)
        .fill(k.composer)
        .border(0.5, if s.input.focused { k.ink3 } else { k.line })
        .box_shadow(k.shadows[0])
        .box_shadow(k.shadows[1])
        .hit()
        .window_drag_only()
        // What is inside the composer swaps in place: nothing in it slides.
        .instant_changes()
        .child(grip)
        .child(dest)
        .child(input);
    if s.hold {
        bar = bar.child(el().key("holding").role("img").label("Hold is on").child(glyph(Glyph::Hold, k.ink3)));
    }
    if !s.queue.is_empty() {
        bar = bar.child(
            row()
                .key("count")
                .role("button")
                .label("Show the next one waiting")
                .h(20.0)
                .min_w(20.0)
                .px(6.0)
                .radius(10.0)
                .center()
                .fill(k.unread)
                .cursor(Cursor::Pointer)
                .child(text(s.queue.len().to_string()).font(CAPTION_STRONG).color(Color::WHITE))
                .on_press(|s: &mut Mini, tx: &mut Tx| {
                    if !s.top_open {
                        s.next();
                    }
                    tx.focus("input", false);
                }),
        );
    }
    bar.child(send)
}

pub fn view(s: &Mini, cx: &mut Cx<Mini>) -> El {
    let k = look(cx.system_dark());
    let mut root = el().key("mini").w_full().h_full();
    if s.stage {
        root = root.fill(k.stage).on_press(focus_input);
    }
    root.child(top_drawer(s, &k)).child(bottom_drawer(s, &k)).child(composer(s, &k))
}

// ── Running it ──────────────────────────────────────────────────────────────────────────────

/// Mini mode as an ordinary window on a backdrop: what headless renders and tests use.
pub fn app_spec() -> AppSpec<Mini> {
    AppSpec {
        poll: Some(poll),
        scenes: &[
            ("rest", |s| *s = Mini::scene("rest")),
            ("message", |s| *s = Mini::scene("message")),
            ("replied", |s| *s = Mini::scene("replied")),
            ("draft", |s| *s = Mini::scene("draft")),
            ("slash", |s| *s = Mini::scene("slash")),
            ("at", |s| *s = Mini::scene("at")),
            ("both", |s| *s = Mini::scene("both")),
            ("ai", |s| *s = Mini::scene("ai")),
            ("alert", |s| *s = Mini::scene("alert")),
            ("hold", |s| *s = Mini::scene("hold")),
        ],
        ..AppSpec::new("Shhh mini", SIZE, Mini::staged, view)
    }
}

/// Rune's own headless flags: with one of these, `--mini` renders instead of floating.
const HEADLESS: [&str; 12] = [
    "--snap", "--tree", "--trace", "--script", "--frames", "--strip", "--video", "--duration",
    "--until-idle", "--first-pixels", "--list-scenes", "--list-windows",
];

/// Float mini mode on the live Shhh engine above every other window, near the bottom of the
/// screen. All accounts sync in the background; `/open` opens the full window.
pub fn run_live() {
    rune::run_windows_with(RunOptions { accessory: false }, |_displays| {
        let mut app = crate::menus::app()
            .init(|| crate::State::live(crate::live::Bridge::start()))
            .windowless();
        let state = Mini {
            main: Some(app.handle()),
            live: Some(Arc::new(Mutex::new(LiveMirror::default()))),
            ..Mini::default()
        };
        let spec = OverlaySpec::new("Shhh mini", SIZE, view)
            .options(OverlayOptions {
                placement: Some(OverlayPlacement::Edge {
                    edge: ScreenEdge::Bottom,
                    margin: 0.0,
                    align: Align::Center,
                    inset: 0.0,
                }),
                level: OverlayLevel::Status,
                keys: KeyPolicy::OnDemand,
                input: OverlayInput::Regions,
                ..OverlayOptions::default()
            })
            .poll(poll);
        let mini = app.overlay(spec, state);
        mini.show();
        mini.request_keys();
        vec![WindowSpec::from_app("main", app)]
    });
}

/// Float mini mode above every other window, near the bottom of the screen. Only the
/// composer and its open drawers take the pointer: everything around them clicks through.
/// The full window stays closed until `/open`.
pub fn run() {
    if std::env::args().any(|arg| HEADLESS.contains(&arg.as_str())) {
        rune::run(app_spec());
        return;
    }
    rune::run_windows_with(RunOptions { accessory: false }, |_displays| {
        let mut app = App::new(crate::app_spec()).windowless();
        let state = Mini { main: Some(app.handle()), ..Mini::demo() };
        let spec = OverlaySpec::new("Shhh mini", SIZE, view)
            .options(OverlayOptions {
                placement: Some(OverlayPlacement::Edge {
                    edge: ScreenEdge::Bottom,
                    margin: 0.0,
                    align: Align::Center,
                    inset: 0.0,
                }),
                level: OverlayLevel::Status,
                keys: KeyPolicy::OnDemand,
                input: OverlayInput::Regions,
                ..OverlayOptions::default()
            })
            .poll(poll);
        let mini = app.overlay(spec, state);
        mini.show();
        mini.request_keys();
        vec![WindowSpec::from_app("main", app)]
    });
}

#[cfg(test)]
#[path = "mini_tests.rs"]
mod tests;
