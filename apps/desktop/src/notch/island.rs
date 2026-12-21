//! The island's state machine: its shapes, what moves it, and the one transition function.

/// How long the pointer may be gone before an open island with nothing typed folds away.
const LEAVE_GRACE: f64 = 0.5;
/// How long a new message shows before the island folds back into the notch.
const ARRIVAL_SHOW: f64 = 4.0;
/// How long a problem stays dropped down.
const PROBLEM_SHOW: f64 = 6.0;
/// How long the wings stay out on a hover before folding on their own.
const PEEK_SHOW: f64 = 6.0;

// ── State machine ───────────────────────────────────────────────────────────────────────────

/// What the open island shows under the composer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Drawer {
    /// Everything that came in, one timeline: messages, agents, sign-in alerts and Shhh's own
    /// conversation, newest first.
    Feed,
    /// Your conversation with Shhh, opened from its row in the feed. Back returns to the feed.
    Chat,
}

/// Where the pointer is, while the island is open.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Pointer {
    Inside,
    /// Gone since `at` (seconds on the app clock).
    Gone { at: f64 },
}

/// Whether a spoken conversation goes on while the island is open. Using the app never ends
/// it: folding goes back to the pill instead of the notch, and only hanging up (the round
/// button, `/talk`, or the voice model's own hang_up) stops it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OnCall {
    No,
    /// Still connecting: it can't hear yet.
    Connecting,
    Yes,
}

