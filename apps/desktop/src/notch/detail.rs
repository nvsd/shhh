//! What opens over the feed: clicking an item puts a page over it with the whole conversation,
//! where the composer replies. A Claude Project opens on its coordinator's conversation, with its
//! threads grouped beside it ([`super::project`]), and a thread opened from there is a page over
//! the project.
//!
//! Back (Esc, ⌘[ or the button) takes the top page off, so it always returns to what you were
//! looking at: the project, or the feed, scrolled where it was with the same item highlighted.
//! Ctrl+N / Ctrl+P and the header's arrows swap the top page for the next or previous one in
//! the list it came from.

use rune::{Cursor, El, ScrollSpec, Tx, col, el, row, spacer, text};
use shhh_core::ThreadId;

use super::view::{BLACK, BODY, I_DOWN, I_UP, INK, META, TITLE, hover, ink2, ink3, well};
use super::{AgentKind, CHAT_CAP, Drawer, Entry, Island, ItemId, MAX_ROWS, Notch, OPEN_W, ROW, Said, Source, To, act};
use crate::ui::icons::Brand;

/// The page's header, above the conversation.
pub const HEAD: f32 = 32.0;
/// The conversation's scrolling height.
pub const BODY_H: f32 = MAX_ROWS as f32 * ROW;

/// Something open over the feed.
#[derive(Clone, Debug, PartialEq)]
pub enum Page {
    /// A conversation or a coding agent's session.
    Thread { title: String, brand: Brand, thread: ThreadId, lines: Vec<Said> },
    /// A Claude Project: its coordinator's conversation, when Claude Projects is connected, and
    /// its threads.
    Project { key: Box<str>, title: String, coordinator: Option<ThreadId>, lines: Vec<Said> },
}

impl Page {
    pub fn id(&self) -> ItemId {
        match self {
            Page::Thread { thread, .. } => ItemId::Thread(thread.clone()),
            Page::Project { key, .. } => ItemId::Project(key.clone()),
        }
    }

    pub fn title(&self) -> &str {
        match self {
            Page::Thread { title, .. } | Page::Project { title, .. } => title,
        }
    }
}

/// The person's name for a project's coordinator, as the composer says it.
const COORDINATOR: &str = "the coordinator";

impl Notch {
    /// Open the item `id`, if the feed still holds it.
    pub(super) fn open_item_by(&mut self, id: &ItemId, tx: &mut Tx) {
        if let Some(entry) = self.entry_of(id) {
            self.open_entry(entry, tx);
        }
    }

    /// Open what a feed row stands for: a sign-in for an alert, Shhh's conversation, or the
    /// item's own page, straight over the feed.
    pub(super) fn open_entry(&mut self, entry: Entry, tx: &mut Tx) {
        let page = match entry {
            Entry::Alert(i) => return self.fix_alert(i, tx),
            Entry::Shhh => {
                self.close_pages();
                self.show(Drawer::Chat, tx);
                tx.focus("input", false);
                return;
            }
            Entry::Message(i) => {
                let Some(r) = self.inbox.get_mut(i) else { return };
                r.unread = false;
                Page::Thread { title: r.title.clone(), brand: r.brand, thread: r.thread.clone(), lines: vec![Said { mine: false, text: r.body.clone() }] }
            }
            Entry::Agent(i) => {
                let Some(a) = self.agents.get_mut(i) else { return };
                match &a.kind {
                    AgentKind::Session(thread) => {
                        a.stands.iter_mut().for_each(|s| s.unread = false);
                        let first = format!("{} · {}", a.task, a.status);
                        Page::Thread { title: a.name.clone(), brand: a.brand, thread: thread.clone(), lines: vec![Said { mine: false, text: first }] }
                    }
                    AgentKind::Project(p) => {
                        Page::Project { key: p.key.clone(), title: a.name.clone(), coordinator: p.coordinator.clone(), lines: Vec::new() }
                    }
                }
            }
        };
        if self.on_feed() {
            tx.read_scroll_offset("feed", |s: &mut Notch, at, _| s.scrolled = at.map_or(0.0, |at| at.offset[1]));
        }
        self.marked = Some(page.id());
        self.pages.clear();
        self.open_page(page, tx);
    }

