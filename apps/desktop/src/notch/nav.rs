//! Moving through the open drawer from the keyboard: Ctrl+N / Ctrl+P (or Down / Up) move the
//! highlight, and Return on an empty composer acts on the highlighted row.

use rune::Tx;

use super::{Drawer, Island, Notch, To};

impl Notch {
    /// The drawer whose rows the keyboard moves through, if one is open.
    fn nav_drawer(&self) -> Option<Drawer> {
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
            Drawer::Inbox => self.reply_to(i - self.alerts.len(), tx),
            Drawer::Agents => self.write_to_agent(i, tx),
            Drawer::Chat => return false,
        }
        true
    }

    /// The composer now sends to a coding agent's session.
    pub(super) fn write_to_agent(&mut self, index: usize, tx: &mut Tx) {
        let Some(agent) = self.agents.get(index) else { return };
        self.to = To::Person { name: agent.name.clone(), thread: agent.thread.clone() };
        tx.focus("input", false);
    }
}