/// The island's shape, and so what it shows.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Island {
    /// Exactly the notch: invisible.
    Rest,
    /// Wings beside the camera since `at`: what is waiting, at a glance. They fold on their
    /// own after a while, in case the pointer left without the island hearing (a Space switch).
    Peek { at: f64 },
    /// The composer under the camera, with a drawer below it when one is chosen. `call` says
    /// whether a spoken conversation goes on behind it (the voice model opened it).
    Open { drawer: Option<Drawer>, pointer: Pointer, call: OnCall },
    /// A pill around the camera with a live waveform: Shhh is taking down what you say.
    Listening,
    /// The pill, quiet and grey: a conversation is connecting and can't hear you yet.
    Connecting,
    /// The same pill in another colour: a spoken conversation with Shhh, connected and hearing.
    Talking,
    /// Dropped down to show the newest message, since `at` (seconds on the app clock).
    Arrival { at: f64 },
    /// Dropped down in red since `at`: something isn't working ([`Notch::problem`]).
    Problem { at: f64 },
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Event {
    Enter { now: f64 },
    Leave { now: f64 },
    Press,
    Escape,
    Mic,
    /// `/talk`: start a conversation.
    Talk,
    /// The conversation connected: it hears you now.
    VoiceReady,
    /// Dictation or the conversation stopped on its own (an error, the other side hung up).
    VoiceEnded,
    /// The person (or the voice model) ended the conversation.
    Hangup,
    /// The voice model opened a drawer while talking.
    Show(Drawer),
    /// The voice model put the island away: back to the talking pill, or into the notch.
    Fold,
    Sent,
    /// A message arrived at `now` and nothing is holding it back.
    Arrive { now: f64 },
    /// Something stopped working at `now` ([`crate::problems`]).
    Fail { now: f64 },
    /// A timer came due. `typing` says whether the composer holds text.
    Tick { now: f64, typing: bool },
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Effect {
    FocusInput,
    WakeAfter(f64),
    /// Start dictating.
    Listen,
    /// Listening ended: put what was heard in the composer.
    Transcribe,
    /// Listening was dismissed: throw the words away.
    CancelListen,
    /// Start a conversation.
    Converse,
    /// End the conversation.
    Hangup,
    /// The arrival was clicked: reply to it.
    OpenNewest,
}

/// The open island with nothing on call, the pointer inside.
fn open(drawer: Drawer) -> Island {
    Island::Open { drawer: Some(drawer), pointer: Pointer::Inside, call: OnCall::No }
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
            open(Drawer::Feed)
        }
        // On a call, the round button hangs up; dictating waits until the call is over.
        (Open { drawer, pointer, call: OnCall::Connecting | OnCall::Yes }, Event::Talk | Event::Hangup) => {
            fx.push(Effect::Hangup);
            fx.push(Effect::FocusInput);
            Open { drawer: drawer.or(Some(Drawer::Chat)), pointer, call: OnCall::No }
        }
        (Open { call: OnCall::Connecting | OnCall::Yes, .. }, Event::Mic) => *island,
        (Rest | Peek { .. } | Arrival { .. } | Problem { .. } | Open { .. }, Event::Mic) => {
            fx.push(Effect::Listen);
            Listening
        }
        (Rest | Peek { .. } | Arrival { .. } | Problem { .. } | Open { .. }, Event::Talk) => {
            fx.push(Effect::Converse);
            Connecting
        }
        (Connecting, Event::VoiceReady) => Talking,
        (Rest | Peek { .. } | Arrival { .. }, Event::Arrive { now }) => {
            fx.push(Effect::WakeAfter(ARRIVAL_SHOW));
            Arrival { at: now }
        }
        (Arrival { .. }, Event::Press) => {
            fx.push(Effect::OpenNewest);
            fx.push(Effect::FocusInput);
            open(Drawer::Feed)
        }
        (Arrival { at }, Event::Tick { now, .. }) if now - at >= ARRIVAL_SHOW => Rest,
        (Arrival { .. }, Event::Escape) => Rest,
        (Rest | Peek { .. } | Arrival { .. } | Problem { .. }, Event::Fail { now }) => {
            fx.push(Effect::WakeAfter(PROBLEM_SHOW));
            Problem { at: now }
        }
        (Problem { .. }, Event::Press) => {
            fx.push(Effect::FocusInput);
            open(Drawer::Chat)
        }
        (Problem { at }, Event::Tick { now, .. }) if now - at >= PROBLEM_SHOW => Rest,
        (Problem { .. }, Event::Escape) => Rest,
        (Open { drawer, call, .. }, Event::Enter { .. }) => Open { drawer, pointer: Pointer::Inside, call },
        (Open { drawer, call, .. }, Event::Leave { now }) => {
            fx.push(Effect::WakeAfter(LEAVE_GRACE));
            Open { drawer, pointer: Pointer::Gone { at: now }, call }
        }
        (Open { pointer: Pointer::Gone { at }, call, .. }, Event::Tick { now, typing: false }) if now - at >= LEAVE_GRACE => {
            folded(call)
        }
        // Escape backs out a level at a time: Shhh's conversation to the feed, the feed to
        // the bare composer, then the island folds.
        (Open { drawer: Some(Drawer::Chat), pointer, call }, Event::Escape) => Open { drawer: Some(Drawer::Feed), pointer, call },
        (Open { drawer: Some(Drawer::Feed), pointer, call }, Event::Escape) => Open { drawer: None, pointer, call },
        (Open { drawer: None, call, .. }, Event::Escape) => folded(call),
        (Open { pointer, call, .. }, Event::Sent) => {
            fx.push(Effect::FocusInput);
            Open { drawer: Some(Drawer::Chat), pointer, call }
        }
        (Open { pointer, call, .. }, Event::Show(drawer)) => Open { drawer: Some(drawer), pointer, call },
        (Talking, Event::Show(drawer)) => Open { drawer: Some(drawer), pointer: Pointer::Inside, call: OnCall::Yes },
        (Connecting, Event::Show(drawer)) => Open { drawer: Some(drawer), pointer: Pointer::Inside, call: OnCall::Connecting },
        (Open { drawer, pointer, call: OnCall::Connecting }, Event::VoiceReady) => Open { drawer, pointer, call: OnCall::Yes },
        (Open { call, .. }, Event::Fold) => folded(call),
        (Open { drawer, pointer, call: OnCall::Connecting | OnCall::Yes }, Event::VoiceEnded) => Open { drawer, pointer, call: OnCall::No },
        (Listening, Event::Mic | Event::Press) => {
            fx.push(Effect::Transcribe);
            fx.push(Effect::FocusInput);
            open(Drawer::Chat)
        }
        (Listening, Event::Escape) => {
            fx.push(Effect::CancelListen);
            Rest
        }
        // Pressing the pill opens the app around the call; it goes on.
        (Connecting, Event::Press) => {
            fx.push(Effect::FocusInput);
            Open { drawer: Some(Drawer::Chat), pointer: Pointer::Inside, call: OnCall::Connecting }
        }
        (Talking, Event::Press) => {
            fx.push(Effect::FocusInput);
            Open { drawer: Some(Drawer::Chat), pointer: Pointer::Inside, call: OnCall::Yes }
        }
        (Connecting | Talking, Event::Talk | Event::Hangup) => {
            fx.push(Effect::Hangup);
            fx.push(Effect::FocusInput);
            open(Drawer::Chat)
        }
        (Listening | Connecting | Talking, Event::VoiceEnded) => open(Drawer::Chat),
        (same, _) => same,
    };
    *island = next;
    fx
}

/// Where an open island goes when it folds: the talking pill on a call, else the notch.
fn folded(call: OnCall) -> Island {
    match call {
        OnCall::Connecting => Island::Connecting,
        OnCall::Yes => Island::Talking,
        OnCall::No => Island::Rest,
    }
}
