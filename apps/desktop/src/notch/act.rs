//! What can be done to an item without opening it: Archive, Mark read (or unread) and Later.
//! They show when the pointer is on its row, and in the header of its page.
//!
//! From the keyboard, on an empty composer: Backspace archives the highlighted item (⌘⌫ the open
//! one), ⌘U marks it read or unread, ⌘L puts it off, and ⌘Z undoes the last one. Later asks for
//! how long in place. Archive and Later take the item out of the feed at once, and for a few
//! seconds the line under the composer offers to undo it.

use rune::{Cursor, El, Icon, Key, KeyEvent, Tx, icon, oklch, row, text};
use shhh_core::ThreadId;
use shhh_store::Triage;

use super::view::{I_ARCHIVE, I_CLOCK, I_CLOSE, I_READ, I_UNREAD, INK, META, hover, ink2, well};
use super::{Agent, Entry, ItemId, Notch, Row, Source};
use crate::live::Cmd;
use crate::ui::time::{Later, later_choices};

/// How long undo is offered, in seconds.
const UNDO_FOR: f64 = 6.0;

/// Where the feed's row actions are.
#[derive(Clone, Debug, PartialEq)]
pub enum Acting {
    Idle,
    /// Choosing how long to put `item` off; the keyboard is on the `at`th time.
    Picking { item: ItemId, times: Vec<Later>, at: usize },
    /// `gone` just left the feed, and undo is offered until `until` (seconds on the app clock).
    Done { said: String, gone: Box<Gone>, until: f64 },
}

/// An item taken out of the feed, and where it was.
#[derive(Clone, Debug, PartialEq)]
pub enum Gone {
    Message { at: usize, row: Row },
    Agent { at: usize, agent: Agent },
}

#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    /// Later was pressed on an item: offer these times.
    Pick { item: ItemId, times: Vec<Later> },
    /// The keyboard moved along the times.
    Move(isize),
    /// Never mind the times.
    Cancel,
    /// An item left the feed.
    Left { said: String, gone: Box<Gone>, now: f64 },
    Undo,
    Tick { now: f64 },
}

#[derive(Clone, Debug, PartialEq)]
pub enum Effect {
    WakeAfter(f64),
    /// Put it back in the feed, as it was.
    Restore(Box<Gone>),
}

