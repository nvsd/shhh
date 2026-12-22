//! The open app: Shhh grows out of the MacBook's camera notch, the way "Dynamic Island for Mac"
//! apps do.
//!
//! `cargo run -p shhh-app` opens it on your real accounts (the backend in `live`, fed through
//! [`feed`]). `cargo run -p shhh-app -- --demo` opens it on sample data instead.
//! `cargo run -p shhh-app -- --snap target/notch.png --scene open` renders one state headless;
//! `--list-scenes` names them.
//!
//! The island is one black shape that always touches the top edge of the screen. At rest it is
//! exactly the notch, so it can't be seen. Hovering widens it into two wings beside the camera
//! (what needs you, what's working), a new message drops it down to show who wrote, and clicking
//! it or ⌥Space opens it: the feed on the left ([`list`]), the selected item on the right
//! ([`pane`]), and one bar under it whose button says what Enter does ([`bar`], [`enter`]).
//! Every change of shape is one transition of [`Island`].
//!
//! It opens with letters as commands, the way vim does ([`mode`]): `j` and `k` move, `i`
//! replies, `/` asks Shhh, and while writing, `/` lists commands and `@` picks who a message goes
//! to. Sign-ins run in the island too ([`sign_in`]), and so does talking ([`voice`]).

mod act;
mod at;
mod bar;
mod compose;
mod control;
mod demo;
mod enter;
mod feed;
mod gather;
mod island;
mod item;
mod list;
mod look;
mod mode;
mod nav;
mod page;
mod pane;
mod project;
mod prose;
mod said;
mod sign_in;
mod steps;
mod view;
mod voice;
mod web;
mod window;

use std::collections::HashMap;
use std::time::Duration;

use rune::{TextEdit, Tx};
use shhh_core::ThreadId;

use crate::connectors::ConnectorSpec;
use item::{Item, Kind};
use mode::Mode;
use nav::Width;
use page::Page;
use said::{Body, Said};
use sign_in::SignIn;
pub use island::{Effect, Event, Held, Island, OnCall, step};
pub use view::view;
pub use window::{HEADLESS, app_spec, run, run_live};

// ── Geometry ────────────────────────────────────────────────────────────────────────────────

/// The notch on a 14" and 16" MacBook Pro, used when the screen has none (an external display,
/// a headless render) so the island still has something to grow out of.
const FALLBACK_NOTCH: (f32, f32) = (185.0, 32.0);
/// The open island, on a screen with room for it.
const OPEN: (f32, f32) = (1040.0, 624.0);
/// The transparent canvas the island draws in. Only the island takes clicks.
const SIZE: (f32, f32) = (OPEN.0 + 80.0, OPEN.1 + 56.0);
/// The fake screen headless renders draw on: wide enough for a menu bar either side.
const STAGE: (f32, f32) = (1280.0, 760.0);
/// The most lines a conversation keeps.
const CHAT_CAP: usize = 120;

// ── Model ───────────────────────────────────────────────────────────────────────────────────

/// Whether new messages drop the island down.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hold {
    Off,
    /// They wait in the feed, quietly.
    Holding,
}

/// Who the bar writes to.
#[derive(Clone, Debug, PartialEq)]
pub enum To {
    /// Shhh itself: the AI answers in Shhh's conversation.
    Shhh,
    /// A reply in a conversation.
    Person { name: String, thread: ThreadId },
    /// One of Shhh's own jobs, that asked something.
    Job { id: u64 },
    /// Somewhere `@` found that isn't a conversation yet: a server channel, a new email, a
    /// new AI chat, or a coding agent to give a task.
    New { name: String, go: crate::directory::Go },
}

/// Where the island's data comes from.
pub enum Source {
    /// Sample data, with canned answers due at a time on the app clock and one message that
    /// arrives a moment after launch.
    Demo { answers: Vec<(f64, String)>, arrival: Option<(f64, Box<Item>)> },
    /// Your accounts, through the backend.
    Live(Box<feed::Feed>),
}

