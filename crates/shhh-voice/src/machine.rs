//! The voice state machine: dictation and conversation, one at a time.
//!
//! One [`State`], one [`step`]. `step` does no I/O: it returns [`Effect`]s for the driver
//! (`crate::Voice`) to run, and the driver feeds what engines report back in as [`Event`]s.
//! Each dictation or conversation gets an `attempt` number, and events from an older one are
//! dropped, so a late answer can never land in a newer recording.
//!
//! ```text
//!         Dictate                Stop                 Words / Failed
//!   Idle ─────────▶ Dictating ─────────▶ Finishing ───────────────────▶ Idle
//!    │ ▲   Cancel ◀────┘ └──── Failed ───────────────────────────────▶ Idle (with the error)
//!    │ │
//!    │ │ Closed                                   Ready
//!    │ └───────── Hanging ◀── Hangup ── Connecting ─────▶ Conversing { Listening ⇄ Speaking }
//!    └─ Converse ──────────────────────────▶ ┘                           │ Hangup / Closed
//!                                                                         ▼
//!                                                                   Hanging / Idle
//! ```

use crate::engine::{Heard, LiveEvent};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum State {
    /// Nothing is listening. `last` is the last attempt started, so the next one differs from
    /// anything still in flight.
    Idle { last: u32 },
    /// A transcriber is recording; `partial` is what it heard so far.
    Dictating { attempt: u32, partial: Box<str> },
    /// Stop was pressed; waiting for the final words.
    Finishing { attempt: u32 },
    /// A live engine is connecting.
    Connecting { attempt: u32 },
    /// In a conversation.
    Conversing { attempt: u32, turn: Turn },
    /// Hung up; waiting for the engine to close.
    Hanging { attempt: u32 },
}

impl Default for State {
    fn default() -> Self {
        State::Idle { last: 0 }
    }
}

/// Who has the floor in a conversation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Turn {
    /// The user may talk; the assistant is quiet.
    Listening,
    /// The assistant is talking (or running a tool before it does).
    Speaking,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    /// Start dictating (the mic button, or the shortcut pressed).
    Dictate,
    /// Finish the dictation and keep the words.
    Stop,
    /// Throw the dictation away.
    Cancel,
    /// Start a conversation.
    Converse,
    /// End the conversation.
    Hangup,
    /// What the transcriber of dictation `attempt` heard.
    Heard { attempt: u32, heard: Heard },
    /// What the live engine of conversation `attempt` said.
    Live { attempt: u32, event: LiveEvent },
}

/// Work for the driver, in order.
#[derive(Clone, Debug, PartialEq)]
pub enum Effect {
    /// Start dictation `attempt` on the chosen transcriber.
    StartDictation(u32),
    /// Tell the running dictation to finish.
    StopDictation,
    /// Tell the running dictation to throw its recording away.
    CancelDictation,
    /// Show the words so far under the composer.
    ShowPartial(Box<str>),
    /// Put the finished words in the composer.
    Insert(String),
    /// Connect conversation `attempt` on the chosen live engine, and open the mic into it.
    Connect(u32),
    /// Close the microphone and hang up the conversation.
    Hangup,
    /// Drop the conversation's engine, mic and speaker (it closed).
    Release,
    /// Play some of the assistant's reply.
    Play(Vec<i16>),
    /// Stop playing what is queued: the user spoke over the assistant.
    FlushSpeaker,
    /// Show a line of the conversation's transcript.
    Transcript { user: bool, text: String },
    /// Run a plugin tool and answer the engine with its result.
    RunTool {
        id: String,
        name: String,
        args: serde_json::Value,
    },
    /// The engine dropped these tool calls: don't answer them.
    CancelTools(Vec<String>),
    /// Tell the user something went wrong.
    ShowError(String),
}