/// The one transition function. Effects are returned for the caller to run.
pub fn step(acting: &mut Acting, event: Event) -> Option<Effect> {
    match (std::mem::replace(acting, Acting::Idle), event) {
        // Pressing Later again closes the times.
        (Acting::Picking { item: open, .. }, Event::Pick { item, .. }) if open == item => None,
        (_, Event::Pick { item, times }) => {
            *acting = Acting::Picking { item, times, at: 0 };
            None
        }
        (Acting::Picking { item, times, at }, Event::Move(by)) => {
            let at = (at as isize + by).rem_euclid(times.len().max(1) as isize) as usize;
            *acting = Acting::Picking { item, times, at };
            None
        }
        (Acting::Picking { .. }, Event::Cancel) => None,
        (_, Event::Left { said, gone, now }) => {
            *acting = Acting::Done { said, gone, until: now + UNDO_FOR };
            Some(Effect::WakeAfter(UNDO_FOR))
        }
        (Acting::Done { gone, .. }, Event::Undo) => Some(Effect::Restore(gone)),
        (Acting::Done { until, .. }, Event::Tick { now }) if now >= until => None,
        (same, _) => {
            *acting = same;
            None
        }
    }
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
        match step(&mut self.acting, event) {
            Some(Effect::WakeAfter(seconds)) => tx.wake_after(std::time::Duration::from_secs_f64(seconds)),
            Some(Effect::Restore(gone)) => self.restore(*gone),
            None => {}
        }
        std::mem::discriminant(&self.acting) != before
    }

    /// Take `id` out of the feed: archived, or put off until later. Its page closes with it, and
    /// the highlight goes to the item after it. Sign-in alerts and Shhh's own conversation stay.
    fn put_away(&mut self, id: &ItemId, to: Triage, said: String, tx: &mut Tx) {
        let feed = self.timeline();
        let Some(entry) = self.entry_of(id) else { return };
        let (gone, threads) = match entry {
            Entry::Message(at) => {
                let row = self.inbox.remove(at);
                let threads = vec![row.thread.clone()];
                (Gone::Message { at, row }, threads)
            }
            Entry::Agent(at) => {
                let agent = self.agents.remove(at);
                let threads = agent.stands.iter().map(|s| s.thread.clone()).collect();
                (Gone::Agent { at, agent }, threads)
            }
            Entry::Alert(_) | Entry::Shhh => return,
        };
        self.triage(threads.into_iter().map(|t| (t, to)).collect());
        if self.marked.as_ref() == Some(id) {
            let at = feed.iter().position(|e| *e == entry).unwrap_or(0);
            let left = self.timeline();
            self.marked = left.get(at).or(left.last()).and_then(|e| self.id_of(*e));
        }
        if self.pages.first().is_some_and(|p| p.id() == *id) {
            self.pages.truncate(1);
            self.back_out(tx);
        }
        let now = tx.clock();
        self.act(Event::Left { said, gone: Box::new(gone), now }, tx);
    }

    fn triage(&self, threads: Vec<(ThreadId, Triage)>) {
        if let Source::Live(feed) = &self.source {
            feed.cmd(Cmd::Triage(threads));
        }
    }

    /// Undo: the item is back in its place, and every conversation it stands for is exactly as
    /// it was.
    fn restore(&mut self, gone: Gone) {
        let id = match gone {
            Gone::Message { at, row } => {
                self.triage(vec![(row.thread.clone(), row.triage)]);
                let id = ItemId::Thread(row.thread.clone());
                // A snapshot, or a new message, may have brought it back already.
                if self.entry_of(&id).is_none() {
                    self.inbox.insert(at.min(self.inbox.len()), row);
                }
                id
            }
            Gone::Agent { at, agent } => {
                self.triage(agent.stands.iter().map(|s| (s.thread.clone(), s.triage)).collect());
                let id = agent.id();
                if self.entry_of(&id).is_none() {
                    self.agents.insert(at.min(self.agents.len()), agent);
                }
                id
            }
        };
        self.marked = Some(id);
    }

    pub(super) fn archive(&mut self, id: &ItemId, tx: &mut Tx) {
        self.put_away(id, Triage::Archived, "Archived".into(), tx);
    }

    fn put_off(&mut self, id: &ItemId, time: Later, tx: &mut Tx) {
        self.put_away(id, Triage::Later { until: time.until }, format!("Later: {}", time.label), tx);
    }

    /// Offer the times to put `id` off until, in place of its actions.
    fn ask_later(&mut self, id: &ItemId, tx: &mut Tx) {
        if matches!(self.entry_of(id), Some(Entry::Message(_) | Entry::Agent(_))) {
            self.act(Event::Pick { item: id.clone(), times: later_choices(shhh_core::now_unix()) }, tx);
        }
    }

    /// Return with the times showing and nothing typed: put it off until the one the keyboard is
    /// on. Returns whether it did.
    pub(super) fn pick_later(&mut self, tx: &mut Tx) -> bool {
        if self.typing() {
            return false;
        }
        let Acting::Picking { item, times, at } = &self.acting else { return false };
        let Some(&time) = times.get(*at) else { return false };
        let item = item.clone();
        self.put_off(&item, time, tx);
        true
    }

    /// Mark `id` read, or unread again if it was read. It stays in the feed either way.
    fn toggle_read(&mut self, id: &ItemId) {
        let (read, threads) = match self.entry_of(id) {
            Some(Entry::Message(i)) => {
                let r = &mut self.inbox[i];
                r.unread = !r.unread;
                (!r.unread, vec![r.thread.clone()])
            }
            Some(Entry::Agent(i)) => {
                let a = &mut self.agents[i];
                let read = a.unread();
                // Unread again: the conversation it opens on, or its newest thread.
                let threads = if read { a.stands.iter_mut().filter(|s| s.unread).collect() } else { a.stands.iter_mut().take(1).collect::<Vec<_>>() };
                let changed = threads
                    .into_iter()
                    .map(|s| {
                        s.unread = !read;
                        s.thread.clone()
                    })
                    .collect();
                (read, changed)
            }
            _ => return,
        };
        if let Source::Live(feed) = &self.source {
            for t in threads {
                feed.cmd(if read { Cmd::Read(t) } else { Cmd::Unread(t) });
            }
        }
    }

    /// The keys that act on an item. Returns whether it took this one.
    pub(super) fn act_key(&mut self, ev: &KeyEvent, tx: &mut Tx) -> bool {
        if !self.input.text.is_empty() {
            return false;
        }
        if matches!(self.acting, Acting::Picking { .. }) {
            let event = match ev.key {
                Key::Right | Key::Tab => Event::Move(1),
                Key::Left => Event::Move(-1),
                Key::Escape => Event::Cancel,
                // Typing goes to the composer, and the times get out of its way.
                Key::Text(_) => {
                    self.act(Event::Cancel, tx);
                    return false;
                }
                _ => return false,
            };
            self.act(event, tx);
            return true;
        }
        let Some(id) = self.current() else { return self.undo_key(ev, tx) };
        match &ev.key {
            Key::Backspace if self.on_feed() || (self.pages.len() == 1 && ev.mods.cmd) => {
                // Holding it to clear the composer must not run on into the feed.
                if !tx.key_repeat() {
                    self.archive(&id, tx);
                }
                true
            }
            Key::Command('[') if !self.pages.is_empty() => {
                self.back_out(tx);
                true
            }
            Key::Command('l') => {
                self.ask_later(&id, tx);
                true
            }
            Key::Command('u') => {
                self.toggle_read(&id);
                true
            }
            _ => self.undo_key(ev, tx),
        }
    }

    fn undo_key(&mut self, ev: &KeyEvent, tx: &mut Tx) -> bool {
        let undo = ev.key == Key::Command('z') && !ev.mods.shift && matches!(self.acting, Acting::Done { .. });
        if undo {
            self.act(Event::Undo, tx);
        }
        undo
    }

    /// Whether `id`'s row or page shows the times for Later.
    pub(super) fn picking(&self, id: &ItemId) -> bool {
        matches!(&self.acting, Acting::Picking { item, .. } if item == id)
    }
}

