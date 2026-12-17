//! What the window shows, independent of where it comes from: conversations, messages and
//! accounts, filled either from the sample set (headless renders, tests, `--demo`) or from the
//! engine's store (a real run).

use shhh_core::{AccountId, AccountState, Channel, MessageStatus, Part, ThreadId, ThreadKind};
use shhh_store::{StoredMessage, ThreadSummary};

/// One row of the conversation list.
#[derive(Clone, Debug, PartialEq)]
pub struct Convo {
    pub id: ThreadId,
    pub account: AccountId,
    pub channel: Channel,
    pub kind: ThreadKind,
    pub title: String,
    /// Phone number, server and server channel, or email participants.
    pub subtitle: String,
    pub unread: u32,
    pub pinned: bool,
    pub muted: bool,
    pub archived: bool,
    pub last_activity: u64,
    pub preview: String,
    pub preview_from_me: bool,
    /// Who wrote the preview, in a group ("Mom").
    pub preview_who: String,
    /// The email subject, shown before the snippet.
    pub subject: String,
    pub draft: Option<String>,
    pub failed: bool,
    /// Never sent to AI.
    pub private: bool,
}

impl Convo {
    pub fn is_email(&self) -> bool {
        self.channel == Channel::Email
    }

    /// Group texts, Discord server channels and email threads with several people: the
    /// composer names the audience and messages name their sender.
    pub fn is_group(&self) -> bool {
        matches!(self.kind, ThreadKind::Group | ThreadKind::Channel)
    }

    /// Unread and not muted: what the list marks in signal colour.
    pub fn hot(&self) -> bool {
        self.unread > 0 && !self.muted
    }
}

impl From<ThreadSummary> for Convo {
    fn from(s: ThreadSummary) -> Self {
        let (subject, preview) = if s.channel == Channel::Email {
            split_subject(&s.preview)
        } else {
            (String::new(), s.preview.clone())
        };
        Convo {
            id: s.id,
            account: s.account,
            channel: s.channel,
            kind: s.kind,
            title: s.title,
            subtitle: s.subtitle,
            unread: s.unread,
            pinned: s.pinned,
            muted: s.muted,
            archived: s.archived,
            last_activity: s.last_activity,
            preview,
            preview_from_me: s.preview_from_me,
            preview_who: String::new(),
            subject,
            draft: s.draft.filter(|d| !d.trim().is_empty()),
            failed: s.failed,
            private: false,
        }
    }
}

/// Email previews from the store may start with "Subject — ": split it off when present.
fn split_subject(preview: &str) -> (String, String) {
    match preview.split_once(" — ") {
        Some((subject, rest)) if subject.len() < 120 => (subject.to_owned(), rest.to_owned()),
        _ => (String::new(), preview.to_owned()),
    }
}

/// What kind of item a message is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MsgKind {
    Text,
    MissedCall,
    /// A completed call, with its length ("12 min").
    Call(String),
    /// A voicemail: its length ("0:24") and transcript in `text`.
    Voicemail(String),
    /// Content Shhh can't show ("Poll"): a one-line placeholder with "Open in Discord".
    Unsupported(String),
}

/// One message in the open conversation.
#[derive(Clone, Debug, PartialEq)]
pub struct Msg {
    pub id: String,
    /// The outbox id, for Retry and Delete on a failed send.
    pub local_id: Option<String>,
    pub sender: String,
    pub from_me: bool,
    pub sent_at: u64,
    pub text: String,
    pub status: MessageStatus,
    pub edited: bool,
    /// The message this one replies to, as "Name: text".
    pub quote: Option<String>,
    /// (emoji, count, mine)
    pub reactions: Vec<(String, usize, bool)>,
    /// (name, size in bytes, is an image)
    pub files: Vec<(String, u64, bool)>,
    pub ai: bool,
    pub kind: MsgKind,
}

impl Msg {
    pub fn text(id: &str, sender: &str, from_me: bool, sent_at: u64, text: &str) -> Msg {
        Msg {
            id: id.to_owned(),
            local_id: None,
            sender: sender.to_owned(),
            from_me,
            sent_at,
            text: text.to_owned(),
            status: MessageStatus::Sent,
            edited: false,
            quote: None,
            reactions: Vec::new(),
            files: Vec::new(),
            ai: false,
            kind: MsgKind::Text,
        }
    }

