//! The driver: runs the voice state machine's effects on the engines, the microphone and the
//! speaker, and turns what they report back into events.
//!
//! The app owns one [`Voice`], calls its methods from the UI thread when the user presses
//! something, calls [`Voice::poll`] whenever the engines' `wake` fires, and acts on the
//! [`Output`]s every call returns.

use std::collections::{BTreeMap, VecDeque};
use std::sync::mpsc::{self, Receiver, TryRecvError};

use serde_json::{Value, json};
use shhh_plugin::Registry;

use crate::audio::{Mic, Speaker};
use crate::engine::{
    Dictation, Heard, LiveEngine, LiveEvent, LiveSession, LiveSetup, Transcriber, Wake,
};
use crate::machine::{Effect, Event, State, step};
use crate::tools::{Call, Functions};

/// What the app must do after a call.
#[derive(Debug, PartialEq)]
pub enum Output {
    /// Show these words so far under the composer (empty clears them).
    ShowPartial(Box<str>),
    /// Put these words in the composer.
    Insert(String),
    /// A line of the conversation, for its drawer.
    Transcript { user: bool, text: String },
    /// Run this plugin call, then answer with [`Voice::tool_result`] and the same `call_id`.
    Run {
        call_id: String,
        call: Call,
        args: Value,
    },
    /// Don't answer these calls any more: the model moved on.
    CancelRuns(Vec<String>),
    /// Tell the user something went wrong.
    Error(String),
}

/// What is running for the current attempt, as the machine's effects opened it.
enum Running {
    Nothing,
    Dictation {
        attempt: u32,
        heard: Receiver<Heard>,
        handle: Box<dyn Dictation>,
    },
    Conversation(Box<Conversation>),
}

struct Conversation {
    attempt: u32,
    events: Receiver<LiveEvent>,
    session: Box<dyn LiveSession>,
    /// Held to keep the microphone open; it feeds the session directly.
    _mic: Option<Mic>,
    speaker: Option<Speaker>,
    functions: Functions,
    /// Calls the app is running: call id to function name, which the answer must repeat.
    calls: BTreeMap<String, String>,
}

/// Shhh's voice: one transcriber for dictation, one live engine for conversation.
pub struct Voice {
    state: State,
    running: Running,
    transcriber: Box<dyn Transcriber>,
    live: Option<Box<dyn LiveEngine>>,
    wake: Wake,
    /// How the next conversation starts: instructions and voice. Its functions are given when
    /// it starts.
    setup: LiveSetup,
}

impl Voice {
    pub fn new(transcriber: Box<dyn Transcriber>, wake: Wake) -> Voice {
        Voice {
            state: State::default(),
            running: Running::Nothing,
            transcriber,
            live: None,
            wake,
            setup: LiveSetup::default(),
        }
    }

    /// Swaps the transcriber. A dictation already running finishes on the old one.
    pub fn set_transcriber(&mut self, transcriber: Box<dyn Transcriber>) {
        self.transcriber = transcriber;
    }

    /// Swaps the live engine (`None` when none is set up, such as no API key yet).
    pub fn set_live_engine(&mut self, engine: Option<Box<dyn LiveEngine>>) {
        self.live = engine;
    }

    /// Sets the instructions and voice for the next conversation.
    pub fn set_persona(&mut self, instructions: String, voice: Option<String>) {
        self.setup.instructions = instructions;
        self.setup.voice = voice;
    }

    pub fn state(&self) -> &State {
        &self.state
    }

    pub fn transcriber(&self) -> &dyn Transcriber {
        &*self.transcriber
    }

    pub fn dictate(&mut self) -> Vec<Output> {
        self.run(Event::Dictate, None)
    }

    pub fn stop(&mut self) -> Vec<Output> {
        self.run(Event::Stop, None)
    }

    pub fn cancel(&mut self) -> Vec<Output> {
        self.run(Event::Cancel, None)
    }

    /// Starts a conversation that can use everything the turned-on plugins in `registry` offer.
    pub fn converse(&mut self, registry: &Registry) -> Vec<Output> {
        self.converse_with(Functions::from_registry(registry))
    }

    /// Starts a conversation that can call `functions`: plugin contributions, the app's own
    /// tools, or both.
    pub fn converse_with(&mut self, functions: Functions) -> Vec<Output> {
        self.run(Event::Converse, Some(functions))
    }

    pub fn hangup(&mut self) -> Vec<Output> {
        self.run(Event::Hangup, None)
    }

    /// Sends text in a conversation, as if said.
    pub fn say(&mut self, text: &str) {
        if let Running::Conversation(c) = &mut self.running {
            c.session.send_text(text);
        }
    }

    /// Answers a [`Output::Run`]. A call the model already dropped is ignored.
    pub fn tool_result(&mut self, call_id: &str, result: Value) {
        if let Running::Conversation(c) = &mut self.running
            && let Some(name) = c.calls.remove(call_id)
        {
            c.session.tool_result(call_id, &name, result);
        }
    }

    /// Reads what the engines reported. Call it whenever their `wake` fires.
    pub fn poll(&mut self) -> Vec<Output> {
        let mut out = Vec::new();
        loop {
            let event = match &self.running {
                Running::Nothing => break,
                Running::Dictation { attempt, heard, .. } => match heard.try_recv() {
                    Ok(heard) => Event::Heard {
                        attempt: *attempt,
                        heard,
                    },
                    Err(TryRecvError::Empty | TryRecvError::Disconnected) => break,
                },
                Running::Conversation(c) => match c.events.try_recv() {
                    Ok(event) => Event::Live {
                        attempt: c.attempt,
                        event,
                    },
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => Event::Live {
                        attempt: c.attempt,
                        event: LiveEvent::Closed("The conversation ended".into()),
                    },
                },
            };
            out.extend(self.run(event, None));
        }
        out
    }

