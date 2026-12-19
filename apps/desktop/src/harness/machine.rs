//! One delegated run as an explicit state machine: the worker thinks, asks for tools, Shhh runs
//! them, and round again until it answers or runs out of steps. [`step`] does no I/O; the
//! driver in [`super`] runs its effects and feeds the outcomes back in.
//!
//! ```text
//!            Replied(Calls)              all ToolDone
//!   Thinking ──────────────▶ Working ─────────────────▶ Thinking (next step)
//!      │ Replied(Answer) ▶ Done
//!      └ Replied(Failed) / out of steps ▶ Failed
//! ```

use serde_json::Value;

/// The most times a worker is asked, so a confused run can't loop for ever.
pub const MAX_STEPS: u8 = 12;

/// A tool the worker asked for.
#[derive(Clone, Debug)]
pub struct ToolCall {
    pub id: String,
    pub name: String,
    pub input: Value,
}

/// What a worker's turn came back with.
#[derive(Debug)]
pub enum Reply {
    Answer(String),
    Calls(Vec<ToolCall>),
    Failed(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    /// The worker is taking turn `step`.
    Thinking { step: u8 },
    /// Turn `step` asked for tools; `waiting` of them are still running.
    Working { step: u8, waiting: usize },
    Done,
    Failed,
}

#[derive(Debug)]
pub enum Event {
    Replied(Reply),
    /// One of the turn's tools finished (its result is already with the worker).
    ToolDone,
}

#[derive(Debug)]
pub enum Effect {
    /// Ask the worker for its next turn.
    Ask,
    RunTool(ToolCall),
    Finish(String),
    Fail(String),
}

pub fn step(state: &mut State, event: Event) -> Vec<Effect> {
    let (next, fx) = match (*state, event) {
        (State::Thinking { .. }, Event::Replied(Reply::Answer(text))) => (State::Done, vec![Effect::Finish(text)]),
        (State::Thinking { .. }, Event::Replied(Reply::Failed(why))) => (State::Failed, vec![Effect::Fail(why)]),
        (State::Thinking { step }, Event::Replied(Reply::Calls(calls))) if calls.is_empty() => {
            (State::Thinking { step }, vec![Effect::Ask])
        }
        (State::Thinking { step }, Event::Replied(Reply::Calls(calls))) => {
            let waiting = calls.len();
            (State::Working { step, waiting }, calls.into_iter().map(Effect::RunTool).collect())
        }
        (State::Working { step, waiting }, Event::ToolDone) if waiting > 1 => {
            (State::Working { step, waiting: waiting - 1 }, Vec::new())
        }
        (State::Working { step, .. }, Event::ToolDone) if step + 1 >= MAX_STEPS => {
            (State::Failed, vec![Effect::Fail("That took too many steps; try a narrower ask.".into())])
        }
        (State::Working { step, .. }, Event::ToolDone) => {
            (State::Thinking { step: step + 1 }, vec![Effect::Ask])
        }
        (same, _) => (same, Vec::new()),
    };
    *state = next;
    fx
}