    pub fn failed(&self) -> bool {
        matches!(self.status, MessageStatus::Failed(_))
    }

    pub fn from_stored(m: StoredMessage, all: &[StoredMessage]) -> Msg {
        let quote = m.reply_to.as_ref().and_then(|r| {
            all.iter().find(|o| &o.remote_id == r).map(|o| {
                let who = if o.from_me { "You".to_owned() } else { o.sender_name.clone() };
                format!("{who}: {}", o.text.lines().next().unwrap_or(""))
            })
        });
        let files = m
            .parts
            .iter()
            .filter_map(|p| match p {
                Part::Attachment { name, size, mime, .. } => Some((name.clone(), *size, mime.starts_with("image/"))),
                _ => None,
            })
            .collect::<Vec<_>>();
        let text = m
            .parts
            .iter()
            .filter_map(|p| match p {
                Part::Text { text } => Some(text.as_str()),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join("\n");
        let text = if text.is_empty() && files.is_empty() { m.text.clone() } else { text };
        Msg {
            id: m.id.0,
            local_id: m.local_id,
            sender: m.sender_name,
            from_me: m.from_me,
            sent_at: m.sent_at,
            text,
            status: m.status,
            edited: m.edited_at.is_some(),
            quote,
            reactions: m.reactions.iter().map(|r| (r.emoji.clone(), r.by.len(), false)).collect(),
            files,
            ai: m.ai,
            kind: MsgKind::Text,
        }
    }
}

/// One signed-in account, as settings and alerts show it.
#[derive(Clone, Debug, PartialEq)]
pub struct AccountView {
    pub id: AccountId,
    pub channel: Channel,
    pub label: String,
    pub handle: String,
    pub state: AccountState,
    /// Still loading older conversations after connecting.
    pub loading: bool,
}

impl From<shhh_core::Account> for AccountView {
    fn from(a: shhh_core::Account) -> Self {
        AccountView { id: a.id, channel: a.channel, label: a.label, handle: a.handle, state: a.state, loading: false }
    }
}

/// Which conversations the list shows. Replaces the old filter chips.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub enum Scope {
    #[default]
    Inbox,
    Unread,
    Channel(Channel),
    Account(AccountId),
    Archived,
}

impl Scope {
    pub fn title(&self, accounts: &[AccountView]) -> String {
        match self {
            Scope::Inbox => "Inbox".into(),
            Scope::Unread => "Unread".into(),
            Scope::Channel(c) => short(*c).into(),
            Scope::Account(a) => accounts
                .iter()
                .find(|x| &x.id == a)
                .map_or_else(|| a.who().to_owned(), |x| x.label.clone()),
            Scope::Archived => "Archived".into(),
        }
    }

    pub fn admits(&self, c: &Convo) -> bool {
        match self {
            Scope::Inbox => !c.archived,
            Scope::Unread => !c.archived && c.unread > 0,
            Scope::Channel(ch) => !c.archived && c.channel == *ch,
            Scope::Account(a) => !c.archived && &c.account == a,
            Scope::Archived => c.archived,
        }
    }
}

/// The short channel names the scope control and palette use.
pub fn short(c: Channel) -> &'static str {
    match c {
        Channel::GoogleMessages => "Messages",
        Channel::GoogleFi => "Fi",
        Channel::Discord => "Discord",
        Channel::Email => "Email",
        Channel::Ai => "AI",
        Channel::Other => "Other",
    }
}

/// The order channels appear in the scope control and the connect list.
pub const CHANNELS: [Channel; 5] =
    [Channel::GoogleMessages, Channel::GoogleFi, Channel::Discord, Channel::Email, Channel::Ai];

/// What a channel's sign-in asks of the person, in the connect list.
pub fn connect_hint(c: Channel) -> &'static str {
    match c {
        Channel::Email => "Gmail, with Google",
        Channel::GoogleMessages => "Google, then phone",
        Channel::GoogleFi => "Google sign-in",
        Channel::Discord => "QR code",
        Channel::Ai => "Sign in, or an API key",
        Channel::Other => "Test network",
    }
}

