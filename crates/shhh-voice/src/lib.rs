//! Shhh's voice: part of the nucleus, with the engines behind it swappable.
//!
//! Voice is core to Shhh, so it isn't a plugin: it can't be turned off, it owns the microphone,
//! the speaker and turn-taking, and it hands what the user says to plugins. What does the
//! listening and talking is an **engine** behind a trait, so a better one can replace it with
//! a setting:
//!
//! - **Dictation** ([`Transcriber`]): press, talk, and the words land in the composer.
//!   [`HexTranscriber`] runs it on [Hex](https://github.com/anomalyco/hex), on-device.
//! - **Conversation** ([`LiveEngine`]): talk back and forth, interrupt, and let the assistant act.
//!   [`GeminiLive`] runs it on the Gemini Live API. Every tool, command and coding agent that
//!   turned-on plugins contribute becomes a function the model can call mid-conversation
//!   ([`tools`]).
//!
//! [`Voice`] is the driver the app holds. [`machine`] is its explicit state machine: dictating,
//! finishing, connecting, conversing (listening or speaking), hanging up.

#![forbid(unsafe_code)]

mod audio;
pub mod engine;
mod gemini;
mod hex;
pub mod machine;
pub mod tools;
mod voice;

pub use audio::{Mic, Speaker};
pub use engine::{
    AudioSink, Dictation, FunctionDecl, Heard, LiveEngine, LiveEvent, LiveSession, LiveSetup,
    Transcriber, Wake,
};
pub use gemini::{Credential as GeminiCredential, DEFAULT_MODEL as GEMINI_DEFAULT_MODEL, DUPLEX_MODEL as GEMINI_DUPLEX_MODEL, GeminiDuplex, GeminiLive};
pub use hex::HexTranscriber;
pub use voice::{Output, Voice};
