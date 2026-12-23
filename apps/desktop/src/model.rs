//! What the window shows, independent of where it comes from: conversations, messages and
//! accounts, filled either from the sample set (headless renders, tests, `--demo`) or from the
//! engine's store (a real run).

use shhh_core::{AccountId, AccountState, Channel, MessageStatus, Part, ThreadId, ThreadKind};
use shhh_store::{StoredMessage, ThreadSummary, Triage};

pub use shhh_ai::agents::Activity;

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
    /// Untouched, kept in the Inbox after the person acted on it, put off, or archived.
    pub triage: Triage,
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
    /// What an AI got ready for its newest message.
    pub prepared: Option<shhh_core::Prepared>,
    /// A coding agent's session (Claude Code, Codex): what it is doing now.
    pub agent: Option<Activity>,
    /// The Claude Project it belongs to (`chan_…`): a thread of it, or the project's own
    /// conversation with its coordinator.
    pub claude_project: Option<String>,
}

impl Convo {
    pub fn archived(&self) -> bool {
        self.triage.archived()
    }

    /// Archived, or put off until later.
    pub fn away(&self) -> bool {
        self.triage.away()
    }

    /// Where it falls in the feed (Unix seconds): its last activity, or when it came back from
    /// Later if nothing happened since.
    pub fn feed_at(&self) -> u64 {
        match self.triage {
            Triage::Returned { at } => at.max(self.last_activity),
            _ => self.last_activity,
        }
    }

    /// The logo this conversation shows: its channel, or for AI threads the provider.
    pub fn brand(&self) -> crate::ui::icons::Brand {
        crate::ui::icons::Brand::of(self.channel, self.account.as_str())
    }

    pub fn is_email(&self) -> bool {
        self.channel == Channel::Email
    }

    /// Group texts, Discord server channels and email threads with several people: the
    /// composer names the audience and messages name their sender.
    pub fn is_group(&self) -> bool {
        matches!(self.kind, ThreadKind::Group | ThreadKind::Channel)
    }

    /// Whether the Inbox (and Unread) show it. Coding sessions live under AI and come to the
    /// Inbox only while they wait on you, so a busy day of agents doesn't bury people.
    pub fn in_inbox(&self) -> bool {
        !self.away() && !matches!(self.agent, Some(Activity::Working | Activity::Idle | Activity::Resolved))
    }

    /// Unread and not muted: what the list marks in signal colour.
    pub fn hot(&self) -> bool {
        self.unread > 0 && !self.muted
    }
}

impl From<ThreadSummary> for Convo {
    fn from(s: ThreadSummary) -> Self {
        let email = s.channel == Channel::Email;
        // Email rows lead with who wrote, and the subject goes before the snippet.
        let (title, subject, preview) = if email {
            let who = if !s.sender.is_empty() {
                s.sender.clone()
            } else {
                s.subtitle.split(" +").next().unwrap_or("").to_owned()
            };
            let who = if who.is_empty() { s.title.clone() } else { who };
            (who, s.title.clone(), clean_mail(&s.preview))
        } else if s.channel == Channel::Discord {
            (s.title.clone(), String::new(), crate::discord_md::plain(&s.preview))
        } else {
            (s.title.clone(), String::new(), s.preview.clone())
        };
        let group = matches!(s.kind, ThreadKind::Group | ThreadKind::Channel);
        let agent = (s.channel == Channel::Ai && shhh_ai::agents::Agent::from_key(s.account.who()).is_some())
            .then(|| Activity::from_subtitle(&s.subtitle).unwrap_or(Activity::Idle));
        let claude_project = s.project.or_else(|| {
            (s.account.who().split(':').next() == Some(shhh_ai::claude_projects::ACCOUNT_WHO)).then(|| s.remote_id.clone())
        });
        Convo {
            id: s.id,
            account: s.account,
            channel: s.channel,
            kind: s.kind,
            title,
            subtitle: s.subtitle,
            unread: s.unread,
            pinned: s.pinned,
            muted: s.muted,
            triage: s.triage,
            last_activity: s.last_activity,
            preview: preview.split_whitespace().collect::<Vec<_>>().join(" "),
            preview_from_me: s.preview_from_me,
            preview_who: if group && !s.preview_from_me { s.sender } else { String::new() },
            subject,
            draft: s.draft.filter(|d| !d.trim().is_empty()),
            failed: s.failed,
            private: s.private,
            prepared: s.prepared,
            agent,
            claude_project,
        }
    }
}

