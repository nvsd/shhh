//! A row opened up: clicking a message or an agent swaps its drawer for a panel with the whole
//! conversation, where the composer replies to it. Back (or Esc) returns to the list, and
//! Ctrl+N / Ctrl+P step to the next or previous row's panel.

use rune::{Cursor, El, ScrollSpec, Tx, col, el, row, spacer, text};
use shhh_core::ThreadId;

use crate::ui::icons::Brand;
use super::view::{BLACK, BODY, INK, META, TITLE, hover, ink2, ink3, well};
use super::{CHAT_CAP, Drawer, Island, MAX_ROWS, Notch, OPEN_W, ROW, Said, Source, To};

/// The panel's header, above the conversation.
pub const HEAD: f32 = 32.0;
/// The conversation's scrolling height.
pub const BODY_H: f32 = MAX_ROWS as f32 * ROW;

/// What a drawer shows.
#[derive(Clone, Debug, PartialEq)]
pub enum Panel {
    /// Its rows.
    List,
    /// One row opened up: the `index`th row of `drawer`.
    Detail { drawer: Drawer, index: usize, title: String, brand: Brand, thread: Option<ThreadId>, lines: Vec<Said> },
}

impl Notch {
    /// Open the `index`th message (inbox) or session (agents) in its own panel.
    pub(super) fn open_detail(&mut self, drawer: Drawer, index: usize, tx: &mut Tx) {
        let (title, brand, thread, first) = match drawer {
            Drawer::Inbox => match self.inbox.get(index) {
                Some(r) => (r.title.clone(), r.brand, r.thread.clone(), r.body.clone()),
                None => return,
            },
            Drawer::Agents => match self.agents.get(index) {
                Some(a) => (a.name.clone(), a.brand, a.thread.clone(), format!("{} · {}", a.task, a.status)),
                None => return,
            },
            Drawer::Chat => return,
        };
        if let (Source::Live(feed), Some(t)) = (&mut self.source, &thread) {
            feed.follow(t.clone());
        }
        self.to = To::Person { name: title.clone(), thread: thread.clone() };
        let lines = vec![Said { mine: false, text: first }];
        self.panel = Panel::Detail { drawer, index, title, brand, thread, lines };
        self.row = if drawer == Drawer::Inbox { self.alerts.len() + index } else { index };
        self.show(drawer, tx);
        tx.focus("input", false);
    }

    /// Back to the list: the composer talks to Shhh again.
    pub(super) fn close_detail(&mut self) {
        if let Panel::Detail { .. } = std::mem::replace(&mut self.panel, Panel::List) {
            self.to = To::Shhh;
            if let Source::Live(feed) = &mut self.source {
                feed.unfollow();
            }
        }
    }

    /// Ctrl+N / Ctrl+P in a panel: open the next or previous row instead.
    pub(super) fn step_detail(&mut self, by: isize, tx: &mut Tx) -> bool {
        let Panel::Detail { drawer, index, .. } = self.panel else { return false };
        let n = match drawer {
            Drawer::Inbox => self.inbox.len(),
            Drawer::Agents => self.agents.len(),
            Drawer::Chat => 0,
        };
        if n > 0 {
            let next = (index % n).wrapping_add_signed(by + n as isize) % n;
            self.open_detail(drawer, next, tx);
        }
        true
    }

    /// The backend's messages for the open panel's conversation.
    pub(super) fn detail_messages(&mut self, from: &ThreadId, said: Vec<Said>) {
        if let Panel::Detail { thread: Some(t), lines, .. } = &mut self.panel
            && t == from
            && !said.is_empty()
        {
            *lines = said;
        }
    }

    /// Your reply, shown in the panel at once.
    pub(super) fn detail_said(&mut self, text: &str) {
        if let Panel::Detail { lines, .. } = &mut self.panel {
            lines.push(Said { mine: true, text: text.to_owned() });
            if lines.len() > CHAT_CAP {
                let extra = lines.len() - CHAT_CAP;
                lines.drain(..extra);
            }
        }
    }

    /// The panel the open drawer shows, if a row is open in it.
    pub(super) fn open_panel(&self) -> Option<&Panel> {
        match (&self.panel, self.island) {
            (Panel::Detail { drawer, .. }, Island::Open { drawer: Some(d), .. }) if *drawer == d => Some(&self.panel),
            _ => None,
        }
    }
}

pub fn view(s: &Notch) -> El {
    let Some(Panel::Detail { title, brand, lines, drawer, .. }) = s.open_panel() else { return el().key("detail") };
    let back_to = if *drawer == Drawer::Agents { "Agents" } else { "Inbox" };
    let back = row()
        .key("detail-back")
        .role("button")
        .label(format!("Back to {back_to}"))
        .h(24.0)
        .px(8.0)
        .gap(4.0)
        .radius(12.0)
        .center_y()
        .cursor(Cursor::Pointer)
        .hover_fill(hover())
        .child(text(format!("‹ {back_to}")).font(META).color(ink2()))
        .on_press(|s: &mut Notch, tx: &mut Tx| {
            s.close_detail();
            tx.focus("input", false);
        });
    let head = row()
        .key("detail-head")
        .w_full()
        .h(HEAD)
        .gap(10.0)
        .center_y()
        .child(back)
        .child(match super::view::logo(*brand) {
            Some(l) => l.size(24.0, 24.0),
            None => el(),
        })
        .child(text(title.clone()).font(TITLE).color(INK).truncate().shrink())
        .child(spacer())
        .child(text("esc to go back").font(META).color(ink3()));
    let mut convo = col().key("detail-lines").w_full().h(BODY_H).gap(6.0).py(4.0).scroll(ScrollSpec::stick_bottom());
    for (i, said) in lines.iter().enumerate() {
        let bubble = el()
            .max_w(OPEN_W - 120.0)
            .shrink()
            .px(12.0)
            .py(8.0)
            .radius(16.0)
            .fill(if said.mine { INK } else { well() })
            .child(text(said.text.clone()).font(BODY).color(if said.mine { BLACK } else { INK }).wrap().shrink());
        let line = row().key(format!("detail-{i}")).w_full();
        convo = convo.child(if said.mine { line.child(spacer()).child(bubble) } else { line.child(bubble).child(spacer()) });
    }
    col().key("detail").w_full().pb(8.0).child(head).child(convo)
}
