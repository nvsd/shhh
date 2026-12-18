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

use serde::Deserialize;
use serde_json::{Value, json};
use shhh_core::model::AccountId;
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

/// One of the tools `plugin.json` declares, with its input.
enum Tool {
    ListThreads(ListThreads),
    ReadThread(ReadThread),
    Reply(Reply),
    SendEmail(SendEmail),
    MarkRead(ThreadOnly),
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

impl Tool {
    fn parse(name: &str, input: Value) -> Result<Tool, String> {
        fn arg<T: for<'de> Deserialize<'de>>(name: &str, input: Value) -> Result<T, String> {
            serde_json::from_value(input).map_err(|e| format!("{name}: {e}"))
        }
        Ok(match name {
            "list_threads" => Tool::ListThreads(arg(name, input)?),
            "read_thread" => Tool::ReadThread(arg(name, input)?),
            "reply" => Tool::Reply(arg(name, input)?),
            "send_email" => Tool::SendEmail(arg(name, input)?),
            "mark_read" => Tool::MarkRead(arg(name, input)?),
            _ => return Err(format!("Gmail has no tool named {name:?}")),
        })
    }
}

/// Runs one of Gmail's tools. `input` is the call's JSON arguments, shaped by the tool's schema
/// in `plugin.json`; the result is JSON for the model.
pub async fn call(engine: &EngineHandle, tool: &str, input: Value) -> Result<Value, String> {
    match Tool::parse(tool, input)? {
        Tool::ListThreads(a) => list_threads(engine, a).await,
        Tool::ReadThread(a) => read_thread(engine, a).await,
        Tool::Reply(a) => {
            let thread = gmail_thread(&a.thread)?;
            nonempty(&a.body)?;
            let id = engine.send(&thread, &a.body, None).await.map_err(|e| e.to_string())?;
            Ok(json!({ "queued": id.0, "thread": thread.0 }))
        }
        Tool::SendEmail(a) => send_email(engine, a).await,
        Tool::MarkRead(a) => {
            let thread = gmail_thread(&a.thread)?;
            engine.mark_read(&thread).await.map_err(|e| e.to_string())?;
            Ok(json!({ "read": thread.0 }))
        }
    }
}

async fn list_threads(engine: &EngineHandle, a: ListThreads) -> Result<Value, String> {
    let q = InboxQuery {
        unread_only: a.unread_only,
        archived: Some(false),
        channel: Some(Channel::Email),
        account: None,
        text: a.text,
        limit: limit(a.limit),
        offset: 0,
    };
    let threads = engine
        .query(move |s| s.inbox(&q))
        .await
        .map_err(|e| e.to_string())?;
    let rows: Vec<Value> = threads
        .iter()
        .map(|t| {
            json!({
                "thread": t.id.0,
                "subject": t.title,
                "from": t.sender,
                "preview": t.preview,
                "unread": t.unread,
                "last_activity": t.last_activity,
            })
        })
        .collect();
    Ok(Value::Array(rows))
}

async fn read_thread(engine: &EngineHandle, a: ReadThread) -> Result<Value, String> {
    let thread = gmail_thread(&a.thread)?;
    let n = limit(a.limit);
    let messages = engine
        .query(move |s| s.messages(&thread, None, n))
        .await
        .map_err(|e| e.to_string())?;
    let rows: Vec<Value> = messages
        .iter()
        .map(|m| {
            json!({
                "from": if m.from_me { "me" } else { m.sender_name.as_str() },
                "sent_at": m.sent_at,
                "text": m.text,
            })
        })
        .collect();
    Ok(Value::Array(rows))
}

async fn send_email(engine: &EngineHandle, a: SendEmail) -> Result<Value, String> {
    nonempty(&a.body)?;
    let to: Vec<String> = a.to.iter().map(|t| t.trim().to_owned()).filter(|t| t.contains('@')).collect();
    if to.is_empty() {
        return Err("send_email needs at least one email address in \"to\"".into());
    }
    let accounts = engine.accounts().await.map_err(|e| e.to_string())?;
    let mut gmail = accounts.iter().filter(|acc| acc.channel == Channel::Email);
    let account = match a.from.as_deref().map(str::trim) {
        Some(from) if !from.is_empty() => gmail.find(|acc| acc.handle.eq_ignore_ascii_case(from) || acc.id.who().eq_ignore_ascii_case(from)),
        _ => gmail.next(),
    }
    .ok_or("No Gmail account is signed in that matches")?;
    let thread = engine
        .start_conversation(&account.id, &to)
        .await
        .map_err(|e| e.to_string())?;
    let id = engine.send(&thread, &a.body, None).await.map_err(|e| e.to_string())?;
    Ok(json!({ "queued": id.0, "thread": thread.0, "from": account.handle }))
}

/// A thread id from the model, checked to belong to a Gmail account.
fn gmail_thread(id: &str) -> Result<ThreadId, String> {
    let thread = ThreadId(id.trim().to_owned());
    match thread.split() {
        Some((account, _)) if is_gmail(&account) => Ok(thread),
        _ => Err(format!("{id:?} is not a Gmail thread id; get one from list_threads")),
    }
}

fn is_gmail(account: &AccountId) -> bool {
    account.channel() == Some(Channel::Email)
}

fn nonempty(body: &str) -> Result<(), String> {
    if body.trim().is_empty() { Err("the message is empty".into()) } else { Ok(()) }
}

fn limit(asked: Option<u32>) -> u32 {
    asked.unwrap_or(DEFAULT_LIMIT).clamp(1, MAX_LIMIT)
}
