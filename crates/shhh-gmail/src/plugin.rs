//! Gmail as an official Shhh plugin.
//!
//! The manifest lives beside this crate as `plugin.json` (contract 1.0, runtime `builtin`,
//! connector `gmail`). The official catalog in `shhh-plugin` reads the same file, so there is one
//! source for what Gmail adds: its inbox drawer, the `/gmail` command, the tools below and the
//! voice phrases that reach them.
//!
//! The connector ([`crate::GmailFactory`]) keeps doing sign-in, sync and sending through the
//! engine. [`call`] runs the declared tools against that same engine, so a tool call and a tap in
//! the composer take the same path (the outbox, the store, the network).

use std::fmt;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use serde_json::value::RawValue;
use shhh_core::{Channel, ThreadId};
use shhh_plugin::Manifest;
use shhh_sync::{EngineHandle, InboxQuery};

/// The plugin's `plugin.json`, as shipped.
pub const MANIFEST: &str = include_str!("../plugin.json");

/// The connector name `plugin.json` gives under `runtime.connector`.
pub const CONNECTOR: &str = "gmail";

const DEFAULT_LIMIT: u32 = 10;
const MAX_LIMIT: u32 = 50;

/// The parsed manifest.
pub fn manifest() -> Manifest {
    // Checked in the repo and parsed on first run; a bad one is caught there.
    Manifest::from_json(MANIFEST).expect("shhh-gmail plugin.json")
}

/// Why a tool call failed, in words for the model. Boxed so `Result<Box<RawValue>, ToolError>`
/// stays 16 bytes.
#[derive(Debug)]
pub struct ToolError(Box<ToolErrorText>);

#[derive(Debug)]
struct ToolErrorText {
    text: Box<str>,
}

#[cfg(target_pointer_width = "64")]
const _: () = assert!(size_of::<Result<Box<RawValue>, ToolError>>() == 16);

impl ToolError {
    #[cold]
    #[inline(never)]
    fn new(text: impl fmt::Display) -> Self {
        ToolError(Box::new(ToolErrorText { text: text.to_string().into() }))
    }
}

impl fmt::Display for ToolError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0.text)
    }
}

impl std::error::Error for ToolError {}

type Out = Result<Box<RawValue>, ToolError>;

/// The tools `plugin.json` declares. Names match its `tools[].name`.
#[derive(Clone, Copy)]
enum Tool {
    ListThreads,
    ReadThread,
    Reply,
    SendEmail,
    MarkRead,
}

impl Tool {
    fn from_name(name: &str) -> Option<Tool> {
        Some(match name {
            "list_threads" => Tool::ListThreads,
            "read_thread" => Tool::ReadThread,
            "reply" => Tool::Reply,
            "send_email" => Tool::SendEmail,
            "mark_read" => Tool::MarkRead,
            _ => return None,
        })
    }
}

#[derive(Deserialize)]
struct ListThreads {
    #[serde(default)]
    unread_only: bool,
    #[serde(default)]
    text: String,
    limit: Option<u32>,
}

#[derive(Deserialize)]
struct ReadThread {
    thread: String,
    limit: Option<u32>,
}

#[derive(Deserialize)]
struct Reply {
    thread: String,
    body: String,
}

#[derive(Deserialize)]
struct SendEmail {
    to: Vec<String>,
    body: String,
    from: Option<String>,
}

#[derive(Deserialize)]
struct ThreadOnly {
    thread: String,
}

#[derive(Serialize)]
struct ThreadRow<'a> {
    thread: &'a str,
    subject: &'a str,
    from: &'a str,
    preview: &'a str,
    unread: u32,
    last_activity: u64,
}

#[derive(Serialize)]
struct MessageRow<'a> {
    from: &'a str,
    sent_at: u64,
    text: &'a str,
}

#[derive(Serialize)]
struct Queued<'a> {
    queued: &'a str,
    thread: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    from: Option<&'a str>,
}

#[derive(Serialize)]
struct Read<'a> {
    read: &'a str,
}

/// Runs one of Gmail's tools. `input` is the call's JSON arguments, shaped by the tool's schema
/// in `plugin.json`; the result is JSON for the model.
pub async fn call(engine: &EngineHandle, tool: &str, input: &Value) -> Out {
    let Some(which) = Tool::from_name(tool) else {
        return Err(ToolError::new(format_args!("Gmail has no tool named {tool:?}")));
    };
    match which {
        Tool::ListThreads => list_threads(engine, args(tool, input)?).await,
        Tool::ReadThread => read_thread(engine, args(tool, input)?).await,
        Tool::Reply => reply(engine, args(tool, input)?).await,
        Tool::SendEmail => send_email(engine, args(tool, input)?).await,
        Tool::MarkRead => mark_read(engine, args(tool, input)?).await,
    }
}

