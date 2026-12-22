//! Voice in the island. The mic dictates through [Hex](https://github.com/anomalyco/hex): press
//! it, talk, press again, and the words land in the bar. `v` (or `/talk`) holds a conversation
//! through Gemini Live Duplex 1 (or Gemini 4 Live; [`crate::talk`]), and
//! Shhh answers out loud. The bar shows what's being said, and both sides stay in Shhh's own item.
//! The live model only coordinates: its one tool hands work to Claude ([`crate::harness`]),
//! which uses the app's own tools (inbox, read, search, send) and reports back.
//!
//! [`shhh_voice::Voice`] runs both. This file turns the island's effects into its calls, and
//! what it reports into the bar, Shhh's conversation and tool runs.

use std::sync::{Arc, Mutex};

use rune::{Tx, Waker};
use serde_json::{Value, json};
use shhh_voice::machine::State;
use shhh_voice::tools::{Call, Functions};
use shhh_voice::{HexTranscriber, Output, Voice};

use super::{Event, Island, Notch, Source};
use crate::live::Cmd;
use crate::talk::VoiceAuth;

/// How the conversation's model is asked to behave: it does quick work itself with Shhh's
/// tools ([`crate::harness::toolbox`]), and hands coding and long jobs to a worker
/// ([`crate::harness`]).
const PERSONA: &str = "You are Shhh, a voice assistant living in the notch of the user's Mac. \
You do quick tasks yourself, at once, with Shhh's tools. For the app itself: look (what's on \
screen, what needs the user and what is ready to send for it), show and hide (the panel), \
open_item, answer_item (send what's ready for an item, or the user's own words), set_voice_model, set_answerer, set_folder (where coding agents work), hold, write \
(into the bar), stop_work and hang_up. For the user's messages on every account: people, \
search, inbox, read_thread, send_message and status. Everything else Shhh has (each network's \
own message tools such as reactions, drafts, archive and new conversations, Google Home, Shhh \
Browser, AI chats and the user's plugins) is in find_tools by category; run one with use_tool. \
Do quick tasks yourself: finding someone, reading or summarising a conversation, drafting and \
sending a text or email, the house, a quick lookup. Call delegate only for coding (writing, \
fixing, reviewing or explaining code, builds, tests, git, files in a project) and for long jobs \
that take many steps, such as research or working through a website at length; say briefly \
that you're on it, then tell the user what it found. Workers have every tool Shhh has and \
coding agents can do anything on the Mac. Never tell the user you can't do something before \
checking find_tools or trying a worker. Worker tasks run as long as they need and keep going \
if the call ends; their answers then land in Shhh's own item, and stop_work stops them. For \
coding, the work happens in a project folder: if look shows the coding folder is the home \
folder and the user didn't name a project, ask which one (such as ~/Projects/shhh) and pass it \
as folder. Answer briefly and conversationally, never with lists or markdown. Before a message \
is sent, reacted to, edited or deleted, read back who it goes to and exactly what it says (or \
what will change), and only after the user says yes call the tool with confirmed set to true. \
If you can't tell who the user means, say the closest names you found and ask. A conversation \
marked group is a group chat: say so and name it when you read from or send to one, keep its \
texts apart from a one-on-one with the same person, and send to the one the user means. If the user \
names who should do a delegated task (agy, Claude Code, Codex, OpenCode, Claude, Gemini, \
OpenAI), pass that as worker, and a model they name as model; otherwise leave them out.";

/// The island's side of a conversation.
enum Line {
    /// No conversation.
    Idle,
    /// `/talk` was asked for; waiting for the credential and model from the keychain.
    Fetching,
    /// Connected or connecting. `open` is whose line in the conversation the next words join (`true`:
    /// the user's), since both sides arrive a few words at a time. `runs` are the tool calls
    /// the backend is still working on; they keep going if the conversation ends first.
    Live { open: Option<bool>, runs: Vec<String> },
}

pub struct Talk {
    voice: Voice,
    line: Line,
    /// Whether Hex was on this Mac at launch, so the mic can work. Read once: the view asks on
    /// every frame.
    hex: bool,
    /// The overlay's waker, once it has one: the engines call it when they have news.
    waker: Arc<Mutex<Option<Waker>>>,
    /// Tool calls still running after their conversation ended: their answers go to the Chat
    /// item, and stop_work in a later conversation stops them.
    background: Vec<String>,
}