/// Plain-text email made readable: tracking links, image placeholders and separator lines go;
/// a bare link shows as its site. Paragraphs stay.
pub fn clean_mail(text: &str) -> String {
    let mut out: Vec<String> = Vec::new();
    for raw in text.lines() {
        let line = strip_links(raw);
        let line = line.split_whitespace().collect::<Vec<_>>().join(" ");
        let t = line.trim().trim_end_matches(['(', '<', '[']).trim_end();
        // "-----", "*****", "_____", "=====", a lone ")" and the like.
        if !t.is_empty() && t.chars().all(|c| "-_=*~#.|()<>[]".contains(c) || c.is_whitespace()) && (t.chars().count() >= 3 || t.chars().all(|c| "()<>[]".contains(c))) {
            continue;
        }
        // A line that held only a link or an image is gone, not a paragraph break.
        if t.is_empty() && !raw.trim().is_empty() {
            continue;
        }
        if t.is_empty() {
            if out.last().is_some_and(|l| !l.is_empty()) {
                out.push(String::new());
            }
            continue;
        }
        out.push(t.to_owned());
    }
    while out.last().is_some_and(|l| l.is_empty()) {
        out.pop();
    }
    out.join("\n")
}

/// One line without its links: "Text ( https://… )", "<https://…>" and "[image: Logo]" go, a
/// bare link becomes its host ("amazon.com"), and any other unbroken run past 40 characters is
/// cut.
fn strip_links(line: &str) -> String {
    let mut s = line.to_owned();
    // Bracketed forms first.
    for (open, close) in [("[image:", "]"), ("( http", ")"), ("(http", ")"), ("<http", ">"), ("[http", "]")] {
        while let Some(a) = s.find(open) {
            match s[a..].find(close) {
                Some(b) => s.replace_range(a..a + b + close.len(), ""),
                None => {
                    s.truncate(a);
                    break;
                }
            }
        }
    }
    s.split(' ')
        .filter_map(|w| {
            let lower = w.to_ascii_lowercase();
            if lower.starts_with("http://") || lower.starts_with("https://") || lower.starts_with("www.") {
                let rest = w.split_once("//").map_or(w, |(_, r)| r);
                let host = rest.split(['/', '?', '#']).next().unwrap_or("");
                let host = host.strip_prefix("www.").unwrap_or(host);
                // Tracking hosts say nothing worth reading.
                if host.is_empty() || ["click", "track", "email.", "links.", "url", "list-manage", "mailchi"].iter().any(|k| host.contains(k)) {
                    None
                } else {
                    Some(host.to_owned())
                }
            } else if w.chars().count() > 40 && !w.contains('@') {
                Some(format!("{}…", w.chars().take(24).collect::<String>()))
            } else {
                Some(w.to_owned())
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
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
    /// A coding agent's tool call (`shhh_ai::agents::tool_call` reads its text).
    Tool,
}

/// Kind of attachment, inferred from MIME type and filename extension.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum MediaKind {
    Image,
    Video,
    Audio,
    #[default]
    File,
}

impl MediaKind {
    pub fn detect(mime: &str, name: &str) -> MediaKind {
        let m = mime.trim().to_ascii_lowercase();
        if m.starts_with("image/") {
            return MediaKind::Image;
        }
        if m.starts_with("video/") {
            return MediaKind::Video;
        }
        if m.starts_with("audio/") {
            return MediaKind::Audio;
        }
        let ext = name.rsplit('.').next().unwrap_or_default().to_ascii_lowercase();
        match ext.as_str() {
            "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "heic" | "heif" | "avif" | "tiff" | "tif" => MediaKind::Image,
            "mp4" | "mov" | "m4v" | "webm" | "mkv" | "avi" | "3gp" | "ogv" => MediaKind::Video,
            "mp3" | "m4a" | "wav" | "ogg" | "opus" | "aac" | "flac" | "caf" | "amr" => MediaKind::Audio,
            _ => MediaKind::File,
        }
    }
}

/// Guesses a MIME type from a filename or path extension.
pub fn guess_mime(name: &str) -> &'static str {
    let ext = name.rsplit('.').next().unwrap_or_default().to_ascii_lowercase();
    match ext.as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "heic" | "heif" => "image/heic",
        "bmp" => "image/bmp",
        "svg" => "image/svg+xml",
        "mp4" | "m4v" => "video/mp4",
        "mov" => "video/quicktime",
        "webm" => "video/webm",
        "mkv" => "video/x-matroska",
        "mp3" => "audio/mpeg",
        "m4a" => "audio/mp4",
        "wav" => "audio/wav",
        "ogg" | "opus" => "audio/ogg",
        "aac" => "audio/aac",
        "flac" => "audio/flac",
        "pdf" => "application/pdf",
        "zip" => "application/zip",
        "txt" | "md" => "text/plain",
        "json" => "application/json",
        _ => "application/octet-stream",
    }
}

