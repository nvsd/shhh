//! What the feed holds: conversations, coding agents and Claude Projects, sign-in alerts, and
//! Shhh's own conversation. [`ItemId`] names one for as long as it exists, wherever new arrivals
//! move it in the list; [`Entry`] says where it is now.

use shhh_core::ThreadId;
use shhh_store::Triage;

use super::{Notch, SignIn};
use crate::connectors::ConnectorSpec;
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
            ItemId::Shhh => "feed-shhh".into(),
        }
    }
}

/// A conversation waiting in the feed.
#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub brand: Brand,
    pub title: String,
    pub body: String,
    pub time: String,
    /// Its last activity, in Unix seconds: where it falls in the feed.
    pub at: u64,
    /// The conversation a reply goes to.
    pub thread: ThreadId,
    pub unread: bool,
    pub triage: Triage,
}

/// One conversation an item stands for, and how it was in the last snapshot.
#[derive(Clone, Debug, PartialEq)]
pub struct Stand {
    pub thread: ThreadId,
    pub unread: bool,
    pub triage: Triage,
}

/// A coding agent's session, or a Claude Project, in the feed.
#[derive(Clone, Debug, PartialEq)]
pub struct Agent {
    pub brand: Brand,
    pub name: String,
    pub task: String,
    pub status: String,
    pub busy: bool,
    /// Its last activity, in Unix seconds: where it falls in the feed.
    pub at: u64,
    /// The conversations it stands for: a session's one; a project's coordinator, once Claude
    /// Projects is connected, then every thread, newest first.
    pub stands: Vec<Stand>,
    /// One session, or a Claude Project and its threads.
    pub kind: AgentKind,
}

/// What an agent's row stands for.
#[derive(Clone, Debug, PartialEq)]
pub enum AgentKind {
    /// One coding agent's session, by its conversation: writing to it talks to the agent.
    Session(ThreadId),
    /// A Claude Project: its threads show inside it instead of as rows of their own.
    Project(Box<Project>),
}

/// A Claude Project in the feed.
#[derive(Clone, Debug, PartialEq)]
pub struct Project {
    /// The project's `chan_…` id.
    pub key: Box<str>,
    /// The conversation with its coordinator, once Claude Projects is connected.
    pub coordinator: Option<ThreadId>,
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

/// One of a project's threads.
#[derive(Clone, Debug, PartialEq)]
pub struct ProjectThread {
    pub title: String,
    pub state: ThreadState,
    /// How long ago it last did something ("4m").
    pub age: String,
    pub brand: Brand,
    pub thread: ThreadId,
    pub unread: bool,
}

/// The groups a project's threads show in, in this order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ThreadState {
    WaitingOnYou,
    Working,
    Idle,
}

impl ThreadState {
    pub const ALL: [ThreadState; 3] = [ThreadState::WaitingOnYou, ThreadState::Working, ThreadState::Idle];

    pub fn label(self) -> &'static str {
        match self {
            ThreadState::WaitingOnYou => "Waiting on you",
            ThreadState::Working => "Working",
            ThreadState::Idle => "Idle",
        }
    }
}

impl Agent {
    pub fn id(&self) -> ItemId {
        match &self.kind {
            AgentKind::Session(thread) => ItemId::Thread(thread.clone()),
            AgentKind::Project(p) => ItemId::Project(p.key.clone()),
        }
    }

    /// The conversation writing to it goes to, if there is one.
    pub fn thread(&self) -> Option<&ThreadId> {
        match &self.kind {
            AgentKind::Session(thread) => Some(thread),
            AgentKind::Project(p) => p.coordinator.as_ref(),
        }
    }

    pub fn unread(&self) -> bool {
        self.stands.iter().any(|s| s.unread)
    }

    /// How many sessions it has working: one for a busy session, each working thread of a
    /// project.
    pub fn working(&self) -> usize {
        match &self.kind {
            AgentKind::Session(_) => usize::from(self.busy),
            AgentKind::Project(p) => p.count(ThreadState::Working),
        }
    }
}

/// An account that needs you to sign in again.
#[derive(Clone, Debug)]
pub struct Alert {
    pub brand: Brand,
    pub name: String,
    pub why: String,
    /// How to sign it in again, when Shhh knows.
    pub spec: Option<&'static ConnectorSpec>,
}

/// One row of the feed, and what it stands for: an index into [`Notch::alerts`],
/// [`Notch::inbox`] or [`Notch::agents`], or Shhh's own conversation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Entry {
    Alert(usize),
    Message(usize),
    Agent(usize),
    Shhh,
}

impl Notch {
    /// The feed: one timeline of everything, newest first. Accounts that need signing in
    /// again lead it, since they are true now; Shhh's conversation has a row once it has
    /// anything in it.
    pub fn timeline(&self) -> Vec<Entry> {
        let mut dated: Vec<(u64, Entry)> = Vec::with_capacity(self.inbox.len() + self.agents.len() + 1);
        dated.extend(self.inbox.iter().enumerate().map(|(i, r)| (r.at, Entry::Message(i))));
        dated.extend(self.agents.iter().enumerate().map(|(i, a)| (a.at, Entry::Agent(i))));
        if !self.chat.is_empty() || self.sign_in != SignIn::Idle {
            dated.push((self.chat_at, Entry::Shhh));
        }
        // Stable, so rows with the same time keep the order their source gave them.
        dated.sort_by_key(|(at, _)| std::cmp::Reverse(*at));
        (0..self.alerts.len()).map(Entry::Alert).chain(dated.into_iter().map(|(_, e)| e)).collect()
    }

    /// Which item `entry` is.
    pub(super) fn id_of(&self, entry: Entry) -> Option<ItemId> {
        Some(match entry {
            Entry::Alert(i) => ItemId::Alert(self.alerts.get(i)?.name.as_str().into()),
            Entry::Message(i) => ItemId::Thread(self.inbox.get(i)?.thread.clone()),
            Entry::Agent(i) => self.agents.get(i)?.id(),
            Entry::Shhh => ItemId::Shhh,
        })
    }

    /// Where `id` is now, if the feed still holds it.
    pub(super) fn entry_of(&self, id: &ItemId) -> Option<Entry> {
        match id {
            ItemId::Alert(name) => self.alerts.iter().position(|a| *a.name == **name).map(Entry::Alert),
            ItemId::Thread(t) => {
                let message = self.inbox.iter().position(|r| r.thread == *t).map(Entry::Message);
                message.or_else(|| self.agent_of(id).map(Entry::Agent))
            }
            ItemId::Project(_) => self.agent_of(id).map(Entry::Agent),
            ItemId::Shhh => Some(Entry::Shhh),
        }
    }

    fn agent_of(&self, id: &ItemId) -> Option<usize> {
        self.agents.iter().position(|a| match (&a.kind, id) {
            (AgentKind::Session(thread), ItemId::Thread(t)) => thread == t,
            (AgentKind::Project(p), ItemId::Project(key)) => p.key == *key,
            _ => false,
        })
    }

    /// The Claude Project `key`, while the feed holds it.
    pub(super) fn project(&self, key: &str) -> Option<&Project> {
        self.agents.iter().find_map(|a| match &a.kind {
            AgentKind::Project(p) if *p.key == *key => Some(p.as_ref()),
            _ => None,
        })
    }
}
