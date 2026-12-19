//! Moving through the open drawer from the keyboard: Ctrl+N / Ctrl+P (or Down / Up) move the
//! highlight, and Return on an empty composer acts on the highlighted row.

use rune::Tx;

use super::{Drawer, Island, Notch, Source};

impl Notch {
    /// The drawer whose rows the keyboard moves through, if one is open.
    fn nav_drawer(&self) -> Option<Drawer> {
        if self.open_panel().is_some() {
            return None;
        }
        match self.island {
            Island::Open { drawer: Some(d @ (Drawer::Inbox | Drawer::Agents)), .. } => Some(d),
            _ => None,
        }
    }

    fn nav_len(&self, drawer: Drawer) -> usize {
        match drawer {
            Drawer::Inbox => self.alerts.len() + self.inbox.len(),
            Drawer::Agents => self.agents.len(),
            Drawer::Chat => 0,
        }
    }

    /// Move the drawer's highlight by `by` rows, wrapping. Returns whether a drawer took it.
    pub(super) fn nav_move(&mut self, by: isize, tx: &mut Tx) -> bool {
        let Some(drawer) = self.nav_drawer() else { return false };
        let n = self.nav_len(drawer);
        if n == 0 {
            return true;
        }
        self.row = (self.row % n).wrapping_add_signed(by + n as isize) % n;
        tx.scroll_into_view(self.row_key(drawer, self.row));
        true
    }

    /// The key of the drawer's `index`th row, as the view names it.
    pub(super) fn row_key(&self, drawer: Drawer, index: usize) -> String {
        match drawer {
            Drawer::Inbox if index < self.alerts.len() => format!("alert-{index}"),
            Drawer::Inbox => format!("inbox-{}", index - self.alerts.len()),
            Drawer::Agents => format!("agent-{index}"),
            Drawer::Chat => String::new(),
        }
    }

    /// Whether the drawer's `index`th row is the highlighted one.
    pub(super) fn highlighted(&self, drawer: Drawer, index: usize) -> bool {
        self.nav_drawer() == Some(drawer) && self.row % self.nav_len(drawer).max(1) == index
    }

    /// Backspace on an empty composer: archive the highlighted conversation or agent session,
    /// which leaves the list now (the next snapshot agrees). Sign-in alerts stay. Returns
    /// whether a row took it.
    pub(super) fn nav_archive(&mut self) -> bool {
        let Some(drawer) = self.nav_drawer() else { return false };
        let n = self.nav_len(drawer);
        if n == 0 || !self.input.text.is_empty() {
            return false;
        }
        let i = self.row % n;
        let thread = match drawer {
            Drawer::Inbox if i < self.alerts.len() => return true,
            Drawer::Inbox => self.inbox.remove(i - self.alerts.len()).thread,
            Drawer::Agents => self.agents.remove(i).thread,
            Drawer::Chat => return false,
        };
        if let (Some(thread), Source::Live(feed)) = (thread, &self.source) {
            feed.cmd(crate::live::Cmd::Archive(thread, true));
        }
        // The highlight stays in place: on the next row, or the last one.
        self.row = i.min(self.nav_len(drawer).saturating_sub(1));
        true
    }

    /// Return on an empty composer: sign in the highlighted alert, reply to the highlighted
    /// message, or write to the highlighted agent. Returns whether a row took it.
    pub(super) fn nav_activate(&mut self, tx: &mut Tx) -> bool {
        let Some(drawer) = self.nav_drawer() else { return false };
        let n = self.nav_len(drawer);
        if n == 0 || !self.input.text.trim().is_empty() {
            return false;
        }
        let i = self.row % n;
        match drawer {
            Drawer::Inbox if i < self.alerts.len() => self.fix_alert(i, tx),
            Drawer::Inbox => self.open_detail(Drawer::Inbox, i - self.alerts.len(), tx),
            Drawer::Agents => self.open_detail(Drawer::Agents, i, tx),
            Drawer::Chat => return false,
        }
        true
    }
}