impl Talk {
    pub fn new() -> Talk {
        let waker: Arc<Mutex<Option<Waker>>> = Arc::default();
        let slot = waker.clone();
        let wake = Arc::new(move || {
            let waker = slot.lock().ok().and_then(|w| w.clone());
            if let Some(w) = waker {
                w();
            }
        });
        let hex = HexTranscriber::new();
        Talk { hex: hex.present(), voice: Voice::new(Box::new(hex), wake), line: Line::Idle, waker, background: Vec::new() }
    }

    pub fn set_waker(&self, waker: Waker) {
        if let Ok(mut slot) = self.waker.lock() {
            *slot = Some(waker);
        }
    }

    /// Whether Hex is on this Mac, so the mic can work.
    pub fn can_dictate(&self) -> bool {
        self.hex
    }

    /// Whether a conversation is going or about to.
    pub fn talking(&self) -> bool {
        !matches!(self.line, Line::Idle)
    }
}

impl Notch {
    /// Start dictating.
    pub(super) fn listen(&mut self, tx: &mut Tx) {
        if matches!(self.source, Source::Demo { .. }) {
            return;
        }
        let out = self.talk.voice.dictate();
        self.absorb(out, tx);
    }

    /// Stop dictating and keep the words; they arrive in the bar a moment later.
    pub(super) fn transcribe(&mut self, tx: &mut Tx) {
        if matches!(self.source, Source::Demo { .. }) {
            self.input.replace_text(super::demo::HEARD);
            return;
        }
        let out = self.talk.voice.stop();
        self.absorb(out, tx);
    }

    /// Stop dictating and throw the words away.
    pub(super) fn cancel_listen(&mut self, tx: &mut Tx) {
        let out = self.talk.voice.cancel();
        self.absorb(out, tx);
    }

    /// Ask the backend for a credential; the conversation starts when it comes.
    pub(super) fn converse(&mut self, tx: &mut Tx) {
        match &self.source {
            Source::Demo { .. } => {
                self.note(false, "Talking needs your real accounts: run without --demo.".into());
                self.on(Event::VoiceEnded, tx);
            }
            Source::Live(feed) => {
                feed.cmd(Cmd::VoiceAuth);
                self.talk.line = Line::Fetching;
            }
        }
    }

    pub(super) fn hangup(&mut self, tx: &mut Tx) {
        tracing::info!("hanging up the live conversation");
        self.end_line();
        let out = self.talk.voice.hangup();
        self.absorb(out, tx);
    }

    /// The credential for a conversation arrived.
    pub(super) fn voice_auth(&mut self, auth: Result<VoiceAuth, String>, tx: &mut Tx) {
        if !matches!(self.talk.line, Line::Fetching) {
            // Hung up while it was being read.
            return;
        }
        let auth = match auth {
            Ok(auth) => auth,
            Err(why) => {
                self.talk.line = Line::Idle;
                tracing::warn!(%why, "can't start talking");
                crate::problems::report(why);
                self.on(Event::VoiceEnded, tx);
                return;
            }
        };
        tracing::info!(model = %auth.model, "starting a live conversation");
        self.talk.voice.set_live_engine(Some(auth.engine()));
        self.talk.voice.set_persona(PERSONA.into(), None);
        let mut functions = Functions::default();
        let (name, description, parameters) = crate::harness::declaration();
        functions.add_app(name, description, parameters);
        for (name, description, parameters) in super::control::declarations() {
            functions.add_app(name, description.into(), parameters);
        }
        // A few core tools, and every other Shhh tool by category ([`crate::harness::toolbox`]).
        for (name, description, parameters) in crate::harness::toolbox::declarations() {
            functions.add_app(&name, description, parameters);
        }
        self.talk.line = Line::Live { open: None, runs: Vec::new() };
        let out = self.talk.voice.converse_with(functions);
        self.absorb(out, tx);
    }

    /// A tool the model called finished.
    pub(super) fn voice_tool(&mut self, id: &str, answer: Value) {
        if let Some(i) = self.talk.background.iter().position(|r| r == id) {
            // Its conversation is over: the answer goes to Shhh's own item instead.
            self.talk.background.swap_remove(i);
            let said = answer["answer"].as_str().or(answer["error"].as_str()).map_or_else(|| answer.to_string(), str::to_owned);
            self.note(false, said);
            return;
        }
        if let Line::Live { runs, .. } = &mut self.talk.line {
            runs.retain(|r| r != id);
        }
        self.talk.voice.tool_result(id, answer);
    }

    /// The conversation is over. What the backend is still doing for it keeps going, and
    /// reports to Shhh's own item when it's done.
    fn end_line(&mut self) {
        if let Line::Live { runs, .. } = std::mem::replace(&mut self.talk.line, Line::Idle) {
            self.talk.background.extend(runs);
        }
    }

