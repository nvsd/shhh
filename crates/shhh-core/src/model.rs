//! The backend's data model: accounts, participants, message parts and states.
//!
//! Ids are plain strings of the form `{account}/{remote}`, where `account` is
//! `{channel key}:{who}` (for example `email:ada@gmail.com`) and `remote` is the network's own id.
//! They are stable across restarts and unique across accounts without a lookup.

use serde::{Deserialize, Serialize};

use crate::Channel;

/// One signed-in identity on one channel, `{channel key}:{who}`. Two Gmail addresses are two
/// accounts.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct AccountId(pub String);

impl AccountId {
    pub fn new(channel: Channel, who: &str) -> Self {
        AccountId(format!("{}:{}", channel.key(), who.trim().to_lowercase()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// The channel half of the id.
    pub fn channel(&self) -> Option<Channel> {
        self.0.split_once(':').and_then(|(k, _)| Channel::from_key(k))
    }

    /// The part after the channel key: an address, a user id, a provider name.
    pub fn who(&self) -> &str {
        self.0.split_once(':').map_or(&self.0, |(_, w)| w)
    }
}

impl std::fmt::Display for AccountId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

/// Splits `{account}/{remote}` at the first `/` after the account's `:`. Account ids never hold
/// a `/` (they are built from a channel key and an address or numeric id), remote ids may.
pub(crate) fn split_scoped(id: &str) -> Option<(&str, &str)> {
    let colon = id.find(':')?;
    let slash = colon + id[colon..].find('/')?;
    Some((&id[..slash], &id[slash + 1..]))
}

/// Stable id of a message, `{account}/{remote}`.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct MessageId(pub String);

impl MessageId {
    pub fn scoped(account: &AccountId, remote: &str) -> Self {
        MessageId(format!("{}/{remote}", account.0))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn split(&self) -> Option<(AccountId, &str)> {
        split_scoped(&self.0).map(|(a, r)| (AccountId(a.to_owned()), r))
    }
}

/// How an account is doing, shown in one line when it needs attention.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", content = "detail", rename_all = "snake_case")]
pub enum AccountState {
    Connecting,
    Live,
    /// Signed out or the session expired: the sign-in sheet is one click away.
    NeedsSignIn(String),
    /// Connected but something is off ("phone offline"), or retrying after an error.
    Degraded(String),
    /// Not running (app starting, or the user paused it).
    Offline,
}

impl AccountState {
    pub fn key(&self) -> &'static str {
        match self {
            AccountState::Connecting => "connecting",
            AccountState::Live => "live",
            AccountState::NeedsSignIn(_) => "needs_sign_in",
            AccountState::Degraded(_) => "degraded",
            AccountState::Offline => "offline",
        }
    }

    pub fn detail(&self) -> Option<&str> {
        match self {
            AccountState::NeedsSignIn(d) | AccountState::Degraded(d) => Some(d),
            _ => None,
        }
    }

    pub fn from_parts(key: &str, detail: Option<String>) -> Self {
        let d = detail.unwrap_or_default();
        match key {
            "connecting" => AccountState::Connecting,
            "live" => AccountState::Live,
            "needs_sign_in" => AccountState::NeedsSignIn(d),
            "degraded" => AccountState::Degraded(d),
            _ => AccountState::Offline,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Account {
    pub id: AccountId,
    pub channel: Channel,
    /// "work", "personal", or the address itself.
    pub label: String,
    /// Address, phone number or username shown under the label.
    pub handle: String,
    pub state: AccountState,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ThreadKind {
    #[default]
    Direct,
    Group,
    EmailThread,
    AiChat,
    /// A Discord server channel.
    Channel,
}

impl ThreadKind {
    pub fn key(self) -> &'static str {
        match self {
            ThreadKind::Direct => "direct",
            ThreadKind::Group => "group",
            ThreadKind::EmailThread => "email",
            ThreadKind::AiChat => "ai",
            ThreadKind::Channel => "channel",
        }
    }

    pub fn from_key(key: &str) -> Self {
        match key {
            "group" => ThreadKind::Group,
            "email" => ThreadKind::EmailThread,
            "ai" => ThreadKind::AiChat,
            "channel" => ThreadKind::Channel,
            _ => ThreadKind::Direct,
        }
    }
}

/// Someone in a thread, as the network knows them.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Participant {
    /// The network's id for them (participant id, user snowflake, email address).
    pub remote_id: String,
    pub name: String,
    /// Phone number, email address or username, when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub handle: Option<String>,
    #[serde(default)]
    pub is_me: bool,
}

/// One piece of a message body.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Part {
    Text { text: String },
    /// Sanitised HTML (email). Always paired with a `Text` rendering for search and previews.
    Html { html: String },
    Attachment {
        /// The network's id or URL to fetch it lazily.
        remote: String,
        name: String,
        mime: String,
        #[serde(default)]
        size: u64,
        /// Set once the bytes are in `blobs/<sha256>`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        sha256: Option<String>,
    },
    /// A link preview or bot card (Discord embeds).
    Embed {
        #[serde(default, skip_serializing_if = "String::is_empty")]
        url: String,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        title: String,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        description: String,
        /// The site or author line above the title.
        #[serde(default, skip_serializing_if = "String::is_empty")]
        site: String,
        /// The card's accent, 0xRRGGBB.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        color: Option<u32>,
        /// (name, value) pairs of a bot card.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        fields: Vec<(String, String)>,
        /// Carries a picture or video.
        #[serde(default)]
        image: bool,
    },
}

impl Part {
    pub fn text(s: impl Into<String>) -> Self {
        Part::Text { text: s.into() }
    }
}

/// Starts the body of a coding agent's tool call ("Ran cargo build"; see `shhh_ai::agents`).
/// Such messages never count as unread, never become the row's preview, and aren't indexed.
pub const TOOL_MARK: char = '\u{2063}';

/// Whether a message body is a coding agent's tool call.
pub fn is_tool_call(text: &str) -> bool {
    text.starts_with(TOOL_MARK)
}

/// Plain text of a body, for previews, search and AI context.
pub fn plain_text(parts: &[Part]) -> String {
    let mut out = String::new();
    for p in parts {
        let piece = match p {
            Part::Text { text } => text.as_str(),
            Part::Attachment { name, .. } => name.as_str(),
            Part::Html { .. } => continue,
            // A card speaks for a message only when it has no words of its own.
            Part::Embed { title, description, .. } if !parts.iter().any(|p| matches!(p, Part::Text { .. })) => {
                if title.is_empty() { description.as_str() } else { title.as_str() }
            }
            Part::Embed { .. } => continue,
        };
        if !out.is_empty() && !piece.is_empty() {
            out.push('\n');
        }
        out.push_str(piece);
    }
    out
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", content = "detail", rename_all = "snake_case")]
pub enum MessageStatus {
    /// Written locally, waiting in the outbox.
    Pending,
    #[default]
    Sent,
    Delivered,
    Read,
    Failed(String),
}

impl MessageStatus {
    pub fn key(&self) -> &'static str {
        match self {
            MessageStatus::Pending => "pending",
            MessageStatus::Sent => "sent",
            MessageStatus::Delivered => "delivered",
            MessageStatus::Read => "read",
            MessageStatus::Failed(_) => "failed",
        }
    }

    pub fn from_parts(key: &str, detail: Option<String>) -> Self {
        match key {
            "pending" => MessageStatus::Pending,
            "delivered" => MessageStatus::Delivered,
            "read" => MessageStatus::Read,
            "failed" => MessageStatus::Failed(detail.unwrap_or_default()),
            _ => MessageStatus::Sent,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Reaction {
    pub emoji: String,
    /// Participant remote ids.
    pub by: Vec<String>,
}

/// One turn of a conversation handed to an AI provider.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HistoryTurn {
    pub from_me: bool,
    pub author: String,
    pub text: String,
    pub sent_at: u64,
}

/// A fresh id for something written locally (an outbox row, a pending message). Shaped like a
/// Discord snowflake (milliseconds since 2015 shifted left 22 bits, plus a counter) so Discord
/// can echo it back as the message nonce, and so ids sort by time everywhere.
pub fn local_id() -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static SEQ: AtomicU64 = AtomicU64::new(0);
    const DISCORD_EPOCH_MS: u64 = 1_420_070_400_000;
    let ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64);
    let seq = SEQ.fetch_add(1, Ordering::Relaxed) & 0x3F_FFFF;
    (((ms.saturating_sub(DISCORD_EPOCH_MS)) << 22) | seq).to_string()
}

/// Remote ids of threads started here that the network doesn't know yet (a new email or text)
/// begin with this. The first send creates the real thread; until then the outbox hands the
/// connector [`Outgoing::recipients`](crate::Outgoing::recipients) to address it.
pub const NEW_THREAD: &str = "new:";

/// A fresh remote id for a thread that starts here.
pub fn new_thread_id() -> String {
    format!("{NEW_THREAD}{}", local_id())
}

/// Whether `remote` is a thread that starts here and hasn't reached the network yet.
pub fn is_new_thread(remote: &str) -> bool {
    remote.starts_with(NEW_THREAD)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ThreadId;

    #[test]
    fn scoped_ids_round_trip() {
        let a = AccountId::new(Channel::Email, "Ada@Gmail.com");
        assert_eq!(a.as_str(), "email:ada@gmail.com");
        assert_eq!(a.channel(), Some(Channel::Email));
        let t = ThreadId::scoped(&a, "thr/123");
        let (acc, remote) = t.split().unwrap();
        assert_eq!(acc, a);
        assert_eq!(remote, "thr/123");
    }

    #[test]
    fn local_ids_are_increasing_numbers() {
        let a: u64 = local_id().parse().unwrap();
        let b: u64 = local_id().parse().unwrap();
        assert!(b > a);
    }
}
