//! What the feed holds: conversations, coding agents and Claude Projects, questions from
//! Shhh's own jobs, sign-in alerts, and Shhh's conversation. Every one is an [`Item`], so the
//! list, the pane, the button and undo treat them alike. [`ItemId`] names one for as long as it
//! exists, wherever new arrivals move it.

use std::borrow::Cow;

use shhh_ai::project_thread::Progress;
use shhh_core::{Prepared, ThreadId};
use shhh_store::Triage;

use super::{Notch, SignIn};
use crate::connectors::ConnectorSpec;
use crate::harness::asks::Ask;
use crate::ui::icons::Brand;

/// Which item: the same one after the feed changes around it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ItemId {
    /// An account that needs signing in, by name.
    Alert(Box<str>),
    /// A conversation or a coding agent's session.
    Thread(ThreadId),
    /// A Claude Project, by its `chan_…` id.
    Project(Box<str>),
    /// A question from one of Shhh's own jobs.
    Ask(u64),
    /// Shhh's own conversation.
    Shhh,
}

impl ItemId {
    /// The key of its row. No slashes: Rune reads those as a path.
    pub fn row_key(&self) -> String {
        match self {
            ItemId::Alert(name) => format!("feed-alert-{}", name.replace('/', "|")),
            ItemId::Thread(t) => format!("feed-{}", t.0.replace('/', "|")),
            ItemId::Project(key) => format!("feed-project-{key}"),
            ItemId::Ask(id) => format!("feed-ask-{id}"),
            ItemId::Shhh => "feed-shhh".into(),
        }
    }
}

/// One conversation an item stands for, and how it was in the last snapshot.
#[derive(Clone, Debug, PartialEq)]
pub struct Stand {
    pub thread: ThreadId,
    pub triage: Triage,
}

/// One row of the feed, and what its page needs before the messages load.
#[derive(Clone, Debug)]
pub struct Item {
    pub id: ItemId,
    pub brand: Brand,
    pub who: String,
    /// Where it's from: "Discord", "shhh · main", "Shhh project".
    pub source: String,
    /// What it says, in a line.
    pub line: String,
    pub time: String,
    /// Its last activity, in Unix seconds: where it falls in the feed.
    pub at: u64,
    /// Whether it's waiting on the person.
    pub needs: bool,
    /// Whether an agent is working in it.
    pub busy: bool,
    pub prepared: Option<Prepared>,
    /// The conversations it stands for: its own; or a project's coordinator, then its threads.
    pub stands: Vec<Stand>,
    /// The conversation writing to it goes to.
    pub thread: Option<ThreadId>,
    pub kind: Kind,
}

/// What an item is.
#[derive(Clone, Debug)]
pub enum Kind {
    /// People.
    Conversation { mail: bool, failed: bool, private: bool },
    /// One coding agent's session, and the Claude Project it runs for, by its key.
    Session { failed: bool, private: bool, project: Option<Box<str>> },
    /// A Claude Project. Threads that need the person have rows of their own.
    Project(Box<Project>),
    /// An account to sign in to again, when Shhh knows how.
    Alert { why: String, spec: Option<&'static ConnectorSpec> },
    Ask(Box<Ask>),
    Shhh,
}

impl Item {
    /// Whether it can be archived or put off.
    pub fn leaves(&self) -> bool {
        !self.stands.is_empty()
    }

    /// Its last message couldn't be sent.
    pub fn failed(&self) -> bool {
        matches!(self.kind, Kind::Conversation { failed: true, .. } | Kind::Session { failed: true, .. })
    }

    pub fn private(&self) -> bool {
        matches!(self.kind, Kind::Conversation { private: true, .. } | Kind::Session { private: true, .. })
    }

    /// The reply that's ready to send as it is.
    pub fn ready(&self) -> Option<&str> {
        let p = self.prepared.as_ref().filter(|p| p.needs)?;
        (!p.reply.trim().is_empty()).then_some(&*p.reply)
    }

    /// The answers it offers, to pick one.
    pub fn options(&self) -> &[shhh_core::Choice] {
        match &self.kind {
            Kind::Ask(ask) => &ask.options,
            _ => self.prepared.as_ref().filter(|p| p.needs).map_or(&[], |p| &p.options),
        }
    }

    /// How many sessions it has working.
    pub fn working(&self) -> usize {
        match &self.kind {
            Kind::Project(p) => p.count(ThreadState::Working),
            _ => usize::from(self.busy),
        }
    }
}

/// A Claude Project in the feed.
#[derive(Clone, Debug, PartialEq)]
pub struct Project {
    pub coordinator: Coordinator,
    /// Newest first.
    pub threads: Vec<ProjectThread>,
}

impl Project {
    pub fn count(&self, state: ThreadState) -> usize {
        self.threads.iter().filter(|t| t.state == state).count()
    }

