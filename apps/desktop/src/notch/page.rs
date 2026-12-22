//! What the pane shows: the selected item's page, and over it, in a Claude Project, one of the
//! project's threads.

use shhh_core::ThreadId;

use super::item::{Item, ItemId, Kind, ProjectThread};
use super::said::Said;
use super::{CHAT_CAP, Notch, Source};
use crate::live::Reads;
use crate::model::Msg;
use crate::ui::icons::Brand;

/// One item, opened. It outlives the item's row, so nothing vanishes while it's being read.
#[derive(Clone, Debug, PartialEq)]
pub struct Page {
    pub id: ItemId,
    pub brand: Brand,
    pub who: String,
    pub source: String,
    pub time: String,
    /// The conversation it shows, where writing on it goes.
    pub thread: Option<ThreadId>,
    /// Oldest first. Until the messages load, what the row said.
    pub lines: Vec<Said>,
    /// Items that look related, from what's on this Mac.
    pub related: Vec<Related>,
}

/// Something else worth seeing beside a page.
#[derive(Clone, Debug, PartialEq)]
pub struct Related {
    pub id: ItemId,
    pub who: Box<str>,
    pub line: Box<str>,
}

impl From<crate::related::Found> for Related {
    fn from(f: crate::related::Found) -> Related {
        Related { id: ItemId::Thread(f.thread), who: f.who, line: f.line }
    }
}

impl Page {
    fn of(item: &Item) -> Page {
        let lines = match item.kind {
            Kind::Conversation { .. } | Kind::Session { .. } => vec![Said::new(false, item.line.clone())],
            Kind::Project(_) | Kind::Alert { .. } | Kind::Ask(_) | Kind::Shhh => Vec::new(),
        };
        Page {
            id: item.id.clone(),
            brand: item.brand,
            who: item.who.clone(),
            source: item.source.clone(),
            time: item.time.clone(),
            thread: item.thread.clone(),
            lines,
            related: Vec::new(),
        }
    }

    fn of_thread(t: &ProjectThread, project: &str) -> Page {
        Page {
            id: ItemId::Thread(t.thread.clone()),
            brand: t.brand,
            who: t.title.clone(),
            source: format!("{project} project"),
            time: t.age.clone(),
            thread: Some(t.thread.clone()),
            lines: vec![Said::new(false, t.line.clone())],
            related: Vec::new(),
        }
    }
}

impl Notch {
    /// The page on screen.
    pub(super) fn page(&self) -> Option<&Page> {
        self.pages.last()
    }

    /// The Claude Project the thread on screen belongs to, by its key.
    pub(super) fn project_shown(&self) -> Option<Box<str>> {
        match self.pages.as_slice() {
            [Page { id: ItemId::Project(key), .. }, _] => Some(key.clone()),
            [page] => match self.item(&page.id).as_deref() {
                Some(Item { kind: Kind::Session { project, .. }, .. }) => project.clone(),
                _ => None,
            },
            _ => None,
        }
    }

    /// Put `item` in the pane, in place of what's there.
    pub(super) fn open_page(&mut self, item: Option<&Item>, reads: Reads) {
        self.pages.clear();
        self.pages.extend(item.map(Page::of));
        // Looking at a question isn't answering it.
        let waits = item.is_some_and(|it| it.needs && it.prepared.is_none() && !it.failed());
        self.settle(if waits { Reads::Never } else { reads });
    }

    /// Open one of the threads of the project on screen, over the project. Returns whether it's
    /// there.
    pub(super) fn open_project_thread(&mut self, thread: &ThreadId) -> bool {
        let Some(Page { id: ItemId::Project(key), who, .. }) = self.pages.first() else { return false };
        let found = self.project(key).and_then(|p| p.threads.iter().find(|t| t.thread == *thread));
        let Some(page) = found.map(|t| Page::of_thread(t, who)) else { return false };
        self.pages.truncate(1);
        self.pages.push(page);
        self.settle(Reads::Now);
        true
    }

    /// Have the backend follow what's on screen.
    pub(super) fn settle(&mut self, reads: Reads) {
        let thread = self.pages.last().and_then(|p| p.thread.clone());
        match (&mut self.source, thread) {
            (Source::Live(feed), Some(thread)) => {
                feed.cmd(crate::live::Cmd::Related(thread.clone()));
                feed.follow(thread, reads);
            }
            (Source::Live(feed), None) => feed.unfollow(),
            (Source::Demo { .. }, Some(thread)) => {
                let (lines, related) = super::demo::page(&thread);
                self.page_lines(&thread, lines);
                self.page_related(&thread, related);
            }
            (Source::Demo { .. }, None) => {}
        }
    }

    /// The backend's messages for a conversation: they fill the page that shows it.
    pub(super) fn page_messages(&mut self, thread: &ThreadId, msgs: &[Msg]) {
        // Two people or more besides you: say who says what.
        let mut others = msgs.iter().filter(|m| !m.from_me && !m.ai).map(|m| m.sender.as_str());
        let first = others.next();
        let group = others.any(|who| Some(who) != first);
        self.page_lines(thread, super::feed::said(msgs, group));
    }

    fn page_lines(&mut self, thread: &ThreadId, lines: Vec<Said>) {
        if !lines.is_empty()
            && let Some(page) = self.pages.iter_mut().find(|p| p.thread.as_ref() == Some(thread))
        {
            page.lines = lines;
        }
    }

    pub(super) fn page_related(&mut self, thread: &ThreadId, related: Vec<Related>) {
        if let Some(page) = self.pages.iter_mut().find(|p| p.thread.as_ref() == Some(thread)) {
            page.related = related;
        }
    }

    /// What the person just wrote, shown on the page at once.
    pub(super) fn page_said(&mut self, thread: &ThreadId, text: &str) {
        if let Some(page) = self.pages.iter_mut().find(|p| p.thread.as_ref() == Some(thread)) {
            page.lines.push(Said { at: shhh_core::now_unix(), ..Said::new(true, text) });
            let extra = page.lines.len().saturating_sub(CHAT_CAP);
            page.lines.drain(..extra);
        }
    }
}
