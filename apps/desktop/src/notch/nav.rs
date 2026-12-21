//! Moving through the feed from the keyboard: Ctrl+N / Ctrl+P (or Down / Up) move the
//! highlight, and Return on an empty composer opens the highlighted item. What can be done to an
//! item is in [`super::act`].

use rune::Tx;

use super::{Drawer, Entry, Island, ItemId, Notch, act};

impl Notch {
    /// Whether the keyboard moves through the feed: it shows, with nothing open over it.
    pub(super) fn on_feed(&self) -> bool {
        self.pages.is_empty() && matches!(self.island, Island::Open { drawer: Some(Drawer::Feed), .. })
    }

    /// Where the highlight is in `feed`: on the marked item, or the top one.
    pub(super) fn marked_at(&self, feed: &[Entry]) -> usize {
        let marked = self.marked.as_ref().and_then(|id| self.entry_of(id));
        marked.and_then(|entry| feed.iter().position(|e| *e == entry)).unwrap_or(0)
    }

    /// The item the keyboard acts on: the open one, or the feed's highlighted one.
    pub(super) fn current(&self) -> Option<ItemId> {
        if let Some(page) = self.page() {
            return Some(page.id());
        }
        if !self.on_feed() {
            return None;
        }
        let feed = self.timeline();
        self.id_of(*feed.get(self.marked_at(&feed))?)
    }

    /// Move the feed's highlight by `by` rows, wrapping. Returns whether the feed took it.
    pub(super) fn nav_move(&mut self, by: isize, tx: &mut Tx) -> bool {
        if !self.on_feed() {
            return false;
        }
        self.act(act::Event::Cancel, tx);
        let feed = self.timeline();
        if feed.is_empty() {
            return true;
        }
        let next = (self.marked_at(&feed) as isize + by).rem_euclid(feed.len() as isize) as usize;
        self.marked = self.id_of(feed[next]);
        if let Some(id) = &self.marked {
            tx.scroll_into_view(id.row_key());
        }
        true
    }

    /// Return on an empty composer: open the highlighted row. Returns whether the feed took it.
    pub(super) fn nav_activate(&mut self, tx: &mut Tx) -> bool {
        if !self.on_feed() || self.typing() {
            return false;
        }
        let Some(id) = self.current() else { return false };
        self.open_item_by(&id, tx);
        true
    }
}