    /// Its threads in the order they show: by group, newest first in each.
    pub fn shown(&self) -> impl Iterator<Item = &ProjectThread> {
        ThreadState::ALL.into_iter().flat_map(|state| self.threads.iter().filter(move |t| t.state == state))
    }
}

/// Whether the project's own chat is here to read and write in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Coordinator {
    Here,
    /// Connecting Claude Projects would bring it in.
    SignIn,
    /// Claude Projects is connected, and it hasn't come in.
    Unknown,
}

/// One of a project's threads.
#[derive(Clone, Debug, PartialEq)]
pub struct ProjectThread {
    pub title: String,
    pub state: ThreadState,
    /// How long ago it last did something ("4m").
    pub age: String,
    pub brand: Brand,
    pub thread: ThreadId,
    /// What it last said.
    pub line: String,
    /// How far along its checklist it is.
    pub progress: Option<Progress>,
}

/// The groups a project's threads show in, in this order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ThreadState {
    WaitingOnYou,
    Working,
    Idle,
    Resolved,
}

impl ThreadState {
    pub const ALL: [ThreadState; 4] = [ThreadState::WaitingOnYou, ThreadState::Working, ThreadState::Idle, ThreadState::Resolved];

    pub fn label(self) -> &'static str {
        match self {
            ThreadState::WaitingOnYou => "Waiting on you",
            ThreadState::Working => "Working",
            ThreadState::Idle => "Idle",
            ThreadState::Resolved => "Resolved",
        }
    }
}

/// One row of the feed: an index into [`Notch::items`], or Shhh's own conversation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Entry {
    Item(usize),
    Shhh,
}

impl Notch {
    /// The feed: one timeline of everything, newest first. What Shhh itself needs (accounts to
    /// sign in to, its jobs' questions) leads it, since it's true now; Shhh's conversation has
    /// a row once it has anything in it.
    pub fn timeline(&self) -> Vec<Entry> {
        let mut dated: Vec<(bool, u64, Entry)> = Vec::with_capacity(self.items.len() + 1);
        dated.extend(self.items.iter().enumerate().map(|(i, it)| {
            let first = matches!(it.kind, Kind::Alert { .. } | Kind::Ask(_));
            (first, it.at, Entry::Item(i))
        }));
        if !self.chat.is_empty() || self.sign_in != SignIn::Idle {
            dated.push((self.sign_in != SignIn::Idle, self.chat_at, Entry::Shhh));
        }
        // Stable, so rows with the same time keep the order their source gave them.
        dated.sort_by_key(|(first, at, _)| std::cmp::Reverse((*first, *at)));
        dated.into_iter().map(|(_, _, e)| e).collect()
    }

    /// The item at `entry`. Shhh's own is put together from its conversation.
    pub(super) fn item_at(&self, entry: Entry) -> Option<Cow<'_, Item>> {
        match entry {
            Entry::Item(i) => self.items.get(i).map(Cow::Borrowed),
            Entry::Shhh => Some(Cow::Owned(self.shhh_item())),
        }
    }

    pub(super) fn item(&self, id: &ItemId) -> Option<Cow<'_, Item>> {
        self.entry_of(id).and_then(|e| self.item_at(e))
    }

    fn shhh_item(&self) -> Item {
        let line = match (&self.sign_in, self.chat.last()) {
            (SignIn::Active { who, .. }, _) => format!("Connecting {who}"),
            (SignIn::Idle, Some(said)) if said.mine => format!("You: {}", said.words()),
            (SignIn::Idle, said) => said.map_or_else(String::new, |s| s.words().into_owned()),
        };
        let time = if self.chat_at == 0 { String::new() } else { crate::ui::time::age(self.chat_at, shhh_core::now_unix()) };
        Item {
            id: ItemId::Shhh,
            brand: Brand::Other,
            who: "Shhh".into(),
            source: String::new(),
            line,
            time,
            at: self.chat_at,
            needs: self.sign_in != SignIn::Idle,
            busy: false,
            prepared: None,
            stands: Vec::new(),
            thread: None,
            kind: Kind::Shhh,
        }
    }

    /// Where `id` is now, if the feed still holds it. A project's thread without a row of its
    /// own is where its project is.
    pub(super) fn entry_of(&self, id: &ItemId) -> Option<Entry> {
        if *id == ItemId::Shhh {
            return Some(Entry::Shhh);
        }
        self.items.iter().position(|it| it.id == *id).map(Entry::Item)
    }

    /// The Claude Project `key`, while the feed holds it.
    pub(super) fn project(&self, key: &str) -> Option<&Project> {
        self.items.iter().find_map(|it| match (&it.id, &it.kind) {
            (ItemId::Project(k), Kind::Project(p)) if **k == *key => Some(p.as_ref()),
            _ => None,
        })
    }

    /// What the Claude Project `key` is called.
    pub(super) fn project_name(&self, key: &str) -> String {
        let named = |it: &&Item| matches!(&it.id, ItemId::Project(k) if **k == *key);
        self.items.iter().find(named).map_or_else(|| "this project".to_owned(), |it| it.who.clone())
    }

    /// How many items need the person.
    pub fn needing(&self) -> usize {
        self.items.iter().filter(|it| it.needs).count() + usize::from(self.sign_in != SignIn::Idle)
    }
}
