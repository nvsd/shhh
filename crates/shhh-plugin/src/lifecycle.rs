//! The state machine the harness runs each turned-on plugin through.
//!
//! One [`State`] per plugin, one [`step`] that moves it. `step` does no I/O: it returns the
//! [`Effect`]s (start the process, stop it, arm or cancel the retry timer) for the harness to
//! run, and the harness feeds results back in as [`Event`]s, timers included.
//!
//! ```text
//!            TurnOn               Ready
//!   Off ─────────────▶ Starting ─────────▶ Running
//!    ▲                 │   ▲                 │
//!    │          Exited │   │ RetryDue        │ Exited
//!    │                 ▼   │                 │
//!    │ TurnOff        Backoff ◀──────────────┘
//!    └──────────────── │
//!                      │ Exited after the last attempt
//!                      ▼
//!                    Failed ── TurnOn ──▶ Starting
//!
//!   Starting / Running ── TurnOff ──▶ Stopping ── Exited ──▶ Off (or Starting, if turned
//!   back on while it was stopping)
//! ```

use std::time::Duration;

/// Starts in a row that may fail before the plugin is marked failed. A plugin that reaches
/// [`State::Running`] starts counting again from one.
pub const MAX_ATTEMPTS: u32 = 6;
/// First retry delay; doubles per attempt.
const FIRST_RETRY: Duration = Duration::from_secs(1);
/// Longest retry delay.
const MAX_RETRY: Duration = Duration::from_secs(5 * 60);

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum State {
    /// Turned off, nothing running.
    #[default]
    Off,
    /// The process (or built-in connector) is starting; `attempt` counts from 1.
    Starting { attempt: u32 },
    /// Up and answering.
    Running,
    /// It stopped on its own; the retry timer is armed.
    Backoff { attempt: u32 },
    /// Turned off while it was up; waiting for it to exit.
    Stopping { then_start: bool },
    /// Gave up after [`MAX_ATTEMPTS`]; turning it on again starts over.
    Failed { reason: Box<str> },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    /// The user turned the plugin on.
    TurnOn,
    /// The user turned the plugin off.
    TurnOff,
    /// The plugin finished its handshake (ACP `initialize`, MCP `initialize`, or the built-in
    /// connector's first connect).
    Ready,
    /// The process exited or the connector stopped, for `reason`.
    Exited { reason: Box<str> },
    /// The retry timer fired.
    RetryDue,
}

/// Work for the harness to do after a step, in order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Effect {
    /// Start the plugin's process or connector.
    Start,
    /// Ask the plugin to stop; an [`Event::Exited`] follows.
    Stop,
    /// Arm the retry timer; an [`Event::RetryDue`] follows unless cancelled.
    ArmRetry(Duration),
    CancelRetry,
}

/// Moves `state` on `event` and returns what the harness must do. Events that don't apply to
/// the current state (a late `Ready`, a second `TurnOn`) change nothing.
pub fn step(state: &mut State, event: Event) -> Vec<Effect> {
    use Event as E;
    use State as S;
    let (next, effects) = match (&*state, event) {
        (S::Off | S::Failed { .. }, E::TurnOn) => (S::Starting { attempt: 1 }, vec![Effect::Start]),

        (S::Starting { .. }, E::Ready) => (S::Running, vec![]),

        (S::Starting { attempt }, E::Exited { reason }) => after_exit(*attempt, reason),
        (S::Running, E::Exited { reason }) => after_exit(1, reason),

        (S::Backoff { attempt }, E::RetryDue) => (
            S::Starting {
                attempt: attempt + 1,
            },
            vec![Effect::Start],
        ),
        (S::Backoff { .. }, E::TurnOff) => (S::Off, vec![Effect::CancelRetry]),

        (S::Starting { .. } | S::Running, E::TurnOff) => {
            (S::Stopping { then_start: false }, vec![Effect::Stop])
        }
        (S::Stopping { .. }, E::TurnOn) => (S::Stopping { then_start: true }, vec![]),
        (S::Stopping { .. }, E::TurnOff) => (S::Stopping { then_start: false }, vec![]),
        (S::Stopping { then_start: true }, E::Exited { .. }) => {
            (S::Starting { attempt: 1 }, vec![Effect::Start])
        }
        (S::Stopping { then_start: false }, E::Exited { .. }) => (S::Off, vec![]),

        (S::Failed { .. }, E::TurnOff) => (S::Off, vec![]),

        _ => return Vec::new(),
    };
    *state = next;
    effects
}

/// The plugin stopped on its own after `attempt` starts in a row.
fn after_exit(attempt: u32, reason: Box<str>) -> (State, Vec<Effect>) {
    if attempt >= MAX_ATTEMPTS {
        (State::Failed { reason }, vec![])
    } else {
        (
            State::Backoff { attempt },
            vec![Effect::ArmRetry(retry_delay(attempt))],
        )
    }
}

/// 1 s, 2 s, 4 s, … up to five minutes.
fn retry_delay(attempt: u32) -> Duration {
    let factor = 1u32 << attempt.saturating_sub(1).min(16);
    FIRST_RETRY.saturating_mul(factor).min(MAX_RETRY)
}

impl State {
    /// Whether the plugin is on from the user's point of view (anything but off or failed).
    pub fn is_on(&self) -> bool {
        !matches!(
            self,
            State::Off | State::Failed { .. } | State::Stopping { then_start: false }
        )
    }
}
