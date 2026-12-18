//! The composer: Shhh grows out of the MacBook's camera notch, the way "Dynamic Island for
//! Mac" apps do, with its drawers under it.
//!
//! `cargo run -p shhh-app` opens it on your real accounts (the backend in `live`, fed through
//! [`feed`]). `cargo run -p shhh-app -- --demo` opens it on sample data instead.
//! `cargo run -p shhh-app -- --snap target/notch.png --scene open` renders one state headless;
//! `--list-scenes` names them.
//!
//! The island is one black shape that always touches the top edge of the screen. At rest it is
//! exactly the notch, so it can't be seen. Hovering widens it into two wings beside the camera,
//! a new message drops it down to show who wrote, clicking opens the composer under the camera
//! with its drawers below it, and the mic shrinks it back to a listening pill. Every change of
//! shape is one transition of [`Island`].
//!
//! The composer does everything: `/` lists commands (hold, catch up, draft a reply, new
//! message, connect an account), `@` picks who a message goes to, and sign-ins run in the
//! island too ([`sign_in`]).

mod compose;
mod feed;
mod nav;
mod sign_in;
mod view;

use rune::{
    Align, App, AppSpec, DisplayTarget, Key, KeyEvent, KeyPolicy, OverlayInput, OverlayLevel,
    OverlayOptions, OverlayPlacement, OverlaySpec, RunOptions, ScreenEdge, TextEdit, Tx, WindowSpec, el,
};
use shhh_core::{Channel, ThreadId};
use std::time::Duration;

