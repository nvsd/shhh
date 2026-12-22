//! The island's state machine: its shapes, what moves it, and the one transition function.

/// How long the pointer may be gone before an island it opened folds away.
const LEAVE_GRACE: f64 = 0.5;
/// How long a new message shows before the island folds back into the notch.
const ARRIVAL_SHOW: f64 = 4.0;
/// How long a problem stays dropped down.
const PROBLEM_SHOW: f64 = 6.0;
/// How long the wings stay out on a hover before folding on their own.
const PEEK_SHOW: f64 = 6.0;

/// What keeps the open island open.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Held {
    /// The pointer opened it and is inside: it folds soon after the pointer leaves.
    Pointer,
    /// The pointer opened it and has been gone since `at` (seconds on the app clock).
    Leaving { at: f64 },
    /// The keyboard is in use: it stays, wherever the pointer is, until it's told to fold.
    Keyboard,
}

/// Whether a spoken conversation goes on while the island is open. Using the app never ends
/// it: folding goes back to the pill instead of the notch, and only hanging up (`v`, `/talk`,
/// or the voice model's own hang_up) stops it.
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
    /// The feed on the left, the selected item on the right. `call` says whether a spoken
    /// conversation goes on.
    Open { held: Held, call: OnCall },
    /// A pill around the camera with a live waveform: Shhh is taking down what you say.
    Listening,
    /// The pill, quiet and grey: a conversation is connecting and can't hear you yet.
    Connecting,
    /// The same pill in another colour: a spoken conversation with Shhh, connected and hearing.
    Talking,
    /// Dropped down to show the newest message, since `at` (seconds on the app clock).
    Arrival { at: f64 },
    /// Dropped down in red since `at`: something isn't working ([`super::Notch::problem`]).
    Problem { at: f64 },
}

