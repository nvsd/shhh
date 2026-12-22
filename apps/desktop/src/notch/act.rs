//! What can be done to an item besides answering it: Archive (`d`) and Later (`s`). Both take it
//! out of the feed at once, and `u` brings it back: undo goes as far as [`UNDO_CAP`] things back.
//! A reply just sent can be undone too, while it waits to go out ([`crate::live::HOLD`]).

use rune::Tx;
use shhh_core::ThreadId;
use shhh_store::Triage;

use super::item::{Item, ItemId, Kind};
use super::{Notch, Source};
use crate::live::{Cmd, HOLD, Reads};
use crate::ui::time::{Later, later_choices};

/// How long what was just done shows, in seconds.
const SAID_FOR: f64 = 5.0;
/// How many things can be undone.
const UNDO_CAP: usize = 20;

/// What the line under the bar is for.
#[derive(Clone, Debug, PartialEq)]
pub enum Acting {
    Idle,
    /// Choosing how long to put `item` off.
    Picking { item: ItemId, times: Vec<Later> },
    /// Saying what was just done, until `until` (seconds on the app clock).
    Said { what: Box<str>, tone: Tone, until: f64 },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    Done,
    /// It couldn't be done, or takes something else.
    Warning,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    /// Offer these times to put `item` off; asked twice, never mind.
    Pick { item: ItemId, times: Vec<Later> },
    /// Never mind the times.
    Cancel,
    Say { what: Box<str>, tone: Tone, now: f64 },
    Tick { now: f64 },
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Effect {
    WakeAfter(f64),
}

/// The one transition function. Effects are returned for the caller to run.
pub fn step(acting: &mut Acting, event: Event) -> Option<Effect> {
    match (std::mem::replace(acting, Acting::Idle), event) {
        (Acting::Picking { item: open, .. }, Event::Pick { item, .. }) if open == item => None,
        (_, Event::Pick { item, times }) => {
            *acting = Acting::Picking { item, times };
            None
        }
        (Acting::Picking { .. }, Event::Cancel) => None,
        (_, Event::Say { what, tone, now }) => {
            *acting = Acting::Said { what, tone, until: now + SAID_FOR };
            Some(Effect::WakeAfter(SAID_FOR))
        }
        (Acting::Said { until, .. }, Event::Tick { now }) if now >= until => None,
        (same, _) => {
            *acting = same;
            None
        }
    }
}

/// Something that can be undone: the item as it was, and what happened to it.
#[derive(Clone, Debug)]
pub struct Undo {
    pub item: Item,
    pub how: How,
}

#[derive(Clone, Debug, PartialEq)]
pub enum How {
    /// Archived, or put off.
    Away,
    /// `text` was sent to `thread`; it can be taken back until `until` (seconds on the app
    /// clock). `typed`: the person wrote it, so it comes back as a draft.
    Sent { thread: ThreadId, text: Box<str>, typed: bool, until: f64 },
}

impl Notch {
    /// Feed one event through the machine and run what it asks for. Returns whether anything
    /// changed.
    pub(super) fn act(&mut self, event: Event, tx: &mut Tx) -> bool {
        // Ticks and cancels come often and mostly mean nothing here.
        if self.acting == Acting::Idle && matches!(event, Event::Tick { .. } | Event::Cancel) {
            return false;
        }
        let before = std::mem::discriminant(&self.acting);
        if let Some(Effect::WakeAfter(seconds)) = step(&mut self.acting, event) {
            tx.wake_after(std::time::Duration::from_secs_f64(seconds));
        }
        std::mem::discriminant(&self.acting) != before
    }

    pub(super) fn say(&mut self, what: impl Into<Box<str>>, tx: &mut Tx) {
        let now = tx.clock();
        self.act(Event::Say { what: what.into(), tone: Tone::Done, now }, tx);
    }

    pub(super) fn warn(&mut self, what: &str, tx: &mut Tx) {
        let now = tx.clock();
        self.act(Event::Say { what: what.into(), tone: Tone::Warning, now }, tx);
    }

    fn remember(&mut self, undo: Undo) {
        if self.undos.len() == UNDO_CAP {
            self.undos.remove(0);
        }
        self.undos.push(undo);
    }

    /// Take `id` out of the feed: archived, or put off until later. Alerts, questions and Shhh's
    /// own conversation stay.
    fn put_away(&mut self, id: &ItemId, to: Triage, said: String, tx: &mut Tx) {
        let Some(at) = self.items.iter().position(|it| it.id == *id && it.leaves()) else { return };
        let row = self.marked_at(&self.timeline());
        let selected = self.marked.as_ref() == Some(id);
        let item = self.items.remove(at);
        self.triage(item.stands.iter().map(|s| (s.thread.clone(), to)).collect());
        if selected {
            // What needs the person comes one after another; anything else goes row by row.
            let feed = self.timeline();
            let next = if item.needs {
                self.next_needing(row.map(|r| r.wrapping_sub(1)).filter(|r| *r < feed.len()))
            } else {
                row.and_then(|r| feed.get(r).or(feed.last())).and_then(|e| self.item_at(*e)).map(|it| it.id.clone())
            };
            self.select(next, Reads::Dwelling, tx);
        }
        self.remember(Undo { item, how: How::Away });
        self.say(said, tx);
    }

