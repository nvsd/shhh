//! Google Messages as a Shhh plugin.
//!
//! The plugin's manifest ships beside this crate as `plugin.json`: one inbox drawer, an `open`
//! command (`/texts`), the tools below and the voice phrases that reach them. The harness turns
//! the plugin on by adding [`manifest`] to the nucleus's registry and starting [`GmFactory`]
//! accounts through the sync engine, and runs a tool call with [`call`].
//!
//! Every tool works on what the sync engine already stores and sends through its outbox, so a
//! tool call never talks to the helper itself and works the same whether the phone is online or
//! the text has to wait.
//!
//! [`GmFactory`]: crate::GmFactory

use std::borrow::Cow;
use std::sync::LazyLock;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use serde_json::value::RawValue;
use shhh_core::model::{Account, AccountState, MessageStatus};
use shhh_core::{Channel, ThreadId, ThreadKind};
use shhh_plugin::Manifest;
use shhh_store::ThreadSummary;
use shhh_sync::{EngineHandle, InboxQuery};

/// The plugin's `plugin.json`.
pub const MANIFEST: &str = include_str!("../plugin.json");

/// The plugin's manifest, read and checked.
pub fn manifest() -> Manifest {
    // Checked in the repo and parsed on first run; a bad one is caught there.
    Manifest::from_json(MANIFEST).expect("google-messages plugin.json")
}

/// Why a tool call failed, in words the assistant can pass on. One pointer wide, so
/// [`ToolResult`] stays 16 bytes.
#[derive(Debug)]
pub struct ToolError(Box<ToolErrorText>);

#[derive(Debug)]
struct ToolErrorText {
    text: Box<str>,
}

#[cfg(target_pointer_width = "64")]
const _: () = assert!(std::mem::size_of::<ToolResult>() == 16);

impl ToolError {
    #[cold]
    #[inline(never)]
    fn new(text: String) -> ToolError {
        ToolError(Box::new(ToolErrorText { text: text.into() }))
    }

    #[cold]
    #[inline(never)]
    fn from_display(e: impl std::fmt::Display) -> ToolError {
        ToolError::new(e.to_string())
    }
}

impl std::fmt::Display for ToolError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0.text)
    }
}

impl std::error::Error for ToolError {}

/// What a tool returns: JSON for the assistant to read, or why it failed.
pub type ToolResult = Result<Box<RawValue>, ToolError>;

/// Runs one of the plugin's tools with the input the model or a voice intent gave it.
pub async fn call(engine: &EngineHandle, tool: &str, input: &Value) -> ToolResult {
    match tool {
        "list_texts" => list(engine, parse(input)?).await,
        "read_texts" => read(engine, parse(input)?).await,
        "search_texts" => search(engine, parse(input)?).await,
        "send_text" => send(engine, parse(input)?, input).await,
        _ if shhh_sync::thread_tools::NAMES.contains(&tool) && tool != "edit_message" => common(engine, tool, input).await,
        _ => Err(unknown_tool(tool)),
    }
}

/// One of the tools every messaging plugin shares ([`shhh_sync::thread_tools`]), on the
/// conversation `input` names.
async fn common(engine: &EngineHandle, tool: &str, input: &Value) -> ToolResult {
    let wanted = input.get("conversation").and_then(Value::as_str).unwrap_or_default();
    let thread = match find(engine, wanted).await? {
        Found::One(t) => t,
        Found::None => return Err(no_conversation(wanted)),
        Found::Many(names) => return Err(ambiguous(wanted, &names)),
    };
    match shhh_sync::thread_tools::run(engine, &thread, tool, input).await {
        Some(Ok(v)) => answer(&v),
        Some(Err(e)) => Err(ToolError::new(e)),
        None => Err(unknown_tool(tool)),
    }
}

#[cold]
#[inline(never)]
fn unknown_tool(tool: &str) -> ToolError {
    ToolError::new(format!("Google Messages has no tool named {tool:?}"))
}

/// The input as the tool's own struct, borrowing its strings from `input`.
fn parse<'a, T: Deserialize<'a>>(input: &'a Value) -> Result<T, ToolError> {
    // A tool without arguments may be called with `null`.
    static EMPTY: LazyLock<Value> = LazyLock::new(|| Value::Object(serde_json::Map::new()));
    let input = if input.is_null() { &*EMPTY } else { input };
    T::deserialize(input).map_err(bad_input)
}

