//! Voice in the island. The mic dictates through [Hex](https://github.com/anomalyco/hex): press
//! it, talk, press again, and the words land in the composer. `/talk` holds a conversation
//! through Gemini Live Duplex 1 (or Gemini 4 Live; [`crate::talk`]), also started by the round
//! button when nothing is typed: Shhh answers out loud and both sides are written into the Shhh drawer.
//! The live model only coordinates: its one tool hands work to Claude ([`crate::harness`]),
//! which uses the app's own tools (inbox, read, search, send) and reports back.
//!
//! [`shhh_voice::Voice`] runs both. This file turns the island's effects into its calls, and
//! what it reports into the composer, the drawer and tool runs.

use std::sync::{Arc, Mutex};

use rune::{Tx, Waker};
use serde_json::{Value, json};
use shhh_voice::machine::State;
use shhh_voice::tools::{Call, Functions};
use shhh_voice::{HexTranscriber, Output, Voice};

use super::{Event, Island, Notch, Source};
use crate::live::Cmd;
use crate::talk::VoiceAuth;

/// How the conversation's model is asked to behave: it talks, and hands every piece of work
/// to the worker ([`crate::harness`]).
const PERSONA: &str = "You are Shhh, a voice assistant living in the notch of the user's Mac. \
You run the app directly with its quick tools: look (what's on screen and waiting), show and \
hide (the panel and its inbox, agents and chat drawers), open_message, set_voice_model, \
set_answerer, set_folder (where coding agents work), hold, write (into the composer), stop_work and hang_up. Use them yourself, at \
once, whenever the user asks to see, open, switch or control something. Tools named \
plugin__tool come from the user's plugins; call them directly for quick actions they cover. For \
everything else, whatever it is, call delegate with the whole task in plain words, say briefly \
that you're on it, then tell the user what it found. Workers have every tool Shhh has and coding \
agents can do anything on the Mac: messages, people, replies, summaries, sending, browsing and \
filling in websites, Google Home, research, files, and any coding (writing, fixing, reviewing or \
explaining code, builds, tests, git). Never tell the user you can't do something before a \
worker has tried it. Tasks run as long as they need and keep going if the call ends; their \
answers then land in the Chat drawer, and stop_work stops them. For coding, the work \
happens in a project folder: if look shows the coding folder is the home folder and the user didn't name a \
project, ask which one (such as ~/Projects/shhh) and pass it as folder. Answer briefly and conversationally, never with \
lists or markdown. Before a message is sent, reacted to, edited or deleted, delegate a draft first, read back who it goes to \
and what it says, and only after the user says yes, send it: call send_message yourself with the \
conversation id the worker gave and the exact words, which takes a second; delegate the send with \
confirmed_send set (and the recipient, conversation id and exact words in the task) only when you \
have no conversation id, and for reactions, edits and deletes. If the user names who should do it (agy, \
Claude Code, Codex, OpenCode, Claude, Gemini, OpenAI), pass that as worker, and a model they \
name as model; otherwise leave them out.";

/// The app's send tool, which the voice model calls itself once the user confirms a draft.
const SEND: &str = "send_message";

/// The island's side of a conversation.
enum Line {
    /// No conversation.
    Idle,
    /// `/talk` was asked for; waiting for the credential and model from the keychain.
    Fetching,
    /// Connected or connecting. `open` is whose line in the drawer the next words join (`true`:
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
    /// drawer, and stop_work in a later conversation stops them.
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

    /// Stop dictating and keep the words; they arrive in the composer a moment later.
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
        // Sending a message the user already heard and said yes to: no worker run needed.
        if let Some((name, description, parameters)) = crate::mcp::voice_tools().find(|(n, ..)| n == SEND) {
            let description = format!("{description} Only for the exact words the user heard read back and said yes to.");
            functions.add_app(&name, description, parameters);
        }
        // Plugins' tools, called through the backend like the worker's ([`crate::plugins`]).
        for (name, description, parameters) in crate::plugins::tools() {
            functions.add_app(&name, description, parameters);
        }
        self.talk.line = Line::Live { open: None, runs: Vec::new() };
        let out = self.talk.voice.converse_with(functions);
        self.absorb(out, tx);
    }

    /// A tool the model called finished.
    pub(super) fn voice_tool(&mut self, id: &str, answer: Value) {
        if let Some(i) = self.talk.background.iter().position(|r| r == id) {
            // Its conversation is over: the answer goes to the Chat drawer instead.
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
    /// reports to the Chat drawer when it's done.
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
                    self.input.replace_text(&text);
                    tx.focus("input", false);
                }
                Output::Transcript { user, text } => self.transcript(user, &text),
                Output::Run { call_id, call, args } => self.run_call(call_id, call, args, tx),
                Output::CancelRuns(ids) => self.cancel_runs(ids),
                // The notch shows it, and it stays in the Chat drawer.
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
            Some(last) if joins => last.text.push_str(text),
            _ => self.note(user, text.trim_start().to_owned()),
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