/// Moves `state` on `event` and returns what the driver must do. Events that don't apply to the
/// current state, and events from an older attempt, change nothing.
pub fn step(state: &mut State, event: Event) -> Vec<Effect> {
    use Event as E;
    use State as S;
    let (next, effects) = match (&*state, event) {
        (S::Idle { last }, E::Dictate) => {
            let attempt = last.wrapping_add(1);
            (
                S::Dictating {
                    attempt,
                    partial: "".into(),
                },
                vec![Effect::StartDictation(attempt)],
            )
        }
        (S::Dictating { attempt, .. }, E::Stop) => (
            S::Finishing { attempt: *attempt },
            vec![Effect::StopDictation],
        ),
        (S::Dictating { attempt, .. } | S::Finishing { attempt }, E::Cancel) => (
            S::Idle { last: *attempt },
            vec![Effect::CancelDictation, Effect::ShowPartial("".into())],
        ),
        (S::Dictating { attempt, .. }, E::Heard { attempt: a, heard }) if *attempt == a => {
            match heard {
                Heard::Ready => return vec![],
                Heard::Partial { stable, tentative } => {
                    let mut text = stable;
                    text.push_str(&tentative);
                    let partial: Box<str> = text.into();
                    (
                        S::Dictating {
                            attempt: a,
                            partial: partial.clone(),
                        },
                        vec![Effect::ShowPartial(partial)],
                    )
                }
                Heard::Words(words) => (
                    S::Idle { last: a },
                    vec![Effect::ShowPartial("".into()), Effect::Insert(words)],
                ),
                Heard::Failed(why) => (
                    S::Idle { last: a },
                    vec![Effect::ShowPartial("".into()), Effect::ShowError(why)],
                ),
            }
        }
        (S::Finishing { attempt }, E::Heard { attempt: a, heard }) if *attempt == a => {
            match heard {
                Heard::Ready | Heard::Partial { .. } => return vec![],
                Heard::Words(words) => (
                    S::Idle { last: a },
                    vec![Effect::ShowPartial("".into()), Effect::Insert(words)],
                ),
                Heard::Failed(why) => (
                    S::Idle { last: a },
                    vec![Effect::ShowPartial("".into()), Effect::ShowError(why)],
                ),
            }
        }

        (S::Idle { last }, E::Converse) => {
            let attempt = last.wrapping_add(1);
            (S::Connecting { attempt }, vec![Effect::Connect(attempt)])
        }
        (S::Connecting { attempt } | S::Conversing { attempt, .. }, E::Hangup) => (
            S::Hanging { attempt: *attempt },
            vec![Effect::Hangup, Effect::FlushSpeaker],
        ),
        (S::Connecting { attempt }, E::Live { attempt: a, event }) if *attempt == a => {
            match event {
                LiveEvent::Ready => (
                    S::Conversing {
                        attempt: a,
                        turn: Turn::Listening,
                    },
                    vec![],
                ),
                LiveEvent::Closed(why) => (
                    S::Idle { last: a },
                    vec![Effect::Release, Effect::ShowError(why)],
                ),
                _ => return vec![],
            }
        }
        (S::Conversing { attempt, .. }, E::Live { attempt: a, event }) if *attempt == a => {
            return converse(state, a, event);
        }
        (
            S::Hanging { attempt },
            E::Live {
                attempt: a,
                event: LiveEvent::Closed(_),
            },
        ) if *attempt == a => (S::Idle { last: a }, vec![Effect::Release]),
        _ => return vec![],
    };
    *state = next;
    effects
}

fn converse(state: &mut State, attempt: u32, event: LiveEvent) -> Vec<Effect> {
    let speaking = State::Conversing {
        attempt,
        turn: Turn::Speaking,
    };
    let listening = State::Conversing {
        attempt,
        turn: Turn::Listening,
    };
    let (next, effects) = match event {
        LiveEvent::Ready => return vec![],
        LiveEvent::UserText(text) => (state.clone(), vec![Effect::Transcript { user: true, text }]),
        LiveEvent::Audio(pcm) => (speaking, vec![Effect::Play(pcm)]),
        LiveEvent::AssistantText(text) => (
            state.clone(),
            vec![Effect::Transcript { user: false, text }],
        ),
        LiveEvent::ToolCall { id, name, args } => {
            (speaking, vec![Effect::RunTool { id, name, args }])
        }
        LiveEvent::ToolCallsCancelled(ids) => (state.clone(), vec![Effect::CancelTools(ids)]),
        LiveEvent::Interrupted => (listening, vec![Effect::FlushSpeaker]),
        LiveEvent::TurnComplete => (listening, vec![]),
        LiveEvent::Closed(why) => (
            State::Idle { last: attempt },
            vec![Effect::Release, Effect::ShowError(why)],
        ),
    };
    *state = next;
    effects
}
