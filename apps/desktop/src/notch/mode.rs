//! What the keyboard does in the open island. It opens on [`Mode::Keys`], where single letters
//! act on the selected item the way they do in vim, and typing starts with `i` or `/`.

use rune::{Key, KeyEvent};

use super::{Notch, To};

/// What the keyboard is for.
#[derive(Clone, Debug, PartialEq)]
pub enum Mode {
    /// Letters are commands.
    Keys,
    /// The same, with the list of them in place of the selected item.
    Sheet,
    /// Letters are text, for this conversation or for Shhh.
    Writing(To),
}

#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    /// Start writing to someone, or change who it's for.
    Write(To),
    /// Show the list of keys, or put it away.
    Sheet,
    /// Back to commands.
    Stop,
}

/// What changing the mode asks of the caller.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Effect {
    /// The keyboard goes to whatever the new mode uses.
    Focus,
}

/// The one transition function. Effects are returned for the caller to run.
pub fn step(mode: &mut Mode, event: Event) -> Option<Effect> {
    let next = match (&*mode, event) {
        (_, Event::Write(to)) => Mode::Writing(to),
        (Mode::Sheet, Event::Sheet) => Mode::Keys,
        (_, Event::Sheet) => Mode::Sheet,
        (_, Event::Stop) => Mode::Keys,
    };
    *mode = next;
    Some(Effect::Focus)
}

/// What a key means while letters are commands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Press {
    /// Up or down the list, stopping at its ends.
    Move(isize),
    /// Up or down the list, going round from one end to the other.
    Cycle(isize),
    /// Further in: the full page, or a project's first thread.
    In,
    /// Back out one step.
    Out,
    /// Whatever the button says.
    Enter,
    /// The same, for something that spends money.
    Spend,
    /// Reply, or change the reply that's ready.
    Write,
    Ask,
    Later,
    Archive,
    Undo,
    Talk,
    Close,
    Sheet,
    /// Pick this answer (from 0).
    Pick(usize),
    Escape,
}

impl Press {
    /// Whether holding the key repeats it. The rest act once per press, so a held key can't run
    /// through the list.
    pub fn repeats(self) -> bool {
        matches!(self, Press::Move(_) | Press::Cycle(_))
    }
}

/// Reads a key as a command.
pub fn press(ev: &KeyEvent) -> Option<Press> {
    if let Some(by) = crate::ctrl_np(ev) {
        return Some(Press::Cycle(by as isize));
    }
    Some(match &ev.key {
        Key::Enter if ev.mods.cmd => Press::Spend,
        Key::Enter => Press::Enter,
        Key::Escape => Press::Escape,
        Key::Down => Press::Move(1),
        Key::Up => Press::Move(-1),
        Key::Right => Press::In,
        Key::Left => Press::Out,
        Key::Text(t) => match t.to_lowercase().as_str() {
            "j" => Press::Move(1),
            "k" => Press::Move(-1),
            "l" => Press::In,
            "h" => Press::Out,
            "i" => Press::Write,
            "/" => Press::Ask,
            "s" => Press::Later,
            "d" => Press::Archive,
            "u" => Press::Undo,
            "v" => Press::Talk,
            "q" => Press::Close,
            "?" => Press::Sheet,
            digit => Press::Pick(digit.parse::<usize>().ok().filter(|n| (1..=9).contains(n))? - 1),
        },
        _ => return None,
    })
}

impl Notch {
    /// Who the bar writes to, while it's being written in.
    pub(super) fn writing_to(&self) -> Option<&To> {
        match &self.mode {
            Mode::Writing(to) => Some(to),
            Mode::Keys | Mode::Sheet => None,
        }
    }
}