// ── View ────────────────────────────────────────────────────────────────────────────────────

/// A round button with an icon, named by its tooltip.
pub(super) fn button(key: String, label: &'static str, mark: &'static Icon, on: bool) -> El {
    row()
        .key(key)
        .role("button")
        .label(label)
        .help(label)
        .size(28.0, 28.0)
        .radius(14.0)
        .center()
        .cursor(Cursor::Pointer)
        .fill(if on { over() } else { rune::Color::TRANSPARENT })
        .hover_fill(over())
        .child(icon(mark, 16.0).color(ink2()))
}

/// A button's fill on a row that is lit itself.
fn over() -> rune::Color {
    oklch(0.36, 0.0, 0.0)
}

/// The actions for `id`, or the times to put it off until while they are asked for.
pub(super) fn strip(s: &Notch, id: &ItemId) -> El {
    let strip = row().key("actions").gap(2.0).center_y();
    if let Acting::Picking { item, times, at } = &s.acting
        && item == id
    {
        let strip = times.iter().enumerate().fold(strip, |strip, (i, time)| {
            let (id, time) = (id.clone(), *time);
            strip.child(
                row()
                    .key(format!("later-{i}"))
                    .role("button")
                    .label(format!("Put off: {}", time.label))
                    .h(28.0)
                    .px(10.0)
                    .radius(14.0)
                    .center()
                    .cursor(Cursor::Pointer)
                    .fill(if i == *at { over() } else { rune::Color::TRANSPARENT })
                    .hover_fill(over())
                    .child(text(time.label).font(META).color(INK))
                    .on_press(move |s: &mut Notch, tx: &mut Tx| {
                        s.put_off(&id, time, tx);
                        tx.focus("input", false);
                    }),
            )
        });
        return strip.child(button("later-cancel".into(), "Cancel", &I_CLOSE, false).on_press(|s: &mut Notch, tx: &mut Tx| {
            s.act(Event::Cancel, tx);
            tx.focus("input", false);
        }));
    }
    let unread = match s.entry_of(id) {
        Some(Entry::Message(i)) => s.inbox[i].unread,
        Some(Entry::Agent(i)) => s.agents[i].unread(),
        _ => return strip,
    };
    let (read, mark) = if unread { ("Mark read", &I_READ) } else { ("Mark unread", &I_UNREAD) };
    let (a, b, c) = (id.clone(), id.clone(), id.clone());
    strip
        .child(button("act-read".into(), read, mark, false).on_press(move |s: &mut Notch, tx: &mut Tx| {
            s.toggle_read(&a);
            tx.focus("input", false);
        }))
        .child(button("act-later".into(), "Later", &I_CLOCK, false).on_press(move |s: &mut Notch, tx: &mut Tx| {
            s.ask_later(&b, tx);
            tx.focus("input", false);
        }))
        .child(button("act-archive".into(), "Archive", &I_ARCHIVE, false).on_press(move |s: &mut Notch, tx: &mut Tx| {
            s.archive(&c, tx);
            tx.focus("input", false);
        }))
}

/// "Archived · Undo", while undo is offered.
pub(super) fn undo(s: &Notch, height: f32) -> Option<El> {
    let Acting::Done { said, .. } = &s.acting else { return None };
    Some(
        row()
            .key("undo")
            .pl(8.0)
            .gap(8.0)
            .center_y()
            .child(text(said.clone()).font(META).color(ink2()))
            .child(
                row()
                    .key("undo-button")
                    .role("button")
                    .label("Undo")
                    .h(height)
                    .px(10.0)
                    .radius(height / 2.0)
                    .center()
                    .cursor(Cursor::Pointer)
                    .fill(well())
                    .hover_fill(hover())
                    .child(text("Undo").font(META).color(INK))
                    .on_press(|s: &mut Notch, tx: &mut Tx| {
                        s.act(Event::Undo, tx);
                        tx.focus("input", false);
                    }),
            ),
    )
}
