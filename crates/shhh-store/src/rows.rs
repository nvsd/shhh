//! The rows the store hands out: thread list entries, messages, search hits, outbox items, and
//! the change set one apply produces.

use std::collections::BTreeSet;

use shhh_core::model::{AccountId, MessageId, MessageStatus, Part, Reaction, ThreadKind};
use shhh_core::{Channel, ThreadId};

/// One row for search hydration: seq, id, thread, account, channel, sender name, from me,
/// sent at, body text.
pub type IndexableMessage = (u32, MessageId, ThreadId, AccountId, Channel, String, bool, u64, String);

/// A unified person: id, name, linked (channel, handle) pairs, and active (key, value, at) facts.
pub type PersonSummary = (i64, String, Vec<(String, String)>, Vec<(String, String, u64)>);

/// A participant row for identity stitching: thread, remote id, name, handle, channel, person.
pub(crate) type ParticipantRow = (String, String, String, Option<String>, String, Option<i64>);

/// What one [`Store::apply`] changed, so the UI re-reads only those rows.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Changes {
    pub threads: BTreeSet<ThreadId>,
    pub accounts: BTreeSet<AccountId>,
    /// Threads removed outright.
    pub gone: BTreeSet<ThreadId>,
    /// Typing indicators, which are not stored.
    pub typing: Vec<(ThreadId, String)>,
    /// Secrets to write to the keychain. Never stored here.
    pub secrets: Vec<(AccountId, Vec<u8>)>,
    /// Incoming messages that are new and unread, for notifications.
    pub fresh: Vec<MessageId>,
    /// Threads started here that now live under the network's id: (old, new).
    pub moved: Vec<(ThreadId, ThreadId)>,
}

impl Changes {
    pub fn is_empty(&self) -> bool {
        self.threads.is_empty()
            && self.accounts.is_empty()
            && self.gone.is_empty()
            && self.typing.is_empty()
            && self.secrets.is_empty()
            && self.moved.is_empty()
    }

    pub fn merge(&mut self, other: Changes) {
        self.threads.extend(other.threads);
        self.accounts.extend(other.accounts);
        self.gone.extend(other.gone);
        self.typing.extend(other.typing);
        self.secrets.extend(other.secrets);
        self.fresh.extend(other.fresh);
        self.moved.extend(other.moved);
    }
}

/// A row of the thread list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ThreadSummary {
    pub id: ThreadId,
    pub account: AccountId,
    pub remote_id: String,
    pub channel: Channel,
    pub kind: ThreadKind,
    pub title: String,
    pub subtitle: String,
    pub unread: u32,
    pub pinned: bool,
    pub muted: bool,
    pub last_activity: u64,
    pub preview: String,
    pub preview_from_me: bool,
    /// Where it stands with the person: untouched, kept in the Inbox, or archived.
    pub triage: Triage,
    /// The unsent text in its composer, if any.
    pub draft: Option<String>,
    /// Whether one of my messages in it failed to send.
    pub failed: bool,
    /// Who wrote the newest message that isn't mine ("" when none).
    pub sender: String,
    /// The project it belongs to, by the network's id ([`shhh_core::event::ThreadUpsert::project`]).
    pub project: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoredMessage {
    pub id: MessageId,
    pub thread: ThreadId,
    pub remote_id: String,
    pub local_id: Option<String>,
    pub sender: Option<String>,
    pub sender_name: String,
    pub from_me: bool,
    pub sent_at: u64,
    pub text: String,
    pub parts: Vec<Part>,
    pub status: MessageStatus,
    pub edited_at: Option<u64>,
    pub reply_to: Option<String>,
    pub reactions: Vec<Reaction>,
    pub ai: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SearchHit {
    pub message: MessageId,
    pub thread: ThreadId,
    pub thread_title: String,
    pub channel: Channel,
    pub sender_name: String,
    pub from_me: bool,
    pub sent_at: u64,
    /// Matched text with the hit wrapped in `[` `]`.
    pub snippet: String,
}

/// An outbox row ready to hand to its connector.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OutboxItem {
    pub local_id: String,
    pub account: AccountId,
    pub thread: ThreadId,
    pub remote_thread: String,
    pub body: String,
    pub reply_to: Option<String>,
    pub attempts: u32,
    pub attachments: Vec<shhh_core::connector::OutgoingAttachment>,
}

/// Where a thread stands with the person, kept in `threads.archived` (0, 1, 2).
///
/// Touching a thread in Shhh (opening it, replying, a draft, a reaction) keeps it in the Inbox
/// until the person archives it. A new message brings an archived thread back as untouched.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Triage {
    /// Never acted on here: in the Inbox only while it has something unread.
    #[default]
    Untouched,
    /// Archived: out of the Inbox until a new message brings it back (unless muted).
    Archived,
    /// Acted on here: in the Inbox until archived.
    Kept,
}

impl Triage {
    pub(crate) fn from_column(v: i64) -> Self {
        match v {
            1 => Triage::Archived,
            2 => Triage::Kept,
            _ => Triage::Untouched,
        }
    }

    pub(crate) fn column(self) -> i64 {
        match self {
            Triage::Untouched => 0,
            Triage::Archived => 1,
            Triage::Kept => 2,
        }
    }

    pub fn archived(self) -> bool {
        self == Triage::Archived
    }
}

/// Which threads the list shows.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct InboxQuery {
    pub unread_only: bool,
    /// `Some(false)`: the Inbox (not archived). `Some(true)`: only archived. `None`: both.
    pub archived: Option<bool>,
    pub channel: Option<Channel>,
    pub account: Option<AccountId>,
    /// Free text matched against titles, subtitles, participants and message text.
    pub text: String,
    pub limit: u32,
    /// Skip this many rows (paging).
    pub offset: u32,
}