/// The tool's answer as JSON, written straight from its struct.
fn answer(out: &impl Serialize) -> ToolResult {
    serde_json::value::to_raw_value(out).map_err(ToolError::from_display)
}

#[cold]
#[inline(never)]
fn bad_input(e: serde_json::Error) -> ToolError {
    ToolError::new(format!("bad input: {e}"))
}

fn clamp(limit: Option<u32>, default: u32, max: u32) -> u32 {
    limit.unwrap_or(default).clamp(1, max)
}

// ---- list_texts ----------------------------------------------------------------------------

#[derive(Deserialize)]
struct ListInput {
    #[serde(default)]
    unread_only: bool,
    limit: Option<u32>,
}

async fn list(engine: &EngineHandle, input: ListInput) -> ToolResult {
    let q = InboxQuery {
        unread_only: input.unread_only,
        archived: Some(false),
        limit: clamp(input.limit, 10, 50),
        ..InboxQuery::default()
    };
    let threads = inbox(engine, q).await?;
    let conversations: Vec<Conversation<'_>> = threads
        .iter()
        .map(|t| Conversation {
            conversation: t.id.as_str(),
            with: &t.title,
            group: t.kind == ThreadKind::Group,
            line: line(t.channel),
            unread: t.unread,
            last_activity: t.last_activity,
            last_text: &t.preview,
            last_from_me: t.preview_from_me,
        })
        .collect();
    answer(&ListOutput { conversations })
}

#[derive(Serialize)]
struct ListOutput<'a> {
    conversations: Vec<Conversation<'a>>,
}

#[derive(Serialize)]
struct Conversation<'a> {
    conversation: &'a str,
    with: &'a str,
    /// A group chat, not a one-on-one conversation.
    group: bool,
    line: &'static str,
    unread: u32,
    last_activity: u64,
    last_text: &'a str,
    last_from_me: bool,
}

/// Which line a conversation is on: Google Fi texts arrive through the same pairing.
fn line(channel: Channel) -> &'static str {
    if channel == Channel::GoogleFi { "google fi" } else { "google messages" }
}

/// The inbox across every Google Messages account, newest first. Threads are labelled by line
/// (Google Messages or Google Fi), so they're picked by account rather than by channel.
async fn inbox(engine: &EngineHandle, q: InboxQuery) -> Result<Vec<ThreadSummary>, ToolError> {
    let accounts = accounts(engine).await?;
    let limit = q.limit as usize;
    let threads = engine
        .query(move |s| {
            let mut all = Vec::new();
            for account in accounts {
                let q = InboxQuery { account: Some(account.id), ..q.clone() };
                all.extend(s.inbox(&q)?);
            }
            Ok::<_, shhh_sync::StoreError>(all)
        })
        .await;
    let mut threads = threads.map_err(ToolError::from_display)?;
    threads.sort_by_key(|t| std::cmp::Reverse(t.last_activity));
    threads.truncate(limit);
    Ok(threads)
}

/// Every Google Messages account (usually one phone).
async fn accounts(engine: &EngineHandle) -> Result<Vec<Account>, ToolError> {
    let mut accounts = engine.accounts().await.map_err(ToolError::from_display)?;
    accounts.retain(|a| a.channel == Channel::GoogleMessages);
    Ok(accounts)
}

fn is_texts(thread: &ThreadId) -> bool {
    thread.split().and_then(|(a, _)| a.channel()) == Some(Channel::GoogleMessages)
}

// ---- read_texts ----------------------------------------------------------------------------

#[derive(Deserialize)]
struct ReadInput<'a> {
    #[serde(borrow)]
    conversation: Cow<'a, str>,
    limit: Option<u32>,
}