use crate::connectors::ConnectorSpec;
use crate::ui::icons::Brand;
use compose::Person;
use sign_in::SignIn;
pub use view::view;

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
/// The most rows a drawer shows, so the island always fits its canvas.
const MAX_ROWS: usize = 5;
/// The drawer tabs.
const TABS: f32 = 28.0;
const GAP: f32 = 10.0;
/// The transparent canvas the island draws in. Only the island takes clicks.
pub const SIZE: (f32, f32) = (OPEN_W + 80.0, 480.0);
/// The fake screen headless renders draw on: wide enough for a menu bar either side.
const STAGE: (f32, f32) = (1000.0, 480.0);
/// How long the pointer may be gone before an open island with nothing typed folds away.
const LEAVE_GRACE: f64 = 0.5;
/// The most lines the Shhh drawer keeps.
const CHAT_CAP: usize = 50;
/// How long a new message shows before the island folds back into the notch.
const ARRIVAL_SHOW: f64 = 4.0;
/// How long the wings stay out on a hover before folding on their own.
const PEEK_SHOW: f64 = 6.0;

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
    /// Wings beside the camera since `at`: what is waiting, at a glance. They fold on their
    /// own after a while, in case the pointer left without the island hearing (a Space switch).
    Peek { at: f64 },
    /// The composer under the camera, with a drawer below it when one is chosen.
    Open { drawer: Option<Drawer>, pointer: Pointer },
    /// A pill around the camera with a live waveform: Shhh is hearing you.
    Listening,
    /// Dropped down to show the newest message, since `at` (seconds on the app clock).
    Arrival { at: f64 },
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Event {
    Enter { now: f64 },
    Leave { now: f64 },
    Press,
    Escape,
    Mic,
    Pick(Drawer),
    Sent,
    /// A message arrived at `now` and nothing is holding it back.
    Arrive { now: f64 },
    /// A timer came due. `typing` says whether the composer holds text.
    Tick { now: f64, typing: bool },
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Effect {
    FocusInput,
    WakeAfter(f64),
    /// Listening ended: put what was heard in the composer.
    Transcribe,
    /// The arrival was clicked: reply to it.
    ReplyNewest,
}

/// The one transition function. Effects are returned for the caller to run.
pub fn step(island: &mut Island, event: Event) -> Vec<Effect> {
    use Island::*;
    let mut fx = Vec::new();
    let next = match (*island, event) {
        (Rest, Event::Enter { now }) => {
            fx.push(Effect::WakeAfter(PEEK_SHOW));
            Peek { at: now }
        }
        (Peek { .. }, Event::Leave { .. }) => Rest,
        (Peek { at }, Event::Tick { now, .. }) if now - at >= PEEK_SHOW => Rest,
        (Rest | Peek { .. }, Event::Press) => {
            fx.push(Effect::FocusInput);
            Open { drawer: Some(Drawer::Inbox), pointer: Pointer::Inside }
        }
        (Rest | Peek { .. }, Event::Mic) => Listening,
        (Rest | Peek { .. } | Arrival { .. }, Event::Arrive { now }) => {
            fx.push(Effect::WakeAfter(ARRIVAL_SHOW));
            Arrival { at: now }
        }
        (Arrival { .. }, Event::Press) => {
            fx.push(Effect::ReplyNewest);
            fx.push(Effect::FocusInput);
            Open { drawer: Some(Drawer::Inbox), pointer: Pointer::Inside }
        }
        (Arrival { at }, Event::Tick { now, .. }) if now - at >= ARRIVAL_SHOW => Rest,
        (Arrival { .. }, Event::Escape) => Rest,
        (Arrival { .. }, Event::Mic) => Listening,
        (Open { drawer, .. }, Event::Enter { .. }) => Open { drawer, pointer: Pointer::Inside },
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

/// Something waiting in the inbox drawer.
#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub brand: Brand,
    pub title: String,
    pub body: String,
    pub time: String,
    /// The conversation a reply goes to. Sample rows have none.
    pub thread: Option<ThreadId>,
}

/// A coding agent's session in the agents drawer.
#[derive(Clone, Debug, PartialEq)]
pub struct Agent {
    pub brand: Brand,
    pub name: String,
    pub task: String,
    pub status: String,
    pub busy: bool,
    /// The session's conversation: writing to it talks to the agent. Sample agents have none.
    pub thread: Option<ThreadId>,
}

/// One line in the Shhh drawer.
#[derive(Clone, Debug, PartialEq)]
pub struct Said {
    pub mine: bool,
    pub text: String,
}

/// An account that needs you to sign in again.
#[derive(Clone, Debug)]
pub struct Alert {
    pub brand: Brand,
    pub name: String,
    pub why: String,
    /// How to sign it in again, when Shhh knows.
    pub spec: Option<&'static ConnectorSpec>,
}

/// Whether new messages drop the island down.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hold {
    Off,
    /// They wait in the inbox, quietly.
    Holding,
}

/// Who the composer sends to.
#[derive(Clone, Debug, PartialEq)]
pub enum To {
    /// Shhh itself: the AI answers in the Shhh drawer.
    Shhh,
    /// A reply to someone in the inbox.
    Person { name: String, thread: Option<ThreadId> },
}

impl To {
    /// Whether this is a reply to `row`: the same conversation, or for sample rows (which
    /// have none) the same name.
    pub fn is_reply_to(&self, row: &Row) -> bool {
        match (self, &row.thread) {
            (To::Person { thread: Some(t), .. }, Some(r)) => t == r,
            (To::Person { thread: None, name }, None) => *name == row.title,
            _ => false,
        }
    }
}

/// Where the island's data comes from.
pub enum Source {
    /// Sample data, with canned answers due at a time on the app clock and one message that
    /// arrives a moment after launch.
    Demo { answers: Vec<(f64, String)>, arrival: Option<(f64, Row)> },
    /// Your accounts, through the backend.
    Live(Box<feed::Feed>),
}

pub struct Notch {
    pub island: Island,
    /// The camera housing, in points: width and height.
    pub notch: (f32, f32),
    pub input: TextEdit,
    pub to: To,
    /// The highlighted row of the `/` or `@` list.
    pub sel: usize,
    /// The highlighted row of the open drawer.
    pub row: usize,
    pub hold: Hold,
    pub alerts: Vec<Alert>,
    pub inbox: Vec<Row>,
    pub people: Vec<Person>,
    pub sign_in: SignIn,
    pub agents: Vec<Agent>,
    pub chat: Vec<Said>,
    pub source: Source,
    /// Paint a menu bar and wallpaper behind the island, for headless renders.
    pub stage: bool,
    /// The width of the canvas the island is centred in.
    canvas_w: f32,
}

/// What the demo pretends it heard while listening.
const HEARD: &str = "Tell Priya I'm in for the cabin, and ask Claude Code how the tests are going";
const CATCH_UP: &str = "Priya needs a cabin answer tonight and Jordan booked dinner Thursday at 7. Codex is waiting on you in shhh-voice.";
const DEMO_DRAFT: &str = "Yes, I'm in for the 9th to 11th!";

fn sample_row(channel: Channel, title: &str, body: &str, time: &str) -> Row {
    Row { brand: Brand::of(channel, ""), title: title.into(), body: body.into(), time: time.into(), thread: None }
}

fn sample_agent(name: &str, task: &str, status: &str, busy: bool) -> Agent {
    Agent { brand: Brand::of(Channel::Ai, ""), name: name.into(), task: task.into(), status: status.into(), busy, thread: None }
}

impl Notch {
    fn new(notch: (f32, f32), source: Source) -> Notch {
        Notch {
            island: Island::Rest,
            notch,
            input: TextEdit::default(),
            to: To::Shhh,
            sel: 0,
            row: 0,
            hold: Hold::Off,
            alerts: Vec::new(),
            inbox: Vec::new(),
            people: Vec::new(),
            sign_in: SignIn::Idle,
            agents: Vec::new(),
            chat: Vec::new(),
            source,
            stage: false,
            canvas_w: SIZE.0,
        }
    }

    /// Shhh on sample data.
    pub fn demo(notch: (f32, f32)) -> Notch {
        Notch {
            inbox: vec![
                sample_row(Channel::GoogleMessages, "Priya", "Cabin weekend is the 9th–11th. Can you confirm by tonight?", "2m"),
                sample_row(Channel::Discord, "Jordan · #dinner", "Thursday at 7 works, booking now", "14m"),
                sample_row(Channel::Email, "GitHub", "Review requested on nvsd/shhh#5", "1h"),
            ],
            agents: vec![
                sample_agent("Claude Code", "shhh: wire plugins into the app", "Running tests", true),
                sample_agent("Codex", "shhh-voice: Gemini Live session", "Waiting for you", false),
            ],
            alerts: vec![Alert {
                brand: Brand::of(Channel::Email, ""),
                name: "Work mail".into(),
                why: "Signed out. Sign in again to keep it syncing.".into(),
                spec: None,
            }],
            people: compose::sample_people(),
            ..Notch::new(
                notch,
                Source::Demo {
                    answers: Vec::new(),
                    arrival: Some((
                        2.0,
                        sample_row(Channel::GoogleMessages, "Jordan Ellis", "are we still doing dinner thursday?", "now"),
                    )),
                },
            )
        }
    }

    /// Shhh on your accounts.
    pub fn live(notch: (f32, f32)) -> Notch {
        Notch::new(notch, Source::Live(Box::new(feed::Feed::start())))
    }

    fn staged() -> Notch {
        Notch { stage: true, canvas_w: STAGE.0, ..Notch::demo(FALLBACK_NOTCH) }
    }

    fn scene(name: &str) -> Notch {
        let mut s = Notch::staged();
        s.island = match name {
            "peek" => Island::Peek { at: 0.0 },
            "open" => Island::Open { drawer: None, pointer: Pointer::Inside },
            "inbox" => Island::Open { drawer: Some(Drawer::Inbox), pointer: Pointer::Inside },
            "reply" => {
                s.to = To::Person { name: "Priya".into(), thread: None };
                Island::Open { drawer: Some(Drawer::Inbox), pointer: Pointer::Inside }
            }
            "agents" => Island::Open { drawer: Some(Drawer::Agents), pointer: Pointer::Inside },
            "chat" => {
                s.chat.push(Said { mine: true, text: "What's left before the demo?".into() });
                s.chat.push(Said { mine: false, text: answer("What's left before the demo?") });
                Island::Open { drawer: Some(Drawer::Chat), pointer: Pointer::Inside }
            }
            "listening" => Island::Listening,
            "arrival" => Island::Arrival { at: 0.0 },
            "slash" => {
                s.input.replace_text("/");
                Island::Open { drawer: Some(Drawer::Inbox), pointer: Pointer::Inside }
            }
            "at" => {
                s.input.replace_text("@");
                Island::Open { drawer: Some(Drawer::Inbox), pointer: Pointer::Inside }
            }
            "sign-in" => {
                s.sign_in = SignIn::Active {
                    who: "Discord",
                    step: sign_in::Step::Qr { data: "https://discord.com/ra/sample".into(), hint: "Scan with the Discord app on your phone.".into() },
                };
                Island::Open { drawer: Some(Drawer::Chat), pointer: Pointer::Inside }
            }
            _ => Island::Rest,
        };
        if let Source::Demo { arrival, .. } = &mut s.source {
            *arrival = None;
        }
        s.input.focused = matches!(s.island, Island::Open { .. });
        s
    }

    fn typing(&self) -> bool {
        !self.input.text.trim().is_empty()
    }

    /// The mic works only where something can hear: the demo, until voice is wired in.
    fn can_listen(&self) -> bool {
        matches!(self.source, Source::Demo { .. })
    }

    /// Feed one event through the machine and run what it asks for.
    pub fn on(&mut self, event: Event, tx: &mut Tx) {
        if matches!(event, Event::Pick(_) | Event::Press) {
            self.row = 0;
        }
        for effect in step(&mut self.island, event) {
            match effect {
                Effect::FocusInput => tx.focus("input", false),
                Effect::WakeAfter(seconds) => tx.wake_after(Duration::from_secs_f64(seconds)),
                Effect::Transcribe => {
                    if self.can_listen() {
                        self.input.replace_text(HEARD);
                    }
                }
                Effect::ReplyNewest => self.reply_to(0, tx),
            }
        }
    }

    /// A line in the Shhh drawer, keeping only the newest [`CHAT_CAP`].
    fn note(&mut self, mine: bool, text: String) {
        self.chat.push(Said { mine, text });
        if self.chat.len() > CHAT_CAP {
            let extra = self.chat.len() - CHAT_CAP;
            self.chat.drain(..extra);
        }
    }

    /// Reply to an inbox row: the composer now sends to them.
    fn reply_to(&mut self, index: usize, tx: &mut Tx) {
        let Some(row) = self.inbox.get(index) else { return };
        self.to = To::Person { name: row.title.clone(), thread: row.thread.clone() };
        tx.focus("input", false);
    }

    /// Connect an account, or sign one in again.
    fn start_sign_in(&mut self, spec: &'static ConnectorSpec, tx: &mut Tx) {
        match &self.source {
            Source::Demo { .. } => self.note(false, format!("Connecting {} needs your real accounts: run Shhh without --demo.", spec.name)),
            Source::Live(feed) => {
                feed.cmd(crate::live::Cmd::Login(spec.channel, spec.variant));
                let fx = sign_in::advance(&mut self.sign_in, sign_in::Event::Start { who: spec.waiting_who });
                self.sign_in_effects(fx);
            }
        }
        self.show(Drawer::Chat, tx);
    }

    /// Open the island on `drawer`, whatever it shows now.
    fn show(&mut self, drawer: Drawer, tx: &mut Tx) {
        if !matches!(self.island, Island::Open { .. }) {
            self.on(Event::Press, tx);
        }
        if !matches!(self.island, Island::Open { drawer: Some(d), .. } if d == drawer) {
            self.on(Event::Pick(drawer), tx);
        }
    }

    fn cancel_sign_in(&mut self, tx: &mut Tx) {
        if let Source::Live(feed) = &self.source {
            feed.cmd(crate::live::Cmd::CancelLogin);
        }
        let fx = sign_in::advance(&mut self.sign_in, sign_in::Event::Cancel);
        self.sign_in_effects(fx);
        self.input.replace_text("");
        tx.focus("input", false);
    }

    fn sign_in_effects(&mut self, fx: Vec<sign_in::Effect>) {
        for effect in fx {
            match effect {
                sign_in::Effect::OpenUrl(url) => {
                    if !shhh_sync::oauth::open_in_browser(&url) {
                        self.note(false, format!("Open this in your browser: {url}"));
                    }
                }
                sign_in::Effect::Note(text) => self.note(false, text),
            }
        }
    }

    /// Sign an account in again from its alert.
    fn fix_alert(&mut self, index: usize, tx: &mut Tx) {
        let Some(alert) = self.alerts.get(index) else { return };
        match alert.spec {
            Some(spec) => self.start_sign_in(spec, tx),
            None => {
                let name = alert.name.clone();
                self.note(false, format!("Signing {name} in again needs your real accounts: run Shhh without --demo."));
                self.show(Drawer::Chat, tx);
            }
        }
    }

    /// Return in the composer: pick from an open list, or send.
    fn submit(&mut self, tx: &mut Tx) {
        if compose::menu(&self.input.text).is_some() {
            self.pick(self.sel, tx);
        } else if !self.nav_activate(tx) {
            self.send(tx);
        }
    }

    fn send(&mut self, tx: &mut Tx) {
        if self.sign_in.secret_label().is_some() {
            let secret = std::mem::take(&mut self.input.text);
            self.input.replace_text("");
            if let Source::Live(feed) = &self.source {
                feed.cmd(crate::live::Cmd::LoginSecret(secret));
            }
            return;
        }
        let said = self.input.text.trim().to_owned();
        if said.is_empty() {
            return;
        }
        self.input.replace_text("");
        let to = std::mem::replace(&mut self.to, To::Shhh);
        if let To::Person { .. } = &to {
            // Answered: it leaves the inbox now, and the next snapshot agrees.
            self.inbox.retain(|row| !to.is_reply_to(row));
        } else {
            self.note(true, said.clone());
        }
        let note = match &mut self.source {
            Source::Demo { answers, .. } => {
                if to == To::Shhh {
                    answers.push((tx.clock() + 0.9, answer(&said)));
                    tx.wake_after(Duration::from_millis(900));
                }
                None
            }
            Source::Live(feed) => feed.send(&to, said),
        };
        if let Some(note) = note {
            self.note(false, note.into());
        }
        match to {
            To::Shhh => self.on(Event::Sent, tx),
            To::Person { .. } => tx.focus("input", false),
        }
    }

    fn key(&mut self, ev: &KeyEvent, tx: &mut Tx) -> bool {
        let listing = compose::menu(&self.input.text).is_some();
        if listing && let Some(by) = crate::ctrl_np(ev) {
            self.move_sel(by as isize, tx);
            return true;
        }
        if !listing && let Some(by) = crate::ctrl_np(ev) {
            return self.nav_move(by as isize, tx);
        }
        match ev.key {
            Key::Down if listing => self.move_sel(1, tx),
            Key::Up if listing => self.move_sel(-1, tx),
            Key::Down if self.nav_move(1, tx) => {}
            Key::Up if self.nav_move(-1, tx) => {}
            Key::Tab if listing => self.pick(self.sel, tx),
            // Escape backs out one step at a time: the list, the reply, a sign-in waiting
            // for text, then the island.
            Key::Escape if listing => {
                self.close_menu();
            }
            Key::Escape if self.to != To::Shhh => self.to = To::Shhh,
            Key::Escape if self.sign_in.secret_label().is_some() => self.cancel_sign_in(tx),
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
        format!("On it. (Demo: no model is connected, so this is a canned answer to \"{said}\".)")
    }
}

/// Takes in what arrived (backend updates, the demo's answers that are due) and folds the
/// island when its time is up. Returns whether anything changed.
pub fn poll(s: &mut Notch, clock: f64, tx: &mut Tx) -> bool {
    let mut changed = false;
    let mut notes = Vec::new();
    let mut show = false;
    let mut arrived = false;
    let mut login = Vec::new();
    match &mut s.source {
        Source::Demo { answers, arrival } => {
            let mut i = 0;
            while i < answers.len() {
                if answers[i].0 <= clock {
                    notes.push(answers.remove(i).1);
                } else {
                    i += 1;
                }
            }
            match arrival.take() {
                Some((at, row)) if at <= clock => {
                    s.inbox.insert(0, row);
                    arrived = true;
                }
                Some((at, row)) => {
                    tx.wake_after(Duration::from_secs_f64(at - clock));
                    *arrival = Some((at, row));
                }
                None => {}
            }
        }
        Source::Live(feed) => {
            let got = feed.drain();
            changed |= got.changed;
            show = got.show;
            arrived = got.arrived;
            notes = got.notes;
            login = got.login;
            if let Some(inbox) = got.inbox {
                s.inbox = inbox;
            }
            if let Some(agents) = got.agents {
                s.agents = agents;
            }
            if let Some(people) = got.people {
                s.people = people;
            }
            if let Some(alerts) = got.alerts {
                s.alerts = alerts;
            }
            if let Some(chat) = got.chat {
                s.chat = chat;
            }
            if let Some((thread, draft)) = got.draft
                && matches!(&s.to, To::Person { thread: Some(t), .. } if *t == thread)
                && s.input.text.trim().is_empty()
            {
                s.input.replace_text(&draft);
            }
        }
    }
    for step in login {
        let fx = sign_in::advance(&mut s.sign_in, sign_in::Event::Step(step));
        s.sign_in_effects(fx);
        changed = true;
    }
    for text in notes {
        s.note(false, text);
        changed = true;
    }
    if arrived && s.hold == Hold::Off && matches!(s.island, Island::Rest | Island::Peek { .. } | Island::Arrival { .. }) {
        s.on(Event::Arrive { now: clock }, tx);
        changed = true;
    }
    changed |= arrived;
    if show && !matches!(s.island, Island::Open { .. }) {
        s.on(Event::Press, tx);
        changed = true;
    }
    if matches!(s.island, Island::Open { pointer: Pointer::Gone { .. }, .. } | Island::Arrival { .. } | Island::Peek { .. }) {
        let before = s.island;
        // A sign-in in progress keeps the island open, like typing does.
        let typing = s.typing() || s.sign_in != SignIn::Idle;
        s.on(Event::Tick { now: clock, typing }, tx);
        changed |= s.island != before;
    }
    if changed {
        // Nothing the person did caused this change, and it should still animate.
        tx.animated();
    }
    changed
}

// ── Running it ──────────────────────────────────────────────────────────────────────────────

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
            ("open", |s| *s = Notch::scene("open")),
            ("inbox", |s| *s = Notch::scene("inbox")),
            ("reply", |s| *s = Notch::scene("reply")),
            ("agents", |s| *s = Notch::scene("agents")),
            ("chat", |s| *s = Notch::scene("chat")),
            ("listening", |s| *s = Notch::scene("listening")),
            ("arrival", |s| *s = Notch::scene("arrival")),
            ("slash", |s| *s = Notch::scene("slash")),
            ("at", |s| *s = Notch::scene("at")),
            ("sign-in", |s| *s = Notch::scene("sign-in")),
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
        let mut app = App::new(AppSpec::new("Shhh", (1.0, 1.0), || (), |_, _| el())).windowless();
        let spec = OverlaySpec::new("Shhh", SIZE, view)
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
                if let Source::Live(feed) = &s.source {
                    feed.set_waker(waker);
                }
            })
            .poll(poll);
        let handle = app.overlay(spec, make(notch));
        handle.show();
        vec![WindowSpec::from_app("shhh", app)]
    });
}
