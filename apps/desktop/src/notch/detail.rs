//! A row opened up: clicking a message or an agent in the feed swaps the feed for a panel with
//! the whole conversation, where the composer replies to it. Back (or Esc) returns to the feed,
//! and Ctrl+N / Ctrl+P step to the next or previous item in the feed.
//!
//! A Claude Project opens on its coordinator's conversation, with the project's threads grouped
//! beside it ([`project`]). Clicking a thread opens it like any session, and back returns to
//! the project.

use rune::{Cursor, El, ScrollSpec, Tx, col, el, row, spacer, text};
use shhh_core::ThreadId;

use crate::ui::icons::Brand;
use super::view::{BLACK, BODY, INK, META, TITLE, hover, ink2, ink3, well};
use super::{AgentKind, CHAT_CAP, Drawer, Entry, Island, MAX_ROWS, Notch, OPEN_W, ROW, Said, Source, To};

/// The panel's header, above the conversation.
pub const HEAD: f32 = 32.0;
/// The conversation's scrolling height.
pub const BODY_H: f32 = MAX_ROWS as f32 * ROW;

/// Which of the feed's lists an opened row came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// A conversation ([`Notch::inbox`]).
    Message,
    /// A coding agent's session or a Claude Project ([`Notch::agents`]).
    Agent,
}

impl Kind {
    fn entry(self, index: usize) -> Entry {
        match self {
            Kind::Message => Entry::Message(index),
            Kind::Agent => Entry::Agent(index),
        }
    }
}

/// What the feed shows.
#[derive(Clone, Debug, PartialEq)]
pub enum Panel {
    /// Its rows.
    List,
    /// One row opened up: the `index`th of `kind`.
    Detail { kind: Kind, index: usize, title: String, brand: Brand, thread: Option<ThreadId>, lines: Vec<Said>, back: Back },
    /// A Claude Project (the `index`th agents row): its coordinator's conversation, when Claude
    /// Projects is connected, and its threads.
    Project { index: usize, key: Box<str>, title: String, coordinator: Option<ThreadId>, lines: Vec<Said> },
}

/// Where back goes from an opened row.
#[derive(Clone, Debug, PartialEq)]
pub enum Back {
    /// The feed.
    List,
    /// The project the thread is in.
    Project { index: usize },
}

/// The person's name for a project's coordinator, as the composer says it.
const COORDINATOR: &str = "the coordinator";

impl Notch {
    /// Open the `index`th message or agent session in its own panel.
    pub(super) fn open_detail(&mut self, kind: Kind, index: usize, tx: &mut Tx) {
        let (title, brand, thread, first) = match kind {
            Kind::Message => match self.inbox.get(index) {
                Some(r) => (r.title.clone(), r.brand, r.thread.clone(), r.body.clone()),
                None => return,
            },
            Kind::Agent => match self.agents.get(index) {
                Some(a) if matches!(a.kind, AgentKind::Project(_)) => return self.open_project(index, tx),
                Some(a) => (a.name.clone(), a.brand, a.thread.clone(), format!("{} · {}", a.task, a.status)),
                None => return,
            },
        };
        self.open_thread(kind, index, title, brand, thread, first, Back::List, tx);
    }

    /// Open what a feed row stands for: a sign-in for an alert, Shhh's conversation, or the
    /// row's own panel.
    pub(super) fn open_entry(&mut self, entry: Entry, tx: &mut Tx) {
        match entry {
            Entry::Alert(i) => self.fix_alert(i, tx),
            Entry::Message(i) => self.open_detail(Kind::Message, i, tx),
            Entry::Agent(i) => self.open_detail(Kind::Agent, i, tx),
            Entry::Shhh => {
                self.close_detail();
                self.show(Drawer::Chat, tx);
                tx.focus("input", false);
            }
        }
    }

