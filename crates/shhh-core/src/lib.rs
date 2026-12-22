//! The channel-agnostic core of Shhh.
//!
//! Every way of communicating (SMS through Google Messages, Google Fi, Discord, email, AI
//! assistants, …) is a [`Channel`]. A [`Source`] knows how to pull [`Thread`]s from one channel
//! and send replies back to it. The [`Inbox`] merges every source into one list sorted by
//! recent activity, which is what the UI renders.
//!
//! The backend speaks a richer model (see [`model`], [`event`], [`connector`] and [`login`]):
//! every signed-in identity is an [`Account`], each runs a long-lived [`Connector`] that pushes
//! [`Event`]s into the local store, and each is added through a [`Login`] state machine the UI
//! renders as one sheet. The older [`Source`] / [`Inbox`] pair stays for the current UI until it
//! reads from the store.
//!
//! Nothing here depends on the UI framework, so connectors can be built and tested on their own.

#![forbid(unsafe_code)]

pub mod connector;
pub mod event;
mod inbox;
pub mod login;
pub mod mock;
pub mod model;
mod prepared;
pub mod secrets;
mod time;

pub use prepared::{Choice, Prepared};
pub use connector::{Action, Backfill, Connector, ConnectorError, ConnectorInit, EventSink, Outgoing, SendReceipt};
pub use event::{Envelope, Event, MessageUpsert, Place, PlaceKind, ThreadUpsert};
pub use inbox::{Filter, Inbox};
pub use login::{Login, LoginInput, LoginStep, NewAccount};
pub use model::{
    Account, AccountId, AccountState, HistoryTurn, MessageId, MessageStatus, Part, Participant,
    Reaction, ThreadKind, local_id, NEW_THREAD, new_thread_id, is_new_thread,
};
pub use secrets::{MemorySecrets, SecretStore};
pub use time::{now_unix, relative_label};

/// A communication surface. Add a variant here (and a [`Connector`]) to bring a new one in.
#[derive(
    Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, serde::Serialize, serde::Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum Channel {
    /// SMS / RCS through Google Messages.
    GoogleMessages,
    /// Calls, voicemail and texts on a Google Fi number.
    GoogleFi,
    Discord,
    Email,
    /// Conversations with AI assistants.
    Ai,
    /// Anything else (Slack, Signal, iMessage, …) until it gets its own variant.
    Other,
}

impl Channel {
    pub const ALL: [Channel; 6] = [
        Channel::GoogleMessages,
        Channel::GoogleFi,
        Channel::Discord,
        Channel::Email,
        Channel::Ai,
        Channel::Other,
    ];

    /// Stable lowercase key used in account ids, the database and the keychain service name.
    pub fn key(self) -> &'static str {
        match self {
            Channel::GoogleMessages => "gmessages",
            Channel::GoogleFi => "fi",
            Channel::Discord => "discord",
            Channel::Email => "email",
            Channel::Ai => "ai",
            Channel::Other => "other",
        }
    }

    pub fn from_key(key: &str) -> Option<Channel> {
        Channel::ALL.into_iter().find(|c| c.key() == key)
    }

    /// Full name, for headers and accessibility labels.
    pub fn name(self) -> &'static str {
        match self {
            Channel::GoogleMessages => "Google Messages",
            Channel::GoogleFi => "Google Fi",
            Channel::Discord => "Discord",
            Channel::Email => "Email",
            Channel::Ai => "AI",
            Channel::Other => "Other",
        }
    }

    /// Short name, for filter chips.
    pub fn short_name(self) -> &'static str {
        match self {
            Channel::GoogleMessages => "Messages",
            Channel::GoogleFi => "Fi",
            Channel::Discord => "Discord",
            Channel::Email => "Email",
            Channel::Ai => "AI",
            Channel::Other => "Other",
        }
    }

    /// One or two letters drawn in the channel badge.
    pub fn glyph(self) -> &'static str {
        match self {
            Channel::GoogleMessages => "M",
            Channel::GoogleFi => "Fi",
            Channel::Discord => "D",
            Channel::Email => "@",
            Channel::Ai => "AI",
            Channel::Other => "•",
        }
    }

    /// Brand-ish colour as `0xRRGGBB`.
    pub fn color(self) -> u32 {
        match self {
            Channel::GoogleMessages => 0x1A73E8,
            Channel::GoogleFi => 0x00A37A,
            Channel::Discord => 0x5865F2,
            Channel::Email => 0xEA4335,
            Channel::Ai => 0xD97757,
            Channel::Other => 0x8A8F98,
        }
    }

    /// What the composer says it will send as.
    pub fn reply_hint(self) -> &'static str {
        match self {
            Channel::GoogleMessages => "Text message",
            Channel::GoogleFi => "Text via Google Fi",
            Channel::Discord => "Message on Discord",
            Channel::Email => "Reply by email",
            Channel::Ai => "Ask anything",
            Channel::Other => "Reply",
        }
    }
}