async fn read(engine: &EngineHandle, input: ReadInput<'_>) -> ToolResult {
    let thread = match find(engine, &input.conversation).await? {
        Found::One(t) => t,
        Found::None => return Err(no_conversation(&input.conversation)),
        Found::Many(names) => return Err(ambiguous(&input.conversation, &names)),
    };
    let limit = clamp(input.limit, 20, 100);
    let id = thread.clone();
    let (summary, messages) = engine.query(move |s| (s.thread(&id), s.messages(&id, None, limit))).await;
    let summary = summary.map_err(ToolError::from_display)?;
    let messages = messages.map_err(ToolError::from_display)?;
    let with = summary.as_ref().map_or("", |t| t.title.as_str());
    let group = summary.as_ref().is_some_and(|t| t.kind == ThreadKind::Group);
    let texts: Vec<Text<'_>> = messages
        .iter()
        .map(|m| Text {
            id: &m.remote_id,
            local_id: matches!(m.status, MessageStatus::Failed(_)).then_some(m.local_id.as_deref()).flatten(),
            files: m
                .parts
                .iter()
                .filter_map(|p| match p {
                    shhh_core::Part::Attachment { name, .. } => Some(name.as_str()),
                    _ => None,
                })
                .collect(),
            reply_to: m.reply_to.as_deref(),
            from: if m.from_me { "me" } else { &m.sender_name },
            sent_at: m.sent_at,
            text: &m.text,
            status: status(&m.status),
        })
        .collect();
    answer(&ReadOutput { conversation: thread.as_str(), with, group, texts })
}

#[derive(Serialize)]
struct ReadOutput<'a> {
    conversation: &'a str,
    with: &'a str,
    /// A group chat, not a one-on-one conversation.
    group: bool,
    texts: Vec<Text<'a>>,
}

#[derive(Serialize)]
struct Text<'a> {
    id: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    local_id: Option<&'a str>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    files: Vec<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    reply_to: Option<&'a str>,
    from: &'a str,
    sent_at: u64,
    text: &'a str,
    status: &'a str,
}

fn status(s: &MessageStatus) -> &str {
    match s {
        MessageStatus::Pending => "sending",
        MessageStatus::Sent => "sent",
        MessageStatus::Delivered => "delivered",
        MessageStatus::Read => "read",
        MessageStatus::Failed(why) => why,
    }
}

// ---- search_texts --------------------------------------------------------------------------

#[derive(Deserialize)]
struct SearchInput<'a> {
    #[serde(borrow)]
    query: Cow<'a, str>,
    limit: Option<u32>,
}

async fn search(engine: &EngineHandle, input: SearchInput<'_>) -> ToolResult {
    let limit = clamp(input.limit, 10, 50);
    // The store searches every network; ask for more so enough are texts after filtering.
    let query = input.query.into_owned();
    let hits = engine
        .query(move |s| {
            let hits = s.search(&query, limit.saturating_mul(4))?;
            // Whether each hit's conversation is a group chat.
            Ok::<_, shhh_sync::StoreError>(
                hits.into_iter()
                    .filter(|h| is_texts(&h.thread))
                    .take(limit as usize)
                    .map(|h| {
                        let group = s.thread(&h.thread).ok().flatten().is_some_and(|t| t.kind == ThreadKind::Group);
                        (h, group)
                    })
                    .collect::<Vec<_>>(),
            )
        })
        .await
        .map_err(ToolError::from_display)?;
    let matches: Vec<Match<'_>> = hits
        .iter()
        .map(|(h, group)| Match {
            conversation: h.thread.as_str(),
            with: &h.thread_title,
            group: *group,
            line: line(h.channel),
            from: if h.from_me { "me" } else { &h.sender_name },
            sent_at: h.sent_at,
            snippet: &h.snippet,
        })
        .collect();
    answer(&SearchOutput { matches })
}

#[derive(Serialize)]
struct SearchOutput<'a> {
    matches: Vec<Match<'a>>,
}

#[derive(Serialize)]
struct Match<'a> {
    conversation: &'a str,
    with: &'a str,
    /// A group chat, not a one-on-one conversation.
    group: bool,
    line: &'static str,
    from: &'a str,
    sent_at: u64,
    snippet: &'a str,
}

// ---- send_text -----------------------------------------------------------------------------

#[derive(Deserialize)]
struct SendInput<'a> {
    #[serde(borrow)]
    to: Cow<'a, str>,
    #[serde(borrow, default)]
    text: Cow<'a, str>,
    #[serde(borrow, default)]
    reply_to: Option<Cow<'a, str>>,
}

