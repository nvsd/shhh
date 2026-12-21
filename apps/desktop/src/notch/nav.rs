//! Moving through the feed from the keyboard: Ctrl+N / Ctrl+P (or Down / Up) move the
//! highlight, Return on an empty composer opens the highlighted row, and Backspace on an empty
//! composer archives it.

use rune::Tx;

use super::{Drawer, Entry, Island, Notch, Source};

impl Notch {
    /// Whether the keyboard moves through the feed: it shows, with no row open.
    fn on_feed(&self) -> bool {
        self.open_panel().is_none() && matches!(self.island, Island::Open { drawer: Some(Drawer::Feed), .. })
    }

    /// Move the feed's highlight by `by` rows, wrapping. Returns whether the feed took it.
    pub(super) fn nav_move(&mut self, by: isize, tx: &mut Tx) -> bool {
        if !self.on_feed() {
            return false;
        }
        let n = self.timeline().len();
        if n == 0 {
            return true;
        }
        self.row = (self.row % n).wrapping_add_signed(by + n as isize) % n;
        tx.scroll_into_view(row_key(self.row));
        true
    }

    /// Whether the feed's `index`th row is the highlighted one.
    pub(super) fn highlighted(&self, index: usize, rows: usize) -> bool {
        self.on_feed() && self.row % rows.max(1) == index
    }

    /// Backspace on an empty composer: archive the highlighted conversation or agent session,
    /// which leaves the feed now (the next snapshot agrees). Sign-in alerts and Shhh's own
    /// conversation stay. Returns whether the feed took it.
    pub(super) fn nav_archive(&mut self) -> bool {
        if !self.on_feed() || !self.input.text.is_empty() {
            return false;
        }
        let feed = self.timeline();
        let Some(&entry) = feed.get(self.row % feed.len().max(1)) else { return true };
        let thread = match entry {
            Entry::Message(i) => self.inbox.remove(i).thread,
            Entry::Agent(i) => self.agents.remove(i).thread,
            Entry::Alert(_) | Entry::Shhh => return true,
        };
        if let (Some(thread), Source::Live(feed)) = (thread, &self.source) {
            feed.cmd(crate::live::Cmd::Archive(thread, true));
        }
        // The highlight stays in place: on the next row, or the last one.
        self.row = self.row.min(feed.len().saturating_sub(2));
        true
    }

    /// Return on an empty composer: open the highlighted row. Returns whether the feed took it.
    pub(super) fn nav_activate(&mut self, tx: &mut Tx) -> bool {
        if !self.on_feed() || !self.input.text.trim().is_empty() {
            return false;
        }
        let feed = self.timeline();
        let Some(&entry) = feed.get(self.row % feed.len().max(1)) else { return false };
        self.open_entry(entry, tx);
        true
    }
}

/// The key of the feed's `index`th row, as the view names it.
pub(super) fn row_key(index: usize) -> String {
    format!("feed-{index}")
}
