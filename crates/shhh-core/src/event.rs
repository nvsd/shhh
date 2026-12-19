//! What connectors push into the store. Events carry the network's own ids; the sync engine
//! scopes them to the account that emitted them, so connectors never build `{account}/…` ids.

use serde::{Deserialize, Serialize};

use crate::model::{AccountId, AccountState, MessageStatus, Part, Participant, Reaction, ThreadKind};

/// A thread as the network describes it. `None` fields leave what the store has.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ThreadUpsert {
    pub remote_id: String,
    pub kind: ThreadKind,
    pub title: Option<String>,
    /// Handle, server/#channel, or address shown under the title.
    pub subtitle: Option<String>,
    /// Replaces the participant list when non-empty.
    pub participants: Vec<Participant>,
    /// The network's own unread count, when it keeps one.
    pub unread: Option<u32>,
    pub pinned: Option<bool>,
    pub muted: Option<bool>,
    /// Unix seconds of the latest activity the network reports.
    pub last_activity: Option<u64>,
    /// Which surface to label the thread with when it differs from the account's channel
    /// (Google Fi texts arrive through the Google Messages account).
    pub channel_hint: Option<crate::Channel>,
    /// The project the thread belongs to, by the network's own id (a Claude Project's `chan_…`):
    /// threads of one project show together, under it.
    pub project: Option<String>,
}

/// A message, new or edited. Upserts by `remote_id`, or by `local_id` when the network echoes
/// back a message this app sent (Discord nonce, our own Message-ID).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MessageUpsert {
    pub remote_id: String,
    pub thread: String,
    /// Participant remote id of the sender; ignored when `from_me`.
    pub sender: Option<String>,
    pub sender_name: String,
    pub from_me: bool,
    /// Unix seconds.
    pub sent_at: u64,
    pub parts: Vec<Part>,
    pub status: MessageStatus,
    pub edited_at: Option<u64>,
    /// Remote id of the message this one replies to.
    pub reply_to: Option<String>,
    /// Replaces the reaction list when `Some`.
    pub reactions: Option<Vec<Reaction>>,
    /// Written (or drafted) by an AI; the UI shows it in amber.
    pub ai: bool,
    /// The outbox id this message answers, when the network echoes our own send.
    pub local_id: Option<String>,
    /// History loaded on request (backfill): never counts as unread.
    pub historical: bool,
}

/// One change pushed by a connector.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Event {
    Account {
        state: AccountState,
    },
    /// The account's display details changed (a refreshed profile name).
    Profile {
        label: Option<String>,
        handle: Option<String>,
    },
    Thread(ThreadUpsert),
    /// The thread disappeared on the network (deleted, left).
    ThreadGone {
        thread: String,
    },
    Message(MessageUpsert),
    MessageGone {
        thread: String,
        message: String,
    },
    /// Read up to and including `up_to` (or the whole thread when `None`).
    Read {
        thread: String,
        up_to: Option<String>,
        by_me: bool,
    },
    Typing {
        thread: String,
        who: String,
    },
    /// Where to resume after a restart. Opaque to everything but the connector.
    Cursor {
        cursor: String,
    },
    /// A refreshed token or session blob for the keychain.
    Secret {
        secret: Vec<u8>,
    },
    /// Every place on the account you can go to that isn't a conversation yet (Discord servers
    /// and their channels). Replaces what the store had for the account.
    Places {
        places: Vec<Place>,
    },
}

/// What a [`Place`] is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlaceKind {
    /// A Discord server: holds channels.
    #[default]
    Server,
    /// A channel you write in.
    Text,
    /// A channel you join to talk.
    Voice,
}

impl PlaceKind {
    pub fn as_str(self) -> &'static str {
        match self {
            PlaceKind::Server => "server",
            PlaceKind::Text => "text",
            PlaceKind::Voice => "voice",
        }
    }

    pub fn parse(s: &str) -> PlaceKind {
        match s {
            "text" => PlaceKind::Text,
            "voice" => PlaceKind::Voice,
            _ => PlaceKind::Server,
        }
    }
}

/// A server or channel, by the network's ids.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Place {
    pub remote_id: String,
    /// The server a channel is in; `None` for a server.
    pub parent: Option<String>,
    pub kind: PlaceKind,
    pub name: String,
    /// Order within its server, as the network lists it.
    pub position: i64,
}

/// An event with the account it belongs to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Envelope {
    pub account: AccountId,
    pub event: Event,
}
