//! The two kinds of voice engine, as traits, so Shhh can swap one for another.
//!
//! - A [`Transcriber`] turns speech into words for the composer: press, talk, get text. Hex is the
//!   first (`crate::hex`); Apple's on-device speech or a cloud model would be others.
//! - A [`LiveEngine`] holds a spoken conversation: audio goes both ways, the user can interrupt,
//!   and the model can call tools mid-sentence. Gemini Live is the first (`crate::gemini`);
//!   OpenAI's Realtime API would be another.
//!
//! Engines run their own threads and report on a [`Sender`]; the nucleus drains the receiver in
//! its frame loop and feeds what it reads to the voice state machine (`crate::machine`). Nothing
//! here blocks the UI thread.

use std::sync::mpsc::Sender;

/// What a dictation heard, in order: [`Heard::Ready`], any [`Heard::Partial`]s, then
/// [`Heard::Words`] or [`Heard::Failed`]. A cancelled dictation ends with nothing.
#[derive(Clone, Debug, PartialEq)]
pub enum Heard {
    /// The engine is listening.
    Ready,
    /// The words so far: `stable` won't change, `tentative` may.
    Partial { stable: String, tentative: String },
    /// The finished transcript.
    Words(String),
    /// Why there are no words, as the user should read it.
    Failed(String),
}

/// A speech-to-text engine.
pub trait Transcriber: Send + Sync {
    /// A stable id for settings (`"hex"`).
    fn id(&self) -> &'static str;
    /// What the settings list shows (`"Hex"`).
    fn name(&self) -> &'static str;
    /// Starts one dictation. What it hears goes to `heard`; `wake` is called after each send so
    /// the window drains it. The returned handle finishes or throws the recording away.
    fn start(&self, heard: Sender<Heard>, wake: Wake) -> Box<dyn Dictation>;
}

/// One running dictation.
pub trait Dictation: Send {
    /// Finish: the words come as [`Heard::Words`].
    fn stop(&mut self);
    /// Throw the recording away: nothing more comes.
    fn cancel(&mut self);
}

/// Called from an engine's thread after it sends something, to wake the window.
pub type Wake = std::sync::Arc<dyn Fn() + Send + Sync>;

/// A function the live model may call: one plugin tool. `parameters` is a JSON Schema object.
#[derive(Clone, Debug, PartialEq)]
pub struct FunctionDecl {
    pub name: String,
    pub description: String,
    pub parameters: serde_json::Value,
}

/// How a conversation starts.
#[derive(Clone, Debug, Default)]
pub struct LiveSetup {
    /// Who the assistant is and how it talks.
    pub instructions: String,
    /// What it can do: every tool turned-on plugins contribute (`crate::tools`).
    pub functions: Vec<FunctionDecl>,
    /// A voice name the engine knows, or `None` for its default.
    pub voice: Option<String>,
}

/// What a live conversation reports, in the order it happens.
#[derive(Clone, Debug, PartialEq)]
pub enum LiveEvent {
    /// Connected and set up: audio can flow.
    Ready,
    /// Text of what the user said so far in this turn.
    UserText(String),
    /// Some of the assistant's spoken reply: mono 16-bit PCM at [`LiveEvent::AUDIO_RATE`].
    Audio(Vec<i16>),
    /// Text of what the assistant is saying.
    AssistantText(String),
    /// The model wants a tool run. Answer with [`LiveSession::tool_result`].
    ToolCall {
        id: String,
        name: String,
        args: serde_json::Value,
    },
    /// The model dropped tool calls it asked for (the user moved on).
    ToolCallsCancelled(Vec<String>),
    /// The user spoke over the assistant: stop playing what is queued.
    Interrupted,
    /// The assistant finished its turn.
    TurnComplete,
    /// The conversation ended, with why.
    Closed(String),
}

impl LiveEvent {
    /// The sample rate of [`LiveEvent::Audio`].
    pub const AUDIO_RATE: u32 = 24_000;
}

/// A speech-to-speech engine.
pub trait LiveEngine: Send + Sync {
    /// A stable id for settings (`"gemini-live"`).
    fn id(&self) -> &'static str;
    /// What the settings list shows (`"Gemini Live"`).
    fn name(&self) -> &'static str;
    /// Opens a conversation. Events go to `events`, `wake` is called after each.
    fn connect(
        &self,
        setup: LiveSetup,
        events: Sender<LiveEvent>,
        wake: Wake,
    ) -> Box<dyn LiveSession>;
}

/// One open conversation. Every call returns at once; the engine's thread does the work.
pub trait LiveSession: Send {
    /// Where the user's voice goes: mono 16-bit PCM at [`INPUT_RATE`]. The microphone's
    /// callback calls it from the audio thread, so audio never waits on the UI.
    fn audio_input(&self) -> AudioSink;
    /// Something typed instead of said.
    fn send_text(&mut self, text: &str);
    /// The answer to a [`LiveEvent::ToolCall`].
    fn tool_result(&mut self, id: &str, name: &str, result: serde_json::Value);
    /// Hang up. A [`LiveEvent::Closed`] follows.
    fn close(&mut self);
}

/// The sample rate an [`AudioSink`] takes.
pub const INPUT_RATE: u32 = 16_000;

/// Takes the user's voice from any thread.
pub type AudioSink = std::sync::Arc<dyn Fn(&[i16]) + Send + Sync>;