    fn run(&mut self, event: Event, mut functions: Option<Functions>) -> Vec<Output> {
        let mut out = Vec::new();
        // Effects can raise events of their own (a conversation whose microphone won't open
        // hangs up); they run after the event that caused them.
        let mut queue = VecDeque::from([event]);
        while let Some(event) = queue.pop_front() {
            for effect in step(&mut self.state, event) {
                self.apply(effect, &mut functions, &mut out, &mut queue);
            }
        }
        // A dictation that ended has nothing more to say.
        if matches!(self.state, State::Idle { .. })
            && matches!(self.running, Running::Dictation { .. })
        {
            self.running = Running::Nothing;
        }
        out
    }

    fn apply(
        &mut self,
        effect: Effect,
        functions: &mut Option<Functions>,
        out: &mut Vec<Output>,
        queue: &mut VecDeque<Event>,
    ) {
        match effect {
            Effect::StartDictation(attempt) => {
                let (tx, heard) = mpsc::channel();
                let handle = self.transcriber.start(tx, self.wake.clone());
                self.running = Running::Dictation {
                    attempt,
                    heard,
                    handle,
                };
            }
            Effect::StopDictation => {
                if let Running::Dictation { handle, .. } = &mut self.running {
                    handle.stop();
                }
            }
            Effect::CancelDictation => {
                if let Running::Dictation { handle, .. } = &mut self.running {
                    handle.cancel();
                }
            }
            Effect::ShowPartial(text) => out.push(Output::ShowPartial(text)),
            Effect::Insert(words) => out.push(Output::Insert(words)),
            Effect::Connect(attempt) => self.connect(attempt, functions.take(), out, queue),
            Effect::Hangup => {
                if let Running::Conversation(c) = &mut self.running {
                    c._mic = None;
                    c.session.close();
                }
            }
            Effect::Release => self.running = Running::Nothing,
            Effect::Play(pcm) => {
                if let Running::Conversation(c) = &self.running
                    && let Some(speaker) = &c.speaker
                {
                    speaker.play(&pcm);
                }
            }
            Effect::FlushSpeaker => {
                if let Running::Conversation(c) = &self.running
                    && let Some(speaker) = &c.speaker
                {
                    speaker.flush();
                }
            }
            Effect::Transcript { user, text } => out.push(Output::Transcript { user, text }),
            Effect::RunTool { id, name, args } => self.run_tool(id, name, args, out),
            Effect::CancelTools(ids) => {
                if let Running::Conversation(c) = &mut self.running {
                    for id in &ids {
                        c.calls.remove(id);
                    }
                }
                out.push(Output::CancelRuns(ids));
            }
            Effect::ShowError(why) => out.push(Output::Error(why)),
        }
    }

    fn connect(
        &mut self,
        attempt: u32,
        functions: Option<Functions>,
        out: &mut Vec<Output>,
        queue: &mut VecDeque<Event>,
    ) {
        let functions = functions.unwrap_or_default();
        let (tx, events) = mpsc::channel();
        let Some(engine) = &self.live else {
            // No engine: the conversation closes at once, which the machine shows as an error.
            drop(tx);
            self.running = Running::Conversation(Box::new(Conversation {
                attempt,
                events,
                session: Box::new(Closed),
                _mic: None,
                speaker: None,
                functions,
                calls: BTreeMap::new(),
            }));
            let event = LiveEvent::Closed("Set up a conversation engine in Settings first".into());
            queue.push_back(Event::Live { attempt, event });
            return;
        };
        let mut setup = self.setup.clone();
        setup.functions = functions.declarations.clone();
        let session = engine.connect(setup, tx, self.wake.clone());
        let devices = Speaker::open()
            .and_then(|speaker| Mic::open(session.audio_input()).map(|mic| (mic, speaker)));
        let (mic, speaker) = match devices {
            Ok((mic, speaker)) => (Some(mic), Some(speaker)),
            Err(why) => {
                out.push(Output::Error(why));
                queue.push_back(Event::Hangup);
                (None, None)
            }
        };
        self.running = Running::Conversation(Box::new(Conversation {
            attempt,
            events,
            session,
            _mic: mic,
            speaker,
            functions,
            calls: BTreeMap::new(),
        }));
    }

    fn run_tool(&mut self, id: String, name: String, args: Value, out: &mut Vec<Output>) {
        let Running::Conversation(c) = &mut self.running else {
            return;
        };
        match c.functions.resolve(&name).cloned() {
            Some(call) => {
                // Bounded by the model: it waits for answers before it asks for many more.
                c.calls.insert(id.clone(), name);
                out.push(Output::Run {
                    call_id: id,
                    call,
                    args,
                });
            }
            None => c
                .session
                .tool_result(&id, &name, json!({ "error": "No such function" })),
        }
    }
}

/// The session of a conversation that never connected.
struct Closed;

impl LiveSession for Closed {
    fn audio_input(&self) -> crate::engine::AudioSink {
        std::sync::Arc::new(|_: &[i16]| {})
    }
    fn send_text(&mut self, _: &str) {}
    fn tool_result(&mut self, _: &str, _: &str, _: Value) {}
    fn close(&mut self) {}
}