    fn triage(&self, threads: Vec<(ThreadId, Triage)>) {
        if let Source::Live(feed) = &self.source {
            feed.cmd(Cmd::Triage(threads));
        }
    }

    pub(super) fn archive(&mut self, tx: &mut Tx) {
        let Some(id) = self.leaving() else { return };
        self.put_away(&id, Triage::Archived, "Archived".into(), tx);
    }

    /// The item on screen, when it can leave the feed. A project's thread leaves with its project.
    pub(super) fn leaving(&self) -> Option<ItemId> {
        let [page] = self.pages.as_slice() else { return None };
        self.item(&page.id).filter(|it| it.leaves()).map(|it| it.id.clone())
    }

    /// Put the item on screen off until this evening, or until tomorrow once that has come.
    pub(super) fn later(&mut self, tx: &mut Tx) {
        let Some(id) = self.leaving() else { return };
        let times = later_choices(shhh_core::now_unix());
        // An hour is always first; the next one is the usual answer.
        if let Some(&time) = times.get(1).or(times.first()) {
            self.put_off(&id, time, tx);
        }
    }

    pub(super) fn put_off(&mut self, id: &ItemId, time: Later, tx: &mut Tx) {
        self.act(Event::Cancel, tx);
        self.put_away(id, Triage::Later { until: time.until }, format!("Later: {}", time.label.to_lowercase()), tx);
    }

    /// Offer every time to put the item on screen off until.
    pub(super) fn ask_later(&mut self, tx: &mut Tx) {
        if let Some(item) = self.leaving() {
            self.act(Event::Pick { item, times: later_choices(shhh_core::now_unix()) }, tx);
        }
    }

    /// Send `text` to a conversation. It waits a few seconds first, so undo can take it back.
    pub(super) fn reply(&mut self, thread: ThreadId, text: String, typed: bool, tx: &mut Tx) {
        let until = tx.clock() + HOLD.as_secs_f64();
        if let Some(item) = self.sent(&thread, &text, tx) {
            self.remember(Undo { item, how: How::Sent { thread: thread.clone(), text: text.as_str().into(), typed, until } });
        }
        if let Source::Live(feed) = &mut self.source {
            feed.send(&super::To::Person { name: String::new(), thread }, text);
        }
    }

    /// Show `text` as sent. What needed the person no longer does, and the next thing that does
    /// takes its place. Returns the item as it was.
    pub(super) fn sent(&mut self, thread: &ThreadId, text: &str, tx: &mut Tx) -> Option<Item> {
        self.keep_draft(thread, String::new());
        self.page_said(thread, text);
        let who = self.pages.iter().find(|p| p.thread.as_ref() == Some(thread)).map(|p| p.who.clone());
        let Some(it) = self.items.iter_mut().find(|it| it.thread.as_ref() == Some(thread)) else {
            self.say(who.map_or_else(|| "Sent".into(), |who| format!("Sent to {who}")), tx);
            return None;
        };
        let was = it.clone();
        it.needs = false;
        it.prepared = None;
        it.line = format!("You: {text}");
        if was.needs && self.marked.as_ref() == Some(&was.id) {
            self.go_next(tx);
        }
        let verb = if matches!(was.kind, Kind::Session { .. }) { "Answered" } else { "Sent to" };
        self.say(format!("{verb} {}", was.who), tx);
        Some(was)
    }

    /// Undo the last thing done: the item is back as it was, and selected.
    pub(super) fn undo(&mut self, tx: &mut Tx) {
        let Some(Undo { item, how }) = self.undos.pop() else { return };
        let id = item.id.clone();
        match how {
            How::Away => self.triage(item.stands.iter().map(|s| (s.thread.clone(), s.triage)).collect()),
            How::Sent { until, .. } if tx.clock() >= until => {
                let who = item.who;
                return self.warn(&format!("Already sent to {who}"), tx);
            }
            How::Sent { thread, text, typed, .. } => {
                if typed {
                    self.keep_draft(&thread, text.into());
                }
                if let Source::Live(feed) = &self.source {
                    feed.cmd(Cmd::Recall(thread.clone()));
                    // Answering marked it read, and being unread is why it needed the person.
                    if item.needs && item.prepared.is_none() {
                        feed.cmd(Cmd::Unread(thread));
                    }
                }
            }
        }
        // A snapshot, or a new message, may have brought it back already.
        match self.items.iter_mut().find(|it| it.id == id) {
            Some(it) => *it = item,
            None => self.items.push(item),
        }
        self.select(Some(id), Reads::Now, tx);
        self.say("Undone", tx);
    }

    /// Whether `u` would do anything.
    pub(super) fn can_undo(&self) -> bool {
        !self.undos.is_empty()
    }
}