/// Stable id of a thread, unique across every account: `{account}/{remote}`.
#[derive(
    Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, serde::Serialize, serde::Deserialize,
)]
pub struct ThreadId(pub String);

impl ThreadId {
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// The id of `remote` within `account`.
    pub fn scoped(account: &model::AccountId, remote: &str) -> Self {
        ThreadId(format!("{}/{remote}", account.0))
    }

    /// Splits into the account id and the network's own id.
    pub fn split(&self) -> Option<(model::AccountId, &str)> {
        model::split_scoped(&self.0).map(|(a, r)| (model::AccountId(a.to_owned()), r))
    }
}

impl std::fmt::Display for ThreadId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Message {
    pub id: String,
    /// Display name of the sender; ignored when `from_me` is true.
    pub author: String,
    pub from_me: bool,
    pub body: String,
    /// Unix seconds.
    pub sent_at: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Thread {
    pub id: ThreadId,
    pub channel: Channel,
    /// Contact name, group name, email subject, or AI conversation title.
    pub title: String,
    /// Phone number, handle, server/#channel, or address shown under the title.
    pub subtitle: String,
    pub messages: Vec<Message>,
    pub unread: u32,
    pub pinned: bool,
}

impl Thread {
    pub fn last(&self) -> Option<&Message> {
        self.messages.last()
    }

    /// When the thread last saw activity, for sorting.
    pub fn last_activity(&self) -> u64 {
        self.last().map_or(0, |m| m.sent_at)
    }

    /// One-line preview for the sidebar.
    pub fn preview(&self) -> String {
        match self.last() {
            None => String::new(),
            Some(m) => {
                let body = m.body.split_whitespace().collect::<Vec<_>>().join(" ");
                if m.from_me {
                    format!("You: {body}")
                } else {
                    body
                }
            }
        }
    }

    /// Initials for the avatar.
    pub fn initials(&self) -> String {
        let mut out: String = self
            .title
            .split_whitespace()
            .filter_map(|w| w.chars().find(|c| c.is_alphanumeric()))
            .take(2)
            .flat_map(char::to_uppercase)
            .collect();
        if out.is_empty() {
            out.push('?');
        }
        out
    }
}

#[derive(Debug)]
pub enum SourceError {
    NotConnected,
    Other(String),
}

impl std::fmt::Display for SourceError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SourceError::NotConnected => f.write_str("not connected"),
            SourceError::Other(e) => f.write_str(e),
        }
    }
}

impl std::error::Error for SourceError {}

/// A connector to one communication surface. Real connectors (Google Messages, Gmail, Discord,
/// an AI provider, …) implement this; [`mock::MockSource`] stands in until they exist.
pub trait Source: Send {
    fn channel(&self) -> Channel;
    /// Every thread this source knows about, newest messages last within each thread.
    fn threads(&mut self) -> Result<Vec<Thread>, SourceError>;
    /// Sends `body` into `thread` and returns the message as it should appear.
    fn send(&mut self, thread: &ThreadId, body: &str, now: u64) -> Result<Message, SourceError>;
}