/// Which item the island opens on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Land {
    /// The first one that needs the person, or none.
    First,
    /// The message that just arrived.
    Newest,
    /// Shhh's own conversation.
    Shhh,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Event {
    Enter { now: f64 },
    Leave { now: f64 },
    Press,
    /// The shortcut that opens Shhh from anywhere, and folds it again.
    Summon,
    /// A key was pressed in the open island.
    Key,
    Mic,
    /// `v` or `/talk`: start a conversation, or hang up the one going on.
    Talk,
    /// The conversation connected: it hears you now.
    VoiceReady,
    /// Dictation or the conversation stopped on its own (an error, the other side hung up).
    VoiceEnded,
    /// The person (or the voice model) ended the conversation.
    Hangup,
    /// Dictating was dismissed.
    Escape,
    /// Something needs the open island: a sign-in, or the voice model showing an item.
    Show,
    /// Put the island away: into the talking pill on a call, else into the notch.
    Fold,
    /// A message arrived at `now` and nothing is holding it back.
    Arrive { now: f64 },
    /// Something stopped working at `now` ([`crate::problems`]).
    Fail { now: f64 },
    /// A timer came due. `busy` says whether folding now would lose the person's place.
    Tick { now: f64, busy: bool },
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Effect {
    /// Select this item.
    Select(Land),
    /// Put the keyboard where it belongs.
    TakeKeys,
    /// The island folded: hand the keyboard back to the app the person was in.
    GiveKeysBack,
    WakeAfter(f64),
    /// Start dictating.
    Listen,
    /// Listening ended: put what was heard in the bar.
    Transcribe,
    /// Listening was dismissed: throw the words away.
    CancelListen,
    /// Start a conversation.
    Converse,
    /// End the conversation.
    Hangup,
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

        // Opening: a press is the pointer's, the shortcut the keyboard's.
        (Rest | Peek { .. }, Event::Press) => open(Held::Pointer, OnCall::No, Land::First, &mut fx),
        (Rest | Peek { .. }, Event::Summon) => open(Held::Keyboard, OnCall::No, Land::First, &mut fx),
        (Arrival { .. }, Event::Press) => open(Held::Pointer, OnCall::No, Land::Newest, &mut fx),
        (Arrival { .. }, Event::Summon) => open(Held::Keyboard, OnCall::No, Land::Newest, &mut fx),
        (Problem { .. }, Event::Press) => open(Held::Pointer, OnCall::No, Land::Shhh, &mut fx),
        (Problem { .. }, Event::Summon) => open(Held::Keyboard, OnCall::No, Land::Shhh, &mut fx),
        (Rest | Peek { .. } | Arrival { .. } | Problem { .. }, Event::Show) => open(Held::Keyboard, OnCall::No, Land::First, &mut fx),
        // Pressing the pill opens the app around the call; it goes on.
        (Connecting, Event::Press | Event::Show) => open(Held::Pointer, OnCall::Connecting, Land::First, &mut fx),
        (Talking, Event::Press | Event::Show) => open(Held::Pointer, OnCall::Yes, Land::First, &mut fx),
        (Connecting, Event::Summon) => open(Held::Keyboard, OnCall::Connecting, Land::First, &mut fx),
        (Talking, Event::Summon) => open(Held::Keyboard, OnCall::Yes, Land::First, &mut fx),

        // Open: what holds it.
        (Open { call, .. }, Event::Key) => Open { held: Held::Keyboard, call },
        (Open { held: Held::Leaving { .. }, call }, Event::Enter { .. }) => Open { held: Held::Pointer, call },
        (Open { held: Held::Pointer, call }, Event::Leave { now }) => {
            fx.push(Effect::WakeAfter(LEAVE_GRACE));
            Open { held: Held::Leaving { at: now }, call }
        }
        (Open { held: Held::Leaving { at }, call }, Event::Tick { now, busy: false }) if now - at >= LEAVE_GRACE => fold(call, &mut fx),
        (Open { call, .. }, Event::Fold | Event::Summon) => fold(call, &mut fx),

        // Talking happens in the open island too. Dictating waits until the call is over.
        (Open { held, call: OnCall::Connecting | OnCall::Yes }, Event::Talk | Event::Hangup) => {
            fx.push(Effect::Hangup);
            Open { held, call: OnCall::No }
        }
        (Open { held, call: OnCall::No }, Event::Talk) => {
            fx.push(Effect::Converse);
            Open { held, call: OnCall::Connecting }
        }
        (Open { held, call: OnCall::Connecting }, Event::VoiceReady) => Open { held, call: OnCall::Yes },
        (Open { held, call: OnCall::Connecting | OnCall::Yes }, Event::VoiceEnded) => Open { held, call: OnCall::No },
        (Open { call: OnCall::Connecting | OnCall::Yes, .. }, Event::Mic) => *island,
        (Rest | Peek { .. } | Arrival { .. } | Problem { .. } | Open { .. }, Event::Mic) => {
            fx.push(Effect::Listen);
            Listening
        }
        (Rest | Peek { .. } | Arrival { .. } | Problem { .. }, Event::Talk) => {
            fx.push(Effect::Converse);
            Connecting
        }
        (Connecting, Event::VoiceReady) => Talking,
        (Connecting | Talking, Event::Talk | Event::Hangup) => {
            fx.push(Effect::Hangup);
            Rest
        }
        // Why it ended drops down as a problem.
        (Listening | Connecting | Talking, Event::VoiceEnded) => Rest,
        (Listening, Event::Mic | Event::Press | Event::Summon) => {
            fx.push(Effect::Transcribe);
            fx.push(Effect::TakeKeys);
            Open { held: Held::Keyboard, call: OnCall::No }
        }
        (Listening, Event::Escape) => {
            fx.push(Effect::CancelListen);
            fx.push(Effect::TakeKeys);
            Open { held: Held::Keyboard, call: OnCall::No }
        }

        // Dropping down for a moment.
        (Rest | Peek { .. } | Arrival { .. }, Event::Arrive { now }) => {
            fx.push(Effect::WakeAfter(ARRIVAL_SHOW));
            Arrival { at: now }
        }
        (Arrival { at }, Event::Tick { now, .. }) if now - at >= ARRIVAL_SHOW => Rest,
        (Rest | Peek { .. } | Arrival { .. } | Problem { .. }, Event::Fail { now }) => {
            fx.push(Effect::WakeAfter(PROBLEM_SHOW));
            Problem { at: now }
        }
        (Problem { at }, Event::Tick { now, .. }) if now - at >= PROBLEM_SHOW => Rest,
        (same, _) => same,
    };
    *island = next;
    fx
}

fn open(held: Held, call: OnCall, land: Land, fx: &mut Vec<Effect>) -> Island {
    fx.push(Effect::Select(land));
    fx.push(Effect::TakeKeys);
    Island::Open { held, call }
}

/// Where an open island goes when it folds: the talking pill on a call, else the notch.
fn fold(call: OnCall, fx: &mut Vec<Effect>) -> Island {
    fx.push(Effect::GiveKeysBack);
    match call {
        OnCall::Connecting => Island::Connecting,
        OnCall::Yes => Island::Talking,
        OnCall::No => Island::Rest,
    }
}