    /// Open one of the threads of the project on screen, over the project.
    pub(super) fn open_project_thread(&mut self, thread: &ThreadId, tx: &mut Tx) {
        let Some(Page::Project { key, .. }) = self.pages.first() else { return };
        let Some(t) = self.project(key).and_then(|p| p.threads.iter().find(|t| t.thread == *thread)) else { return };
        let first = format!("{} · {}", t.state.label(), t.age);
        let page = Page::Thread { title: t.title.clone(), brand: t.brand, thread: t.thread.clone(), lines: vec![Said { mine: false, text: first }] };
        self.pages.truncate(1);
        self.open_page(page, tx);
    }

    fn open_page(&mut self, page: Page, tx: &mut Tx) {
        self.pages.push(page);
        self.act(act::Event::Cancel, tx);
        self.settle();
        self.show(Drawer::Feed, tx);
        tx.focus("input", false);
    }

    /// Point the composer and the backend at the top page: they always talk to, and follow,
    /// what is on screen.
    fn settle(&mut self) {
        let (to, follow) = match self.pages.last() {
            None | Some(Page::Project { coordinator: None, .. }) => (To::Shhh, None),
            Some(Page::Thread { title, thread, .. }) => (To::Person { name: title.clone(), thread: thread.clone() }, Some(thread.clone())),
            Some(Page::Project { coordinator: Some(t), .. }) => (To::Person { name: COORDINATOR.into(), thread: t.clone() }, Some(t.clone())),
        };
        self.to = to;
        if let Source::Live(feed) = &mut self.source {
            match follow {
                Some(thread) => feed.follow(thread),
                None => feed.unfollow(),
            }
        }
    }

    /// Back one step: a project's thread to the project, anything else to the feed as it was.
    pub(super) fn back_out(&mut self, tx: &mut Tx) {
        if self.pages.pop().is_none() {
            return;
        }
        self.act(act::Event::Cancel, tx);
        self.settle();
        if self.pages.is_empty() {
            tx.scroll_to_instant("feed", 0.0, self.scrolled);
        }
        tx.focus("input", false);
    }

    /// Straight back to the feed: the composer talks to Shhh again.
    pub(super) fn close_pages(&mut self) {
        if !self.pages.is_empty() {
            self.pages.clear();
            self.settle();
        }
    }

    /// Swap the top page for the next or previous one in the list it came from, wrapping: the
    /// project's threads, or the feed (passing over alerts and Shhh's own row, which open
    /// elsewhere). Returns whether there was a page.
    pub(super) fn step_page(&mut self, by: isize, tx: &mut Tx) -> bool {
        if let [Page::Project { key, .. }, Page::Thread { thread, .. }] = self.pages.as_slice() {
            let threads: Vec<&ThreadId> = self.project(key).map(|p| p.shown().map(|t| &t.thread).collect()).unwrap_or_default();
            if let Some(at) = threads.iter().position(|t| *t == thread) {
                let next = threads[(at as isize + by).rem_euclid(threads.len() as isize) as usize].clone();
                self.open_project_thread(&next, tx);
            }
            return true;
        }
        let Some(id) = self.pages.last().map(Page::id) else { return false };
        let feed = self.timeline();
        let n = feed.len() as isize;
        let at = self.entry_of(&id).and_then(|entry| feed.iter().position(|e| *e == entry));
        let next = at.and_then(|at| {
            let around = (1..n).map(|k| feed[(at as isize + by * k).rem_euclid(n) as usize]);
            around.into_iter().find(|e| matches!(e, Entry::Message(_) | Entry::Agent(_)))
        });
        if let Some(next) = next {
            self.open_entry(next, tx);
        }
        true
    }