async fn send(engine: &EngineHandle, input: SendInput<'_>, raw: &Value) -> ToolResult {
    let files = shhh_sync::thread_tools::files(raw).map_err(ToolError::new)?;
    if input.text.trim().is_empty() && files.is_empty() {
        return Err(ToolError::new("there's no text to send".into()));
    }
    let thread = match find(engine, &input.to).await? {
        Found::One(t) => t,
        Found::Many(names) => return Err(ambiguous(&input.to, &names)),
        Found::None if is_phone_number(&input.to) => {
            let account = account(engine).await?;
            engine
                .start_conversation(&account.id, &[input.to.trim().to_owned()])
                .await
                .map_err(ToolError::from_display)?
        }
        Found::None => return Err(no_conversation(&input.to)),
    };
    let reply_to = input.reply_to.as_deref().map(str::trim).filter(|r| !r.is_empty());
    let message = engine
        .send_with_attachments(&thread, &input.text, reply_to, files)
        .await
        .map_err(ToolError::from_display)?;
    // Queued: the outbox sends it, and retries while the phone is offline.
    answer(&SendOutput { conversation: thread.as_str(), message: &message.0, status: "sending" })
}

#[derive(Serialize)]
struct SendOutput<'a> {
    conversation: &'a str,
    message: &'a str,
    status: &'static str,
}

/// The Google Messages account to start a new conversation on: the one that's connected, else
/// the first one.
async fn account(engine: &EngineHandle) -> Result<Account, ToolError> {
    let mut texts = accounts(engine).await?.into_iter();
    let Some(first) = texts.next() else {
        return Err(ToolError::new("Google Messages isn't paired with a phone yet".into()));
    };
    if first.state == AccountState::Live {
        return Ok(first);
    }
    Ok(texts.find(|a| a.state == AccountState::Live).unwrap_or(first))
}

/// A phone number as someone would say or type it: digits with optional `+`, spaces, dots,
/// dashes and parentheses, and at least three digits (short codes).
fn is_phone_number(text: &str) -> bool {
    let text = text.trim();
    let digits = text.bytes().filter(u8::is_ascii_digit).count();
    digits >= 3
        && text
            .bytes()
            .all(|b| b.is_ascii_digit() || matches!(b, b'+' | b' ' | b'-' | b'.' | b'(' | b')'))
}

// ---- finding a conversation ----------------------------------------------------------------

enum Found {
    One(ThreadId),
    None,
    /// More than one conversation fits; their names, to ask which.
    Many(Vec<String>),
}

/// A conversation by its id, or by the name of the person or group it's with: an exact name
/// wins, else the one name that contains it.
async fn find(engine: &EngineHandle, wanted: &str) -> Result<Found, ToolError> {
    let wanted = wanted.trim();
    if wanted.is_empty() {
        return Ok(Found::None);
    }
    let as_id = ThreadId(wanted.to_owned());
    if is_texts(&as_id) {
        let exists = engine
            .query(move |s| s.thread(&as_id).map(|t| t.map(|t| t.id)))
            .await
            .map_err(ToolError::from_display)?;
        return Ok(exists.map_or(Found::None, Found::One));
    }
    let q = InboxQuery {
        archived: None,
        text: wanted.to_owned(),
        limit: 50,
        ..InboxQuery::default()
    };
    let threads = inbox(engine, q).await?;
    if let Some(t) = threads.iter().find(|t| same_name(&t.title, wanted)) {
        return Ok(Found::One(t.id.clone()));
    }
    // The inbox query also matches message text; only names count here.
    let lower = fold(wanted);
    let mut named = threads;
    named.retain(|t| fold(&t.title).contains(&*lower));
    Ok(match named.len() {
        0 => Found::None,
        1 => Found::One(named.swap_remove(0).id),
        _ => Found::Many(named.into_iter().take(5).map(|t| t.title).collect()),
    })
}

#[cold]
#[inline(never)]
fn no_conversation(wanted: &str) -> ToolError {
    ToolError::new(format!("no Google Messages conversation with {wanted:?}"))
}

#[cold]
#[inline(never)]
fn ambiguous(wanted: &str, names: &[String]) -> ToolError {
    ToolError::new(format!("more than one conversation fits {wanted:?}: {}", names.join(", ")))
}

/// Names compared without case: bytes for ASCII, full Unicode folding otherwise.
fn same_name(a: &str, b: &str) -> bool {
    if a.is_ascii() && b.is_ascii() {
        a.eq_ignore_ascii_case(b)
    } else {
        a.to_lowercase() == b.to_lowercase()
    }
}

/// A name in lower case, borrowed when it already is.
fn fold(name: &str) -> Cow<'_, str> {
    if !name.is_ascii() {
        Cow::Owned(name.to_lowercase())
    } else if name.bytes().any(|b| b.is_ascii_uppercase()) {
        Cow::Owned(name.to_ascii_lowercase())
    } else {
        Cow::Borrowed(name)
    }
}