pub struct Notch {
    pub island: Island,
    /// The camera housing, in points: width and height.
    notch: (f32, f32),
    /// The open island's size on this screen.
    open: (f32, f32),
    /// What the keyboard is for.
    mode: Mode,
    /// Whose the keyboard is: this app's, or the one the person was in.
    keys: window::Keys,
    /// What's being written.
    input: TextEdit,
    /// The highlighted row of the `/` or `@` list.
    sel: usize,
    /// Everything the feed holds but Shhh's own conversation, in no order ([`Notch::timeline`]).
    items: Vec<Item>,
    /// The selected item. `None`: nothing needs the person.
    marked: Option<item::ItemId>,
    /// The selected item's page, and over it one of a project's threads.
    pages: Vec<Page>,
    width: Width,
    /// The answer picked, of the ones the selected item offers.
    choice: usize,
    /// What was written and not sent, by conversation.
    drafts: HashMap<ThreadId, String>,
    acting: act::Acting,
    /// What can be undone, oldest first.
    undos: Vec<act::Undo>,
    hold: Hold,
    /// Which change of [`crate::harness::asks`] the feed shows.
    asked: u64,
    /// What `@` searches.
    directory: std::sync::Arc<crate::directory::Directory>,
    /// How deep the `@` list is.
    at: at::Scope,
    sign_in: SignIn,
    chat: Vec<Said>,
    /// When Shhh's conversation last moved, in Unix seconds: where its row falls in the feed.
    chat_at: u64,
    source: Source,
    /// The latest thing that stopped working, shown while the island is [`Island::Problem`].
    problem: Box<str>,
    /// Dictation and conversation.
    talk: voice::Talk,
    /// What the voice model last read back, waiting for the person's yes.
    offered: Option<control::Offer>,
    /// The browser that drops from the notch.
    web: web::Web,
    /// Paint a menu bar and wallpaper behind the island, for headless renders.
    stage: bool,
    /// The width of the canvas the island is centred in.
    canvas_w: f32,
}

impl Notch {
    fn new(notch: (f32, f32), source: Source) -> Notch {
        Notch {
            island: Island::Rest,
            notch,
            open: OPEN,
            mode: Mode::Keys,
            keys: window::Keys::Elsewhere,
            input: TextEdit::default(),
            sel: 0,
            items: Vec::new(),
            marked: None,
            pages: Vec::new(),
            width: Width::Split,
            choice: 0,
            drafts: HashMap::new(),
            acting: act::Acting::Idle,
            undos: Vec::new(),
            hold: Hold::Off,
            asked: 0,
            directory: Default::default(),
            at: at::Scope::Everything,
            sign_in: SignIn::Idle,
            chat: Vec::new(),
            chat_at: 0,
            source,
            problem: "".into(),
            talk: voice::Talk::new(),
            offered: None,
            web: web::Web::new(),
            stage: false,
            canvas_w: SIZE.0,
        }
    }

    /// Shhh on your accounts.
    pub fn live(notch: (f32, f32)) -> Notch {
        Notch::new(notch, Source::Live(Box::new(feed::Feed::start())))
    }

    fn typing(&self) -> bool {
        !self.input.text.trim().is_empty()
    }

    /// The mic works where something can hear: the demo, or Hex on this Mac.
    fn can_listen(&self) -> bool {
        matches!(self.source, Source::Demo { .. }) || self.talk.can_dictate()
    }

    /// Feed one event through the machine and run what it asks for.
    pub fn on(&mut self, event: Event, tx: &mut Tx) {
        let fx = step(&mut self.island, event);
        // Dictating goes on with what was being written.
        if !matches!(self.island, Island::Open { .. } | Island::Listening) {
            self.put_down(tx);
        }
        for effect in fx {
            match effect {
                Effect::Select(land) => self.land(land, tx),
                Effect::TakeKeys => {
                    self.take_keys();
                    self.focus(tx);
                }
                Effect::GiveKeysBack => self.give_keys_back(tx),
                Effect::WakeAfter(seconds) => tx.wake_after(Duration::from_secs_f64(seconds)),
                Effect::Listen => self.listen(tx),
                Effect::Transcribe => self.transcribe(tx),
                Effect::CancelListen => self.cancel_listen(tx),
                Effect::Converse => self.converse(tx),
                Effect::Hangup => self.hangup(tx),
            }
        }
    }

    /// Whether folding now would lose the person's place.
    fn busy(&self) -> bool {
        self.typing() || self.sign_in != SignIn::Idle || self.acting != act::Acting::Idle
    }

    /// A line in Shhh's conversation, keeping only the newest [`CHAT_CAP`].
    fn note(&mut self, mine: bool, text: String) {
        self.chat_at = shhh_core::now_unix();
        self.chat.push(Said { at: self.chat_at, ..Said::new(mine, text) });
        let extra = self.chat.len().saturating_sub(CHAT_CAP);
        self.chat.drain(..extra);
    }

    /// Connect an account, or sign one in again.
    fn start_sign_in(&mut self, spec: &'static ConnectorSpec, tx: &mut Tx) {
        match &self.source {
            Source::Demo { .. } => self.note(false, format!("Connecting {} needs your real accounts: run without --demo.", spec.name)),
            Source::Live(feed) => {
                feed.cmd(crate::live::Cmd::Login(spec.channel, spec.variant));
                let fx = sign_in::advance(&mut self.sign_in, sign_in::Event::Start { who: spec.waiting_who });
                self.sign_in_effects(fx);
            }
        }
        self.show_shhh(tx);
    }