    /// The backend's messages for a conversation: they fill the page that shows it.
    pub(super) fn page_messages(&mut self, from: &ThreadId, said: Vec<Said>) {
        if said.is_empty() {
            return;
        }
        for page in &mut self.pages {
            match page {
                Page::Thread { thread: t, lines, .. } | Page::Project { coordinator: Some(t), lines, .. } if t == from => {
                    *lines = said;
                    return;
                }
                _ => {}
            }
        }
    }

    /// Your reply, shown on the page at once.
    pub(super) fn page_said(&mut self, text: &str) {
        if let Some(Page::Thread { lines, .. } | Page::Project { coordinator: Some(_), lines, .. }) = self.pages.last_mut() {
            lines.push(Said { mine: true, text: text.to_owned() });
            if lines.len() > CHAT_CAP {
                let extra = lines.len() - CHAT_CAP;
                lines.drain(..extra);
            }
        }
    }

    /// The page on screen, if one is open over the feed.
    pub(super) fn page(&self) -> Option<&Page> {
        match self.island {
            Island::Open { drawer: Some(Drawer::Feed), .. } => self.pages.last(),
            _ => None,
        }
    }

    /// Whether the composer is talking to Shhh only because the open project has no
    /// coordinator to talk to.
    pub(super) fn project_without_coordinator(&self) -> bool {
        matches!(self.page(), Some(Page::Project { coordinator: None, .. }))
    }
}

/// The back control: where it goes, by name.
fn back(s: &Notch) -> El {
    let to = match s.pages.as_slice() {
        [.., under, _] => under.title().to_owned(),
        _ => "Feed".to_owned(),
    };
    row()
        .key("back")
        .role("button")
        .label(format!("Back to {to}"))
        .h(24.0)
        .max_w(140.0)
        .px(8.0)
        .radius(12.0)
        .center_y()
        .cursor(Cursor::Pointer)
        .hover_fill(hover())
        .child(text(format!("‹ {to}")).font(META).color(ink2()).truncate())
        .on_press(|s: &mut Notch, tx: &mut Tx| s.back_out(tx))
}

/// A page's header: back, what is open, and on the right what can be done with it and the
/// arrows to its neighbours.
pub(super) fn head(s: &Notch, page: &Page, brand: Brand, note: &'static str) -> El {
    let arrow = |key: &'static str, label: &'static str, mark: &'static rune::Icon, by: isize| {
        act::button(key.into(), label, mark, false).on_press(move |s: &mut Notch, tx: &mut Tx| {
            s.step_page(by, tx);
        })
    };
    let mut right = row().key("page-actions").gap(2.0).center_y();
    // A project's thread belongs to its project, which is what the feed holds.
    if s.pages.len() == 1 {
        right = right.child(act::strip(s, &page.id()));
    }
    row()
        .key("page-head")
        .w_full()
        .h(HEAD)
        .gap(10.0)
        .center_y()
        .child(back(s))
        .child(match super::view::logo(brand) {
            Some(l) => l.size(24.0, 24.0),
            None => el(),
        })
        .child(text(page.title().to_owned()).font(TITLE).color(INK).truncate().shrink())
        .child(text(note).font(META).color(ink3()))
        .child(spacer())
        .child(right.child(arrow("page-previous", "Previous", &I_UP, -1)).child(arrow("page-next", "Next", &I_DOWN, 1)))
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
    match s.page() {
        Some(page @ Page::Thread { brand, lines, .. }) => {
            col().key("detail").w_full().pb(8.0).child(head(s, page, *brand, "")).child(bubbles("detail-lines", lines, OPEN_W - 60.0))
        }
        Some(page @ Page::Project { key, coordinator, lines, .. }) => super::project::view(s, page, key, coordinator.is_some(), lines),
        None => el().key("detail"),
    }
}