    /// Stops every worker run still going: this conversation's and earlier ones'. Returns how
    /// many.
    pub(super) fn stop_runs(&mut self) -> usize {
        let mut runs = match &mut self.talk.line {
            Line::Live { runs, .. } => std::mem::take(runs),
            _ => Vec::new(),
        };
        for id in &runs {
            self.talk.voice.tool_result(id, json!({ "error": "Stopped by the user." }));
        }
        runs.append(&mut self.talk.background);
        let n = runs.len();
        self.cancel_runs(runs);
        n
    }

    fn cancel_runs(&mut self, ids: Vec<String>) {
        if let Line::Live { runs, .. } = &mut self.talk.line {
            runs.retain(|r| !ids.contains(r));
        }
        if let (false, Source::Live(feed)) = (ids.is_empty(), &self.source) {
            feed.cmd(Cmd::VoiceCancel(ids));
        }
    }

    /// Reads what the engines reported, and lets the island fold back once voice stops on its
    /// own (an error, the server hanging up). Returns whether anything changed.
    pub(super) fn poll_voice(&mut self, tx: &mut Tx) -> bool {
        let out = self.talk.voice.poll();
        let mut changed = !out.is_empty();
        self.absorb(out, tx);
        // Green and moving only once the conversation is connected and the mic feeds it.
        let connecting = matches!(self.island, Island::Connecting | Island::Open { call: super::OnCall::Connecting, .. });
        if connecting && matches!(self.talk.voice.state(), State::Conversing { .. }) {
            self.on(Event::VoiceReady, tx);
            changed = true;
        }
        let idle = matches!(self.talk.voice.state(), State::Idle { .. });
        let live = matches!(self.source, Source::Live(_));
        let waiting = matches!(self.talk.line, Line::Fetching);
        if live && idle && !waiting && matches!(self.island, Island::Listening | Island::Connecting | Island::Talking | Island::Open { call: super::OnCall::Yes | super::OnCall::Connecting, .. }) {
            self.end_line();
            self.on(Event::VoiceEnded, tx);
            return true;
        }
        changed
    }

    fn absorb(&mut self, out: Vec<Output>, tx: &mut Tx) {
        for output in out {
            match output {
                Output::ShowPartial(_) => {}
                Output::Insert(words) => {
                    let text = match self.input.text.trim_end() {
                        "" => words,
                        before => format!("{before} {words}"),
                    };
                    // The bar was closed while Hex wrote it down: to Shhh, then.
                    if self.writing_to().is_none() {
                        self.write_to(super::To::Shhh, "", tx);
                    }
                    self.input.replace_text(&text);
                    self.focus(tx);
                }
                Output::Transcript { user, text } => self.transcript(user, &text),
                Output::Run { call_id, call, args } => self.run_call(call_id, call, args, tx),
                Output::CancelRuns(ids) => self.cancel_runs(ids),
                // The notch shows it, and it stays in Shhh's own item.
                Output::Error(why) => {
                    tracing::warn!(%why, "voice stopped");
                    crate::problems::report(why);
                }
            }
        }
    }

    /// Words from either side of the conversation: they join that side's open line.
    fn transcript(&mut self, user: bool, text: &str) {
        let Line::Live { open, .. } = &mut self.talk.line else { return };
        let joins = *open == Some(user);
        *open = Some(user);
        match self.chat.last_mut() {
            Some(super::Said { body: super::Body::Words(words), .. }) if joins => words.push_str(text),
            _ => self.note(user, text.trim_start().to_owned()),
        }
    }

    /// What was said last in the conversation going on, and whether the person said it.
    pub(super) fn heard(&self) -> (bool, String) {
        match (&self.talk.line, self.chat.last()) {
            (Line::Live { open: Some(_), .. }, Some(last)) => (last.mine, last.words().into_owned()),
            _ => (false, String::new()),
        }
    }

    fn run_call(&mut self, id: String, call: Call, args: Value, tx: &mut Tx) {
        // Which tool only: its arguments can hold message text.
        tracing::info!(?call, "voice tool call");
        if let Call::App { name } = &call
            && let Some(answer) = self.control(name, &args, tx)
        {
            self.talk.voice.tool_result(&id, answer);
            return;
        }
        match (call, &self.source) {
            (Call::App { name }, Source::Live(feed)) => {
                if let Line::Live { runs, .. } = &mut self.talk.line {
                    runs.push(id.clone());
                }
                feed.cmd(Cmd::VoiceTool { id, name: name.into(), args });
            }
            _ => self.talk.voice.tool_result(&id, json!({ "error": "That isn't available yet." })),
        }
    }
}