fn args<'de, T: Deserialize<'de>>(tool: &str, input: &'de Value) -> Result<T, ToolError> {
    T::deserialize(input).map_err(|e| ToolError::new(format_args!("{tool}: {e}")))
}

fn out(value: &impl Serialize) -> Out {
    serde_json::value::to_raw_value(value).map_err(ToolError::new)
}

async fn list_threads(engine: &EngineHandle, a: ListThreads) -> Out {
    let q = InboxQuery {
        unread_only: a.unread_only,
        archived: Some(false),
        channel: Some(Channel::Email),
        account: None,
        text: a.text,
        limit: limit(a.limit),
        offset: 0,
    };
    let threads = engine.query(move |s| s.inbox(&q)).await.map_err(ToolError::new)?;
    let rows: Vec<ThreadRow<'_>> = threads
        .iter()
        .map(|t| ThreadRow {
            thread: t.id.as_str(),
            subject: &t.title,
            from: &t.sender,
            preview: &t.preview,
            unread: t.unread,
            last_activity: t.last_activity,
        })
        .collect();
    out(&rows)
}

async fn read_thread(engine: &EngineHandle, a: ReadThread) -> Out {
    let thread = gmail_thread(&a.thread)?;
    let n = limit(a.limit);
    let messages = engine
        .query(move |s| s.messages(&thread, None, n))
        .await
        .map_err(ToolError::new)?;
    let rows: Vec<MessageRow<'_>> = messages
        .iter()
        .map(|m| MessageRow {
            from: if m.from_me { "me" } else { &m.sender_name },
            sent_at: m.sent_at,
            text: &m.text,
        })
        .collect();
    out(&rows)
}

async fn reply(engine: &EngineHandle, a: Reply) -> Out {
    let thread = gmail_thread(&a.thread)?;
    nonempty(&a.body)?;
    let id = engine.send(&thread, &a.body, None).await.map_err(ToolError::new)?;
    out(&Queued { queued: &id.0, thread: thread.as_str(), from: None })
}

async fn send_email(engine: &EngineHandle, a: SendEmail) -> Out {
    nonempty(&a.body)?;
    let to: Vec<String> = a
        .to
        .iter()
        .map(|t| t.trim())
        .filter(|t| t.contains('@'))
        .map(str::to_owned)
        .collect();
    if to.is_empty() {
        return Err(ToolError::new("send_email needs at least one email address in \"to\""));
    }
    let accounts = engine.accounts().await.map_err(ToolError::new)?;
    let mut gmail = accounts.iter().filter(|acc| acc.channel == Channel::Email);
    let from = a.from.as_deref().map(str::trim).filter(|f| !f.is_empty());
    let account = match from {
        Some(f) => gmail.find(|acc| acc.handle.eq_ignore_ascii_case(f) || acc.id.who().eq_ignore_ascii_case(f)),
        None => gmail.next(),
    }
    .ok_or_else(|| ToolError::new("No signed-in Gmail account matches"))?;
    let thread = engine.start_conversation(&account.id, &to).await.map_err(ToolError::new)?;
    let id = engine.send(&thread, &a.body, None).await.map_err(ToolError::new)?;
    out(&Queued { queued: &id.0, thread: thread.as_str(), from: Some(&account.handle) })
}

async fn mark_read(engine: &EngineHandle, a: ThreadOnly) -> Out {
    let thread = gmail_thread(&a.thread)?;
    engine.mark_read(&thread).await.map_err(ToolError::new)?;
    out(&Read { read: thread.as_str() })
}

/// A thread id from the model, checked to belong to a Gmail account.
fn gmail_thread(id: &str) -> Result<ThreadId, ToolError> {
    let thread = ThreadId(id.trim().to_owned());
    match thread.split() {
        Some((account, _)) if account.channel() == Some(Channel::Email) => Ok(thread),
        _ => Err(ToolError::new(format_args!("{id:?} is not a Gmail thread id; get one from list_threads"))),
    }
}

fn nonempty(body: &str) -> Result<(), ToolError> {
    if body.trim().is_empty() { Err(ToolError::new("the message is empty")) } else { Ok(()) }
}

fn limit(asked: Option<u32>) -> u32 {
    asked.unwrap_or(DEFAULT_LIMIT).clamp(1, MAX_LIMIT)
}