    /// Keep the feed's highlight on `entry`, so back lands where you were.
    fn highlight(&mut self, entry: Entry) {
        if let Some(i) = self.timeline().iter().position(|e| *e == entry) {
            self.row = i;
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn open_thread(&mut self, kind: Kind, index: usize, title: String, brand: Brand, thread: Option<ThreadId>, first: String, back: Back, tx: &mut Tx) {
        self.follow(thread.as_ref());
        self.to = To::Person { name: title.clone(), thread: thread.clone() };
        let lines = vec![Said { mine: false, text: first }];
        self.panel = Panel::Detail { kind, index, title, brand, thread, lines, back };
        self.highlight(kind.entry(index));
        self.show(Drawer::Feed, tx);
        tx.focus("input", false);
    }

    /// Open the `index`th agents row, a Claude Project: the composer talks to its coordinator.
    pub(super) fn open_project(&mut self, index: usize, tx: &mut Tx) {
        let Some(a) = self.agents.get(index) else { return };
        let AgentKind::Project(p) = &a.kind else { return };
        let (key, title, coordinator) = (p.key.clone(), a.name.clone(), a.thread.clone());
        self.follow(coordinator.as_ref());
        self.to = match &coordinator {
            Some(t) => To::Person { name: COORDINATOR.into(), thread: Some(t.clone()) },
            None => To::Shhh,
        };
        self.panel = Panel::Project { index, key, title, coordinator, lines: Vec::new() };
        self.highlight(Entry::Agent(index));
        self.show(Drawer::Feed, tx);
        tx.focus("input", false);
    }

    /// Open the `thread`th thread of the project open in the panel.
    pub(super) fn open_project_thread(&mut self, thread: usize, tx: &mut Tx) {
        let Panel::Project { index, key, .. } = &self.panel else { return };
        let index = *index;
        let Some(AgentKind::Project(p)) = self.agents.get(index).map(|a| &a.kind) else { return };
        if p.key != *key {
            return;
        }
        let Some(t) = p.threads.get(thread) else { return };
        let (title, brand, id, first) = (t.title.clone(), t.brand, t.thread.clone(), format!("{} · {}", t.state.label(), t.age));
        self.open_thread(Kind::Agent, index, title, brand, Some(id), first, Back::Project { index }, tx);
    }

    /// Follow a conversation's messages in the backend, or nothing.
    fn follow(&mut self, thread: Option<&ThreadId>) {
        if let Source::Live(feed) = &mut self.source {
            match thread {
                Some(t) => feed.follow(t.clone()),
                None => feed.unfollow(),
            }
        }
    }

    /// Back one step: a project's thread returns to the project, anything else to the feed.
    pub(super) fn back_out(&mut self, tx: &mut Tx) {
        match &self.panel {
            Panel::Detail { back: Back::Project { index }, .. } => {
                let index = *index;
                self.open_project(index, tx);
            }
            _ => self.close_detail(),
        }
    }

    /// Back to the feed: the composer talks to Shhh again.
    pub(super) fn close_detail(&mut self) {
        if !matches!(std::mem::replace(&mut self.panel, Panel::List), Panel::List) {
            self.to = To::Shhh;
            if let Source::Live(feed) = &mut self.source {
                feed.unfollow();
            }
        }
    }

    /// Ctrl+N / Ctrl+P in a panel: open the next or previous message or agent in the feed
    /// instead, wrapping. Alerts and Shhh's own row are passed over: they open elsewhere.
    pub(super) fn step_detail(&mut self, by: isize, tx: &mut Tx) -> bool {
        let here = match self.panel {
            Panel::List => return false,
            Panel::Detail { kind, index, .. } => kind.entry(index),
            Panel::Project { index, .. } => Entry::Agent(index),
        };
        let feed = self.timeline();
        let n = feed.len();
        let Some(at) = feed.iter().position(|e| *e == here) else { return true };
        let next = (1..n)
            .map(|k| feed[(at as isize + by * k as isize).rem_euclid(n as isize) as usize])
            .find(|e| matches!(e, Entry::Message(_) | Entry::Agent(_)));
        if let Some(next) = next {
            self.open_entry(next, tx);
        }
        true
    }

    /// The backend's messages for the open panel's conversation.
    pub(super) fn detail_messages(&mut self, from: &ThreadId, said: Vec<Said>) {
        let (Panel::Detail { thread: Some(t), lines, .. } | Panel::Project { coordinator: Some(t), lines, .. }) = &mut self.panel else {
            return;
        };
        if t == from && !said.is_empty() {
            *lines = said;
        }
    }

    /// Your reply, shown in the panel at once.
    pub(super) fn detail_said(&mut self, text: &str) {
        if let Panel::Detail { lines, .. } | Panel::Project { coordinator: Some(_), lines, .. } = &mut self.panel {
            lines.push(Said { mine: true, text: text.to_owned() });
            if lines.len() > CHAT_CAP {
                let extra = lines.len() - CHAT_CAP;
                lines.drain(..extra);
            }
        }
    }

    /// The panel the feed shows, if a row is open in it.
    pub(super) fn open_panel(&self) -> Option<&Panel> {
        match (&self.panel, self.island) {
            (Panel::List, _) => None,
            (panel, Island::Open { drawer: Some(Drawer::Feed), .. }) => Some(panel),
            _ => None,
        }
    }

    /// Whether the composer is talking to Shhh only because the open project has no
    /// coordinator to talk to.
    pub(super) fn project_without_coordinator(&self) -> bool {
        matches!(self.open_panel(), Some(Panel::Project { coordinator: None, .. }))
    }
}

/// The back control at the head of a panel.
fn back(label: String, key: &'static str) -> El {
    row()
        .key(key)
        .role("button")
        .label(format!("Back to {label}"))
        .h(24.0)
        .px(8.0)
        .gap(4.0)
        .radius(12.0)
        .center_y()
        .cursor(Cursor::Pointer)
        .hover_fill(hover())
        .child(text(format!("‹ {label}")).font(META).color(ink2()))
        .on_press(|s: &mut Notch, tx: &mut Tx| {
            s.back_out(tx);
            tx.focus("input", false);
        })
}

/// A conversation as bubbles, newest at the bottom.
fn bubbles(key: &str, lines: &[Said], width: f32) -> El {
    bubbles_in(key, lines, width, BODY_H)
}

/// [`bubbles`] in a column `width` wide and `height` tall.
pub(super) fn bubbles_in(key: &str, lines: &[Said], width: f32, height: f32) -> El {
    let mut convo = col().key(key.to_owned()).w_full().h(height).gap(6.0).py(4.0).scroll(ScrollSpec::stick_bottom());
    for (i, said) in lines.iter().enumerate() {
        let bubble = el()
            .max_w(width - 60.0)
            .shrink()
            .px(12.0)
            .py(8.0)
            .radius(16.0)
            .fill(if said.mine { INK } else { well() })
            .child(text(said.text.clone()).font(BODY).color(if said.mine { BLACK } else { INK }).wrap().shrink());
        let line = row().key(format!("{key}-{i}")).w_full();
        convo = convo.child(if said.mine { line.child(spacer()).child(bubble) } else { line.child(bubble).child(spacer()) });
    }
    convo
}

pub fn view(s: &Notch) -> El {
    match s.open_panel() {
        Some(Panel::Detail { title, brand, lines, back: to, .. }) => {
            let back_to = match to {
                Back::Project { index } => s.agents.get(*index).map_or_else(|| "Feed".to_owned(), |a| a.name.clone()),
                Back::List => "Feed".to_owned(),
            };
            let head = row()
                .key("detail-head")
                .w_full()
                .h(HEAD)
                .gap(10.0)
                .center_y()
                .child(back(back_to, "detail-back"))
                .child(match super::view::logo(*brand) {
                    Some(l) => l.size(24.0, 24.0),
                    None => el(),
                })
                .child(text(title.clone()).font(TITLE).color(INK).truncate().shrink())
                .child(spacer())
                .child(text("esc to go back").font(META).color(ink3()));
            col().key("detail").w_full().pb(8.0).child(head).child(bubbles("detail-lines", lines, OPEN_W - 60.0))
        }
        Some(Panel::Project { .. }) => super::project::view(s),
        _ => el().key("detail"),
    }
}
