//! Moving through the feed: which item is selected, how much of the island its page takes, and
//! the way in and back out.

use rune::Tx;

use super::island::Land;
use super::item::{Entry, Item, ItemId, Kind};
use super::{Event, Island, Notch, act, mode};
use crate::live::Reads;

/// How much of the open island the selected item takes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Width {
    /// The list beside it.
    Split,
    /// All of it.
    Full,
}

/// What moving past the end of a list does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ends {
    Stop,
    /// On to the other end.
    Round,
}

impl Ends {
    /// The row `by` away from `at`, in a list of `len`.
    fn row(self, at: usize, by: isize, len: usize) -> Option<usize> {
        match self {
            Ends::Stop => at.checked_add_signed(by).filter(|i| *i < len),
            Ends::Round => at.checked_add(len)?.checked_add_signed(by)?.checked_rem(len),
        }
    }
}

impl Notch {
    /// Select `id`, or nothing: the list lights it and the pane opens it. One of a project's
    /// threads without a row of its own opens inside its project.
    pub(super) fn select(&mut self, id: Option<ItemId>, reads: Reads, tx: &mut Tx) {
        self.stop_writing(tx);
        self.act(act::Event::Cancel, tx);
        self.choice = 0;
        let item = id.as_ref().and_then(|id| self.item(id)).map(|it| it.into_owned());
        if let (None, Some(ItemId::Thread(thread))) = (&item, &id)
            && let Some(project) = self.project_of(thread)
        {
            self.marked = Some(project.id.clone());
            self.open_page(Some(&project), reads);
            self.open_project_thread(thread);
            return;
        }
        self.marked = item.as_ref().map(|it| it.id.clone());
        match &item {
            Some(it) => tx.scroll_into_view(it.id.row_key()),
            None => self.width = Width::Split,
        }
        self.open_page(item.as_ref(), reads);
    }

    /// Open the island on `id`, whatever it shows now.
    pub(super) fn open_on(&mut self, id: ItemId, tx: &mut Tx) {
        if !matches!(self.island, Island::Open { .. }) {
            self.on(Event::Show, tx);
        }
        if self.page().is_none_or(|p| p.id != id) {
            self.select(Some(id), Reads::Now, tx);
        }
    }

    /// Open the island on Shhh's own conversation.
    pub(super) fn show_shhh(&mut self, tx: &mut Tx) {
        self.open_on(ItemId::Shhh, tx);
    }

    /// The item the island opens on.
    pub(super) fn land(&mut self, land: Land, tx: &mut Tx) {
        let id = match land {
            Land::First => self.next_needing(None),
            Land::Newest => self.newest().map(|it| it.id.clone()),
            Land::Shhh => Some(ItemId::Shhh),
        };
        self.select(id, Reads::Now, tx);
    }

    /// The newest thing that came in, for the arrival.
    pub(super) fn newest(&self) -> Option<&Item> {
        let came_in = |it: &&Item| match it.kind {
            Kind::Conversation { .. } | Kind::Ask(_) => true,
            Kind::Session { .. } => it.needs,
            Kind::Project(_) | Kind::Alert { .. } | Kind::Shhh => false,
        };
        self.items.iter().filter(came_in).max_by_key(|it| it.at)
    }

    fn project_of(&self, thread: &shhh_core::ThreadId) -> Option<Item> {
        self.items.iter().find(|it| matches!(&it.kind, Kind::Project(p) if p.threads.iter().any(|t| t.thread == *thread))).cloned()
    }

    /// Where the selected item is in `feed`.
    pub(super) fn marked_at(&self, feed: &[Entry]) -> Option<usize> {
        let entry = self.entry_of(self.marked.as_ref()?)?;
        feed.iter().position(|e| *e == entry)
    }

    /// The first item that needs the person after row `at` (or the first of all), going round to
    /// the top.
    pub(super) fn next_needing(&self, at: Option<usize>) -> Option<ItemId> {
        let feed = self.timeline();
        let from = at.map_or(0, |at| at + 1).min(feed.len());
        let (before, after) = feed.split_at(from);
        let here = self.marked.as_ref().filter(|_| at.is_some());
        after.iter().chain(before).filter_map(|e| self.item_at(*e)).find(|it| it.needs && Some(&it.id) != here).map(|it| it.id.clone())
    }

    /// On to the next item that needs the person, or to nothing.
    pub(super) fn go_next(&mut self, tx: &mut Tx) {
        let at = self.marked_at(&self.timeline());
        let next = self.next_needing(at);
        self.select(next, Reads::Dwelling, tx);
    }

    /// Up or down: the project's threads while one is open, else the list.
    pub(super) fn go_by(&mut self, by: isize, ends: Ends, tx: &mut Tx) {
        if let [project, page] = self.pages.as_slice()
            && let ItemId::Project(key) = &project.id
        {
            let threads: Vec<_> = self.project(key).map(|p| p.shown().map(|t| t.thread.clone()).collect()).unwrap_or_default();
            let at = threads.iter().position(|t| Some(t) == page.thread.as_ref());
            if let Some(next) = at.and_then(|at| ends.row(at, by, threads.len())).and_then(|i| threads.get(i)) {
                self.open_project_thread(next);
            }
            return;
        }
        let feed = self.timeline();
        let next = match self.marked_at(&feed) {
            Some(at) => ends.row(at, by, feed.len()),
            None if by > 0 => Some(0),
            None => feed.len().checked_sub(1),
        };
        if let Some(id) = next.and_then(|i| self.item_at(feed[i])).map(|it| it.id.clone()) {
            self.select(Some(id), Reads::Dwelling, tx);
        }
    }

    /// One step further in: the page the question is about, the full page, then a project's
    /// first thread.
    pub(super) fn go_in(&mut self, tx: &mut Tx) {
        let Some(page) = self.page() else { return };
        if let Some(Kind::Ask(ask)) = self.item(&page.id).map(|it| it.into_owned().kind)
            && let Some(shot) = &ask.page
        {
            let address = shot.address.to_string();
            return self.browse(Some(address), tx);
        }
        match (self.width, self.pages.as_slice()) {
            (Width::Split, _) => self.width = Width::Full,
            (Width::Full, [page]) => {
                if let ItemId::Project(key) = &page.id
                    && let Some(first) = self.project(key).and_then(|p| p.shown().next()).map(|t| t.thread.clone())
                {
                    self.open_project_thread(&first);
                }
            }
            (Width::Full, _) => {}
        }
    }

    /// One step back out. Returns whether there was one.
    pub(super) fn go_out(&mut self) -> bool {
        if self.pages.len() > 1 {
            self.pages.pop();
            self.settle(Reads::Now);
            true
        } else {
            std::mem::replace(&mut self.width, Width::Split) == Width::Full
        }
    }

    /// Everything about the open island goes: it folded.
    pub(super) fn put_down(&mut self, tx: &mut Tx) {
        if self.mode == mode::Mode::Keys && self.pages.is_empty() {
            return;
        }
        self.stop_writing(tx);
        self.mode = mode::Mode::Keys;
        self.width = Width::Split;
        self.marked = None;
        self.pages.clear();
        self.settle(Reads::Now);
        self.act(act::Event::Cancel, tx);
    }
}