    fn cancel_sign_in(&mut self, tx: &mut Tx) {
        if let Source::Live(feed) = &self.source {
            feed.cmd(crate::live::Cmd::CancelLogin);
        }
        let fx = sign_in::advance(&mut self.sign_in, sign_in::Event::Cancel);
        self.sign_in_effects(fx);
        self.stop_writing(tx);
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

    /// The feed's items, fresh from a snapshot, with the questions Shhh's own jobs have open.
    fn set_items(&mut self, items: Vec<Item>) {
        let asks = std::mem::take(&mut self.items).into_iter().filter(|it| matches!(it.kind, Kind::Ask(_)));
        self.items = asks.chain(items).collect();
    }

    /// Reads the questions Shhh's own jobs have open, when they changed. Returns whether there's
    /// a new one, or `None` when nothing changed.
    fn read_asks(&mut self) -> Option<bool> {
        let turn = crate::harness::asks::turn();
        if turn == self.asked {
            return None;
        }
        self.asked = turn;
        let asks: Vec<Item> = crate::harness::asks::waiting().into_iter().map(gather::ask).collect();
        let new = asks.iter().any(|a| self.items.iter().all(|it| it.id != a.id));
        self.items.retain(|it| !matches!(it.kind, Kind::Ask(_)));
        self.items.extend(asks);
        Some(new)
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
    let mut voice_auth = None;
    let mut voice_tools = Vec::new();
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
                Some((at, item)) if at <= clock => {
                    s.items.insert(0, *item);
                    arrived = true;
                }
                Some((at, item)) => {
                    tx.wake_after(Duration::from_secs_f64(at - clock));
                    *arrival = Some((at, item));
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
            if let Some(items) = got.items {
                s.set_items(items);
            }
            if let Some(drafts) = got.drafts {
                s.drafts = drafts;
            }
            if let Some(directory) = got.directory {
                s.directory = directory;
            }
            if let Some(chat) = got.chat {
                s.chat = chat;
            }
            if let Some(at) = got.chat_at {
                s.chat_at = s.chat_at.max(at);
            }
            if let Some((thread, msgs)) = got.followed {
                s.page_messages(&thread, &msgs);
            }
            if let Some((thread, related)) = got.related {
                s.page_related(&thread, related);
            }
            if got.recalled == Some(false) {
                s.warn("Too late, it was already sent", tx);
            }
            voice_auth = got.voice_auth;
            voice_tools = got.voice_tools;
            if let Some((thread, draft)) = got.draft {
                match s.writing_to() {
                    Some(To::Person { thread: t, .. }) if *t == thread && !s.typing() => {
                        s.input.replace_text(&draft);
                    }
                    _ => s.keep_draft(&thread, draft),
                }
            }
        }
    }
    if let Some(auth) = voice_auth {
        s.voice_auth(auth, tx);
        changed = true;
    }
    for (id, answer) in voice_tools {
        s.voice_tool(&id, answer);
    }
    changed |= s.poll_voice(tx);
    changed |= s.poll_web(tx);
    for step in login {
        let fx = sign_in::advance(&mut s.sign_in, sign_in::Event::Step(step));
        s.sign_in_effects(fx);
        // It wants something typed: the bar takes it.
        if s.sign_in.secret_label().is_some() {
            s.show_shhh(tx);
            s.write_to(To::Shhh, "", tx);
        }
        changed = true;
    }
    if let Some(new) = s.read_asks() {
        arrived |= new;
        changed = true;
    }
    for text in notes {
        s.note(false, text);
        changed = true;
    }
    let problems = crate::problems::drain();
    if let Some(last) = problems.last() {
        s.problem = last.clone();
        if matches!(s.island, Island::Rest | Island::Peek { .. } | Island::Arrival { .. } | Island::Problem { .. }) {
            s.on(Event::Fail { now: clock }, tx);
        }
        changed = true;
    }
    for line in problems {
        s.note(false, line.into());
    }
    if arrived && s.hold == Hold::Off && matches!(s.island, Island::Rest | Island::Peek { .. } | Island::Arrival { .. }) {
        s.on(Event::Arrive { now: clock }, tx);
        changed = true;
    }
    changed |= arrived;
    if show && !matches!(s.island, Island::Open { .. }) {
        s.on(Event::Show, tx);
        changed = true;
    }
    changed |= s.act(act::Event::Tick { now: clock }, tx);
    if matches!(
        s.island,
        Island::Open { held: Held::Leaving { .. }, .. } | Island::Arrival { .. } | Island::Problem { .. } | Island::Peek { .. }
    ) {
        let before = s.island;
        let busy = s.busy();
        s.on(Event::Tick { now: clock, busy }, tx);
        changed |= s.island != before;
    }
    s.poll_keys(clock);
    if changed {
        // Nothing the person did caused this change, and it should still animate.
        tx.animated();
    }
    changed
}