/// The empty composer's sentence: the kind of message and who it goes to.
pub fn destination(c: &Convo, several_accounts: bool, account_label: &str) -> String {
    let who = if c.is_email() && c.subtitle.contains(',') {
        let n = c.subtitle.split(',').count();
        let first = c.subtitle.split(',').next().unwrap_or("").trim().to_owned();
        if n > 1 { format!("{first} and {} others", n - 1) } else { first }
    } else {
        c.title.clone()
    };
    match c.channel {
        Channel::GoogleMessages => format!("Text message · {who}"),
        Channel::GoogleFi => format!("Text via Google Fi · {who}"),
        Channel::Discord => {
            if c.kind == ThreadKind::Channel && !c.subtitle.is_empty() {
                format!("Message on Discord · {who} · everyone in {}", c.subtitle.split(" · ").next().unwrap_or(""))
            } else {
                format!("Message on Discord · {who}")
            }
        }
        Channel::Email => {
            let verb = if c.subtitle.contains(',') { "Reply all" } else { "Reply" };
            if several_accounts {
                format!("{verb} from {account_label} · {who}")
            } else {
                format!("{verb} by email · {who}")
            }
        }
        Channel::Ai => format!("Message AI · {who}"),
        Channel::Other => format!("Message · {who}"),
    }
}

/// A conversation-level action, from a row's hover buttons, the header, a key or the palette.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Pin,
    Mute,
    MarkUnread,
    Archive,
}

impl Action {
    pub fn label(self, c: &Convo) -> &'static str {
        match self {
            Action::Pin if c.pinned => "Unpin",
            Action::Pin => "Pin",
            Action::Mute if c.muted => "Unmute",
            Action::Mute => "Mute",
            Action::MarkUnread => "Mark unread",
            Action::Archive if c.archived => "Move to Inbox",
            Action::Archive => "Archive",
        }
    }
}

/// Something that can be undone with ⌘Z.
#[derive(Clone, Debug, PartialEq)]
pub struct Undo {
    pub thread: ThreadId,
    pub action: Action,
    /// The value before the action (pinned, muted, archived) or the unread count.
    pub before: u32,
}

/// A search result: a message whose text matched, with the match split out for the row.
#[derive(Clone, Debug, PartialEq)]
pub struct Hit {
    pub thread: ThreadId,
    pub message: String,
    pub sender: String,
    pub from_me: bool,
    pub at: u64,
    /// The text before the match, the match, the text after.
    pub parts: (String, String, String),
}

impl Hit {
    /// From the store's snippet, which wraps the match in `[` `]`.
    pub fn from_snippet(thread: ThreadId, message: String, sender: String, from_me: bool, at: u64, snippet: &str) -> Hit {
        let parts = match (snippet.find('['), snippet.find(']')) {
            (Some(a), Some(b)) if a < b => (snippet[..a].to_owned(), snippet[a + 1..b].to_owned(), snippet[b + 1..].to_owned()),
            _ => (snippet.to_owned(), String::new(), String::new()),
        };
        Hit { thread, message, sender, from_me, at, parts: flat(parts) }
    }

    /// From a message's text, matching `q` without case.
    pub fn find(thread: &ThreadId, m: &Msg, q: &str) -> Option<Hit> {
        let lower = m.text.to_lowercase();
        let at = lower.find(&q.to_lowercase())?;
        if !m.text.is_char_boundary(at) || !m.text.is_char_boundary(at + q.len()) {
            return None;
        }
        let start = m.text[..at].char_indices().rev().nth(24).map_or(0, |(i, _)| i);
        let pre = if start > 0 { format!("…{}", &m.text[start..at]) } else { m.text[..at].to_owned() };
        Some(Hit {
            thread: thread.clone(),
            message: m.id.clone(),
            sender: m.sender.clone(),
            from_me: m.from_me,
            at: m.sent_at,
            parts: flat((pre, m.text[at..at + q.len()].to_owned(), m.text[at + q.len()..].to_owned())),
        })
    }
}

/// Search parts on one line: runs of whitespace (newlines too) become one space, and the text
/// after the match is cut short.
fn flat((a, b, c): (String, String, String)) -> (String, String, String) {
    let one = |s: &str| s.split_whitespace().collect::<Vec<_>>().join(" ");
    let lead = if a.ends_with(char::is_whitespace) && !a.trim().is_empty() { " " } else { "" };
    let trail = if c.starts_with(char::is_whitespace) { " " } else { "" };
    let c: String = one(&c).chars().take(140).collect();
    (format!("{}{lead}", one(&a)), one(&b), format!("{trail}{c}"))
}
