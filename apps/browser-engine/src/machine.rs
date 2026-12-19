//! The browser window's life: hidden, dropping out of the notch, shown, folding back into it,
//! and quitting after it has been put away for a while, so an unused browser costs nothing.
//! Every change is one transition of [`State`] through [`step`]; the effects it returns are run
//! by `engine`.

use crate::layout::Size;
use crate::wire::Out;

/// How long the drop out of (and back into) the notch takes, in seconds.
pub const ANIMATION: f64 = 0.32;
/// How long the browser stays alive, put away, before it quits.
pub const IDLE_QUIT: f64 = 120.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum State {
    /// Nothing on screen since `since` (seconds on the browser's clock). `size` is the last
    /// one shown, for the next `open -`.
    Hidden { since: f64, size: Size },
    /// Dropping out of the notch since `at`.
    Opening { size: Size, at: f64 },
    Shown { size: Size },
    /// Folding back into the notch since `at`.
    Closing { size: Size, at: f64 },
    /// On the way out: the browser is closing and the process ends with it.
    Quitting,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    Open { size: Option<Size>, url: Option<String>, now: f64 },
    Size(Size),
    Close { now: f64 },
    /// Shhh hung up (stdin closed) or asked to quit.
    Quit,
    /// A timer came due.
    Tick { now: f64 },
}

#[derive(Clone, Debug, PartialEq)]
pub enum Effect {
    /// Go to this address (made into one first, if it's a search).
    Load(String),
    /// Put the window where `size` says. `drop` grows it out of the notch; otherwise it moves
    /// there from where it is.
    Place { size: Size, drop: bool },
    /// Fold the window back into the notch.
    Retract,
    /// Take the window off screen.
    Hide,
    /// Bring the browser forward and give the page the keyboard.
    Focus,
    Say(Out),
    WakeAfter(f64),
    /// Close the browser; the process ends when it has.
    Quit,
}

pub fn step(state: &mut State, event: Event) -> Vec<Effect> {
    use State::*;
    let mut fx = Vec::new();
    let next = match (*state, event) {
        (Quitting, _) => Quitting,
        (_, Event::Quit) => {
            fx.push(Effect::Quit);
            Quitting
        }
        (Hidden { size: last, .. } | Closing { size: last, .. }, Event::Open { size, url, now }) => {
            let size = size.unwrap_or(last);
            fx.extend(url.map(Effect::Load));
            fx.push(Effect::Place { size, drop: true });
            fx.push(Effect::Focus);
            fx.push(Effect::Say(Out::Shown(size)));
            fx.push(Effect::WakeAfter(ANIMATION));
            Opening { size, at: now }
        }
        (Opening { size: was, at }, Event::Open { size, url, .. }) => {
            let size = size.unwrap_or(was);
            fx.extend(reopen(was, size, url));
            Opening { size, at }
        }
        (Shown { size: was }, Event::Open { size, url, .. }) => {
            let size = size.unwrap_or(was);
            fx.extend(reopen(was, size, url));
            Shown { size }
        }
        (Opening { at, .. }, Event::Size(size)) => {
            fx.push(Effect::Place { size, drop: false });
            fx.push(Effect::Say(Out::Shown(size)));
            Opening { size, at }
        }
        (Shown { .. }, Event::Size(size)) => {
            fx.push(Effect::Place { size, drop: false });
            fx.push(Effect::Say(Out::Shown(size)));
            Shown { size }
        }
        (Hidden { since, .. }, Event::Size(size)) => Hidden { since, size },
        (Opening { size, .. } | Shown { size }, Event::Close { now }) => {
            fx.push(Effect::Retract);
            fx.push(Effect::Say(Out::Hidden));
            fx.push(Effect::WakeAfter(ANIMATION));
            Closing { size, at: now }
        }
        (Opening { size, at }, Event::Tick { now }) if now - at >= ANIMATION => Shown { size },
        (Closing { size, at }, Event::Tick { now }) if now - at >= ANIMATION => {
            fx.push(Effect::Hide);
            fx.push(Effect::WakeAfter(IDLE_QUIT));
            Hidden { since: now, size }
        }
        (Hidden { since, .. }, Event::Tick { now }) if now - since >= IDLE_QUIT => {
            fx.push(Effect::Quit);
            Quitting
        }
        (same, _) => same,
    };
    *state = next;
    fx
}

/// `open` while the browser is already out: go there, and move if the size changed.
fn reopen(was: Size, size: Size, url: Option<String>) -> Vec<Effect> {
    let mut fx: Vec<Effect> = url.map(Effect::Load).into_iter().collect();
    if size != was {
        fx.push(Effect::Place { size, drop: false });
        fx.push(Effect::Say(Out::Shown(size)));
    }
    fx.push(Effect::Focus);
    fx
}