/// An attachment on a message.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct File {
    pub name: String,
    pub size: u64,
    pub mime: String,
    pub kind: MediaKind,
    pub image: bool,
    /// The network's id, to fetch the bytes ("" in the sample inbox).
    pub remote: String,
}

impl File {
    pub fn new(name: &str, size: u64, image: bool) -> File {
        let mime = if image { "image/png" } else { guess_mime(name) };
        let kind = if image { MediaKind::Image } else { MediaKind::detect(mime, name) };
        File { name: name.into(), size, mime: mime.into(), kind, image: kind == MediaKind::Image, remote: String::new() }
    }
}

/// A link preview or bot card under a message.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Card {
    pub url: String,
    pub title: String,
    /// Discord markup.
    pub description: String,
    pub site: String,
    pub color: Option<u32>,
    pub fields: Vec<(String, String)>,
    pub image: bool,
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
    pub files: Vec<File>,
    /// Link previews and bot cards (Discord embeds).
    pub cards: Vec<Card>,
    pub ai: bool,
    pub kind: MsgKind,
    /// An email's body as structure (paragraphs, lists, quotes, links), when it is mail.
    pub doc: Option<std::sync::Arc<shhh_gmail::doc::Doc>>,
    /// The sender's address (email).
    pub addr: Option<String>,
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
            cards: Vec::new(),
            ai: false,
            kind: MsgKind::Text,
            doc: None,
            addr: None,
        }
    }

    pub fn failed(&self) -> bool {
        matches!(self.status, MessageStatus::Failed(_))
    }

    pub fn from_stored(m: StoredMessage, all: &[StoredMessage]) -> Msg {
        let discord = m.thread.split().and_then(|(a, _)| a.channel()) == Some(Channel::Discord);
        let quote = m.reply_to.as_ref().and_then(|r| {
            all.iter().find(|o| &o.remote_id == r).map(|o| {
                let who = if o.from_me { "You".to_owned() } else { o.sender_name.clone() };
                let line = o.text.lines().next().unwrap_or("");
                let line = if discord { crate::discord_md::plain(line) } else { line.to_owned() };
                format!("{who}: {line}")
            })
        });
        let files = m
            .parts
            .iter()
            .filter_map(|p| match p {
                Part::Attachment { name, size, mime, remote, .. } => {
                    let kind = MediaKind::detect(mime, name);
                    Some(File {
                        name: name.clone(),
                        size: *size,
                        mime: mime.clone(),
                        kind,
                        image: kind == MediaKind::Image,
                        remote: remote.clone(),
                    })
                }
                _ => None,
            })
            .collect::<Vec<_>>();
        let cards = m
            .parts
            .iter()
            .filter_map(|p| match p {
                Part::Embed { url, title, description, site, color, fields, image } => Some(Card {
                    url: url.clone(),
                    title: title.clone(),
                    description: description.clone(),
                    site: site.clone(),
                    color: *color,
                    fields: fields.clone(),
                    image: *image,
                }),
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
        let addr = m.sender.clone().filter(|a| a.contains('@'));
        let kind = if m.ai && shhh_ai::agents::tool_call(&text).is_some() { MsgKind::Tool } else { MsgKind::Text };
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
            cards,
            kind,
            ai: m.ai,
            doc: None,
            addr,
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
    NeedsYou,
    Unread,
    People,
    Channel(Channel),
    Account(AccountId),
    Project(String),
    Archived,
}

impl Scope {
    pub fn title(&self, accounts: &[AccountView]) -> String {
        match self {
            Scope::Inbox => "Inbox".into(),
            Scope::NeedsYou => "Needs you".into(),
            Scope::Unread => "Unread".into(),
            Scope::People => "People".into(),
            Scope::Channel(c) => short(*c).into(),
            Scope::Account(a) => accounts
                .iter()
                .find(|x| &x.id == a)
                .map_or_else(|| a.who().to_owned(), |x| x.label.clone()),
            Scope::Project(p) => p.clone(),
            Scope::Archived => "Archived".into(),
        }
    }

    pub fn admits(&self, c: &Convo) -> bool {
        match self {
            Scope::Inbox => c.in_inbox(),
            Scope::NeedsYou => c.needs_you(),
            Scope::Unread => c.in_inbox() && c.unread > 0,
            Scope::People => c.in_inbox() && c.channel != Channel::Ai,
            Scope::Channel(Channel::GoogleFi) => {
                !c.archived() && matches!(c.channel, Channel::GoogleFi | Channel::GoogleMessages)
            }
            Scope::Channel(ch) => !c.archived() && c.channel == *ch,
            Scope::Account(a) => !c.archived() && &c.account == a,
            Scope::Project(p) => !c.archived() && c.project().is_some_and(|x| x.eq_ignore_ascii_case(p)),
            Scope::Archived => c.archived(),
        }
    }
}

impl Convo {
    /// The project/repo name for an AI coding session or Claude Project, if known.
    pub fn project(&self) -> Option<&str> {
        if self.channel != Channel::Ai || self.subtitle.is_empty() {
            return None;
        }
        let first = self.subtitle.split(" · ").next()?.trim();
        if first.is_empty()
            || matches!(
                first,
                "working"
                    | "waiting on you"
                    | "idle"
                    | "resolved"
                    | "Gemini Ultra"
                    | "gemini.google.com"
                    | "claude.ai"
                    | "chatgpt.com"
            )
        {
            return None;
        }
        if shhh_ai::agents::Agent::from_account(&self.account).is_some()
            || self.account.who().split(':').next() == Some(shhh_ai::claude_projects::ACCOUNT_WHO)
        {
            Some(first)
        } else {
            None
        }
    }

    /// Needs your attention: an unread human conversation or an agent waiting on your reply.
    pub fn needs_you(&self) -> bool {
        self.in_inbox()
            && ((self.channel != Channel::Ai && self.unread > 0 && !self.muted)
                || self.agent == Some(Activity::Waiting))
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

/// The order channels appear in the scope control.
pub const CHANNELS: [Channel; 4] =
    [Channel::GoogleFi, Channel::Discord, Channel::Email, Channel::Ai];

/// What a channel's sign-in asks of the person, in the connect list.
pub fn connect_hint(c: Channel) -> &'static str {
    match c {
        Channel::Email => "Gmail",
        Channel::GoogleMessages => "Texts and Google Fi",
        Channel::GoogleFi => "Google sign-in",
        Channel::Discord => "Your browser session",
        Channel::Ai => "Sign in, or an API key",
        Channel::Other => "Test network",
    }
}

/// Who an email reply goes to: the first person by name, and how many others.
pub fn recipients(c: &Convo) -> (String, usize) {
    if c.subtitle.contains(',') {
        let all: Vec<&str> = c.subtitle.split(',').map(str::trim).collect();
        return (all[0].to_owned(), all.len() - 1);
    }
    let others = c
        .subtitle
        .rsplit_once(" +")
        .and_then(|(_, n)| n.trim().parse::<usize>().ok())
        .unwrap_or(0);
    let first = if c.is_email() && !c.title.is_empty() { c.title.clone() } else { c.subtitle.clone() };
    (first, others)
}

/// Whether an address is a robot's that nobody reads: "no-reply@", "donotreply@", or the
/// automated senders shops use for receipts and tracking ("auto-confirm@amazon.com").
pub fn is_no_reply(addr: &str) -> bool {
    let Some((local, _)) = addr.trim().rsplit_once('@') else { return false };
    let l: String = local.to_ascii_lowercase().chars().filter(|c| c.is_ascii_alphanumeric()).collect();
    l.contains("noreply")
        || l.contains("donotreply")
        || l.contains("dontreply")
        || matches!(
            l.as_str(),
            "autoconfirm" | "shipmenttracking" | "orderupdate" | "mailerdaemon" | "postmaster" | "bounce" | "bounces"
        )
}

impl Convo {
    /// An email thread whose only other side is a no-reply address, so there is no one to answer.
    pub fn no_reply(&self) -> bool {
        if !self.is_email() || self.subtitle.contains(',') {
            return false;
        }
        let (addr, more) = match self.subtitle.rsplit_once(" +") {
            Some((a, n)) if n.trim().parse::<usize>().is_ok() => (a, true),
            _ => (self.subtitle.as_str(), false),
        };
        !more && is_no_reply(addr)
    }
}

/// The empty composer's sentence: the kind of message and who it goes to.
pub fn destination(c: &Convo, several_accounts: bool, account_label: &str) -> String {
    let (first, others) = recipients(c);
    let who = if c.is_email() {
        match others {
            0 => first,
            1 => format!("{first} and 1 other"),
            n => format!("{first} and {n} others"),
        }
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
            let verb = if others > 0 { "Reply all" } else { "Reply" };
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
            Action::Archive if c.archived() => "Move to Inbox",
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

#[cfg(test)]
mod mail_tests {
    use super::clean_mail;

    #[test]
    fn tracking_links_and_junk_go() {
        let raw = "Underdog Logo ( https://clicks.underdogsports.com/f/a/tQ7j4a5mX4FBFvMMx~~/AAQRxRA~/JgkY5 )\n\n\n\nYour Orders https://www.amazon.com/gp/css/order-history?ref_=pe_123\n[image: Google]\n----------\nThanks,\nNorthwind";
        assert_eq!(clean_mail(raw), "Underdog Logo\n\nYour Orders amazon.com\nThanks,\nNorthwind");
    }

    #[test]
    fn plain_text_is_left_alone() {
        let raw = "Hi Zack,\n\nThe 21st works. See you then.\n\nPriya";
        assert_eq!(clean_mail(raw), raw);
    }

    #[test]
    fn unsubscribe_link_on_its_own_line_goes() {
        let raw = "Not a fan? Unsubscribe (\nhttps://clicks.example.com/f/a/xyz\n)";
        assert_eq!(clean_mail(raw), "Not a fan? Unsubscribe");
    }
}

// ---- starting conversations -----------------------------------------------------------------

/// `q` as one email address (`someone@example.com`), lowercased.
pub fn as_email(q: &str) -> Option<String> {
    let q = q.trim().trim_start_matches("mailto:");
    let (local, domain) = q.split_once('@')?;
    let ok = !local.is_empty()
        && !domain.contains('@')
        && domain.contains('.')
        && !domain.starts_with('.')
        && !domain.ends_with('.')
        && !q.chars().any(|c| c.is_whitespace() || matches!(c, ',' | ';' | '<' | '>' | '"'));
    ok.then(|| q.to_lowercase())
}

/// `q` as a phone number: what goes to the network (digits, with a leading `+` when typed).
pub fn as_phone(q: &str) -> Option<String> {
    let q = q.trim();
    if q.is_empty() || !q.chars().all(|c| c.is_ascii_digit() || matches!(c, '+' | '-' | '(' | ')' | '.' | ' ')) {
        return None;
    }
    if q.rfind('+').is_some_and(|i| i > 0) {
        return None;
    }
    let digits: String = q.chars().filter(char::is_ascii_digit).collect();
    (7..=15).contains(&digits.len()).then(|| if q.starts_with('+') { format!("+{digits}") } else { digits })
}

/// The assistant an AI account starts new chats with, when it can ("Claude").
pub fn chat_name(account: &AccountId) -> Option<&'static str> {
    let (_, who) = account.as_str().split_once(':')?;
    let base = who.split(':').next().unwrap_or(who);
    match base {
        "gemini-ultra" => Some("Gemini"),
        "antigravity" => Some("Antigravity"),
        "antigravity-remote" => Some("Antigravity Remote"),
        other => shhh_ai::Provider::from_key(other).map(|p| p.name()),
    }
}

impl Convo {
    /// A conversation started here, before the backend has it (the sample inbox).
    pub fn started(id: ThreadId, account: AccountId, channel: Channel, kind: ThreadKind, title: &str, now: u64) -> Convo {
        Convo {
            id,
            account,
            channel,
            kind,
            title: title.to_owned(),
            subtitle: String::new(),
            unread: 0,
            pinned: false,
            muted: false,
            triage: Triage::Untouched,
            last_activity: now,
            preview: String::new(),
            preview_from_me: false,
            preview_who: String::new(),
            subject: String::new(),
            draft: None,
            failed: false,
            private: false,
            prepared: None,
            agent: None,
            claude_project: None,
        }
    }
}

#[cfg(test)]
mod start_tests {
    use super::*;

    #[test]
    fn reads_addresses_and_numbers() {
        assert_eq!(as_email(" Ada@Example.com ").as_deref(), Some("ada@example.com"));
        assert_eq!(as_email("ada@example"), None);
        assert_eq!(as_email("ada smith@example.com"), None);
        assert_eq!(as_email("@example.com"), None);
        assert_eq!(as_phone("(555) 013-2290").as_deref(), Some("5550132290"));
        assert_eq!(as_phone("+1 555 013 2290").as_deref(), Some("+15550132290"));
        assert_eq!(as_phone("555"), None);
        assert_eq!(as_phone("5+55 013 2290"), None);
        assert_eq!(as_phone("jordan"), None);
        assert_eq!(chat_name(&AccountId::new(Channel::Ai, "claude")), Some("Claude"));
        assert_eq!(chat_name(&AccountId::new(Channel::Ai, "claude-code")), None);
    }
}

#[cfg(test)]
mod no_reply_tests {
    use super::is_no_reply;

    #[test]
    fn robots_are_spotted() {
        for a in ["no-reply@x.com", "noreply@github.com", "do_not_reply@bank.com", "auto-confirm@amazon.com", "shipment-tracking@amazon.com", "notifications-noreply@linkedin.com"] {
            assert!(is_no_reply(a), "{a}");
        }
        for a in ["help@oldesoulbarbershop.com", "priya@example.com", "replies@x.com", "not-an-address"] {
            assert!(!is_no_reply(a), "{a}");
        }
    }
}
