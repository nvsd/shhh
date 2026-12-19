//! The trait every network implements.

use std::sync::Arc;

use async_trait::async_trait;
use tokio::sync::mpsc;

use crate::Channel;
use crate::event::{Envelope, Event, MessageUpsert};
use crate::model::{AccountId, HistoryTurn};

/// Where a connector sends its events. Cheap to clone; bounded, so a flood of events waits for
/// the writer instead of growing memory.
#[derive(Clone, Debug)]
pub struct EventSink {
    account: AccountId,
    tx: mpsc::Sender<Envelope>,
}

impl EventSink {
    pub fn new(account: AccountId, tx: mpsc::Sender<Envelope>) -> Self {
        EventSink { account, tx }
    }

    /// A sink whose events go nowhere but a receiver you keep, for tests and tools.
    pub fn channel(account: AccountId, capacity: usize) -> (Self, mpsc::Receiver<Envelope>) {
        let (tx, rx) = mpsc::channel(capacity);
        (EventSink { account, tx }, rx)
    }

    pub fn account(&self) -> &AccountId {
        &self.account
    }

    /// Sends one event. Fails only when the engine has shut down.
    pub async fn emit(&self, event: Event) -> Result<(), ConnectorError> {
        self.tx
            .send(Envelope {
                account: self.account.clone(),
                event,
            })
            .await
            .map_err(|_| ConnectorError::Stopped)
    }
}

/// What a connector is built from.
#[derive(Clone, Debug)]
pub struct ConnectorInit {
    pub account: AccountId,
    /// The secret saved at sign-in (or the latest [`Event::Secret`]).
    pub secret: Vec<u8>,
    pub sink: EventSink,
}

/// A local file attached to an outgoing message.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct OutgoingAttachment {
    pub name: String,
    pub mime: String,
    pub path: String,
}

/// A message to send.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Outgoing {
    /// The outbox id, also used as nonce / Message-ID so the echo can be matched.
    pub local_id: String,
    /// Remote thread id.
    pub thread: String,
    pub body: String,
    /// Remote id of the message being replied to.
    pub reply_to: Option<String>,
    /// Recent turns of the thread, oldest first, filled for connectors that ask for it
    /// ([`Connector::wants_history`]), such as AI chats.
    pub history: Vec<HistoryTurn>,
    /// Thread title (email subject, AI conversation title).
    pub thread_title: String,
    /// Remote ids of the thread's other participants (email recipients).
    pub recipients: Vec<String>,
    /// Local files to upload/send with this message.
    pub attachments: Vec<OutgoingAttachment>,
}

/// The network accepted a send.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SendReceipt {
    /// The network's id for the sent message, when it says so right away.
    pub remote_id: Option<String>,
    /// Unix seconds.
    pub sent_at: u64,
    /// The network's id for the thread the message went into, when the send started it (a
    /// first email to someone, a first text to a number). The engine moves the local thread
    /// there.
    pub thread: Option<String>,
}

/// Something done to a thread or one of its messages on the network, other than sending or
/// reading it. Each network does what it can and answers [`ConnectorError::Unsupported`] for
/// the rest.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Action {
    /// Adds the person's reaction to a message (by remote id).
    React { message: String, emoji: String },
    /// Takes the person's reaction off a message.
    Unreact { message: String, emoji: String },
    /// Rewrites one of the person's own messages.
    Edit { message: String, text: String },
    /// Deletes one of the person's own messages, for everyone where the network allows it.
    Delete { message: String },
    /// Marks the whole thread unread.
    MarkUnread,
    /// Archives (true) or brings back (false) the thread.
    Archive(bool),
    Mute(bool),
    Star(bool),
    /// Moves the thread to the trash (true) or out of it (false).
    Trash(bool),
    /// Reports the thread as spam (true) or not spam (false).
    Spam(bool),
    /// Adds and removes labels (by name) on the thread.
    Labels { add: Vec<String>, remove: Vec<String> },
}

/// A page of older messages.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Backfill {
    pub messages: Vec<MessageUpsert>,
    /// More remain before the oldest one returned.
    pub more: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ConnectorError {
    /// The session is gone; the account needs signing in again. Not retried.
    #[error("needs sign-in: {0}")]
    NeedsSignIn(String),
    /// Worth retrying after a pause (network down, server busy).
    #[error("{0}")]
    Transient(String),
    /// Won't work however often it is retried (a malformed request, an unsupported action).
    #[error("{0}")]
    Fatal(String),
    #[error("not supported on this network")]
    Unsupported,
    /// The engine is shutting down.
    #[error("stopped")]
    Stopped,
}

impl ConnectorError {
    pub fn transient(e: impl std::fmt::Display) -> Self {
        ConnectorError::Transient(e.to_string())
    }

    /// A request that never got an answer (no network, DNS, TLS, reset, timeout). HTTP
    /// clients wrap the reason several layers deep behind "error sending request for url
    /// (...)", so this says the innermost reason instead.
    #[inline]
    pub fn network(e: impl std::error::Error + 'static) -> Self {
        Self::network_inner(&e)
    }

    #[cold]
    #[inline(never)]
    fn network_inner(e: &(dyn std::error::Error + 'static)) -> Self {
        let mut root = e;
        while let Some(next) = root.source() {
            root = next;
        }
        ConnectorError::Transient(format!("Network error: {root}"))
    }

    pub fn fatal(e: impl std::fmt::Display) -> Self {
        ConnectorError::Fatal(e.to_string())
    }
}

/// One account's live connection to its network.
///
/// The engine builds one per account from a [`ConnectorInit`], calls [`run`](Self::run) on its
/// own task for as long as the app is open, and calls the other methods from the outbox and the
/// UI while `run` is going. A connector never touches the store: everything it learns goes out
/// through its [`EventSink`].
#[async_trait]
pub trait Connector: Send + Sync {
    fn channel(&self) -> Channel;

    /// Connects, catches up from `cursor`, then streams until cancelled or failing. Returns
    /// `Ok` only when the network closed the session cleanly; the supervisor restarts it.
    async fn run(self: Arc<Self>, cursor: Option<String>) -> Result<(), ConnectorError>;

    async fn send(&self, out: Outgoing) -> Result<SendReceipt, ConnectorError>;

    async fn mark_read(&self, _thread: &str, _up_to: &str) -> Result<(), ConnectorError> {
        Ok(())
    }

    /// Older messages before the message `before` (remote id), newest first or in any order.
    async fn backfill(
        &self,
        _thread: &str,
        _before: Option<&str>,
        _limit: u32,
    ) -> Result<Backfill, ConnectorError> {
        Ok(Backfill::default())
    }

    /// The bytes of an attachment, by its `Part::Attachment::remote`.
    async fn fetch(&self, _remote: &str) -> Result<Vec<u8>, ConnectorError> {
        Err(ConnectorError::Unsupported)
    }

    /// Does `action` to the remote thread `thread` on the network.
    async fn act(&self, _thread: &str, _action: &Action) -> Result<(), ConnectorError> {
        Err(ConnectorError::Unsupported)
    }

    /// Whether [`Outgoing::history`] should be filled (AI chats need the conversation so far).
    fn wants_history(&self) -> bool {
        false
    }

    /// Sends are retried automatically after a transient failure. Discord says no.
    fn retries_sends(&self) -> bool {
        true
    }

    /// Signs out on the network side, when it has such a thing. Best effort.
    async fn sign_out(&self) -> Result<(), ConnectorError> {
        Ok(())
    }
}
