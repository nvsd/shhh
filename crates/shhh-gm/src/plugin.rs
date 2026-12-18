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

use serde::Deserialize;
use serde_json::{Value, json};
use shhh_core::model::{Account, AccountState, MessageStatus};
use shhh_core::{Channel, ThreadId};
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

/// Runs one of the plugin's tools with the input the model or a voice intent gave it.
pub async fn call(engine: &EngineHandle, tool: &str, input: Value) -> Result<Value, String> {
    match tool {
        "list_texts" => list(engine, parse(input)?).await,
        "read_texts" => read(engine, parse(input)?).await,
        "search_texts" => search(engine, parse(input)?).await,
        "send_text" => send(engine, parse(input)?).await,
        _ => Err(unknown_tool(tool)),
    }
}

#[cold]
#[inline(never)]
fn unknown_tool(tool: &str) -> String {
    format!("Google Messages has no tool named {tool:?}")
}

fn parse<T: for<'de> Deserialize<'de>>(input: Value) -> Result<T, String> {
    // A tool without arguments may be called with `null`.
    let input = if input.is_null() { json!({}) } else { input };
    serde_json::from_value(input).map_err(|e| format!("bad input: {e}"))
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

async fn list(engine: &EngineHandle, input: ListInput) -> Result<Value, String> {
    let q = InboxQuery {
        unread_only: input.unread_only,
        archived: Some(false),
        limit: clamp(input.limit, 10, 50),
        ..InboxQuery::default()
    };
    let threads = inbox(engine, q).await?;
    let rows: Vec<Value> = threads
        .into_iter()
        .map(|t| {
            json!({
                "conversation": t.id.0,
                "with": t.title,
                "line": line(t.channel),
                "unread": t.unread,
                "last_activity": t.last_activity,
                "last_text": t.preview,
                "last_from_me": t.preview_from_me,
            })
        })
        .collect();
    Ok(json!({ "conversations": rows }))
}

/// Which line a conversation is on: Google Fi texts arrive through the same pairing.
fn line(channel: Channel) -> &'static str {
    if channel == Channel::GoogleFi { "google fi" } else { "google messages" }
}

/// The inbox across every Google Messages account, newest first. Threads are labelled by line
/// (Google Messages or Google Fi), so they're picked by account rather than by channel.
async fn inbox(engine: &EngineHandle, q: InboxQuery) -> Result<Vec<ThreadSummary>, String> {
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
    let mut threads = threads.map_err(|e| e.to_string())?;
    threads.sort_by_key(|t| std::cmp::Reverse(t.last_activity));
    threads.truncate(limit);
    Ok(threads)
}

/// Every Google Messages account (usually one phone).
async fn accounts(engine: &EngineHandle) -> Result<Vec<Account>, String> {
    let mut accounts = engine.accounts().await.map_err(|e| e.to_string())?;
    accounts.retain(|a| a.channel == Channel::GoogleMessages);
    Ok(accounts)
}

fn is_texts(thread: &ThreadId) -> bool {
    thread.split().and_then(|(a, _)| a.channel()) == Some(Channel::GoogleMessages)
}

// ---- read_texts ----------------------------------------------------------------------------

#[derive(Deserialize)]
struct ReadInput {
    conversation: String,
    limit: Option<u32>,
}

async fn read(engine: &EngineHandle, input: ReadInput) -> Result<Value, String> {
    let thread = match find(engine, &input.conversation).await? {
        Found::One(t) => t,
        Found::None => return Err(no_conversation(&input.conversation)),
        Found::Many(names) => return Err(ambiguous(&input.conversation, &names)),
    };
    let limit = clamp(input.limit, 20, 100);
    let id = thread.clone();
    let messages = engine
        .query(move |s| s.messages(&id, None, limit))
        .await
        .map_err(|e| e.to_string())?;
    let rows: Vec<Value> = messages
        .into_iter()
        .map(|m| {
            json!({
                "from": if m.from_me { "me" } else { m.sender_name.as_str() },
                "sent_at": m.sent_at,
                "text": m.text,
                "status": status(&m.status),
            })
        })
        .collect();
    Ok(json!({ "conversation": thread.0, "texts": rows }))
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
struct SearchInput {
    query: String,
    limit: Option<u32>,
}

async fn search(engine: &EngineHandle, input: SearchInput) -> Result<Value, String> {
    let limit = clamp(input.limit, 10, 50);
    // The store searches every network; ask for more so enough are texts after filtering.
    let query = input.query;
    let hits = engine
        .query(move |s| s.search(&query, limit.saturating_mul(4)))
        .await
        .map_err(|e| e.to_string())?;
    let rows: Vec<Value> = hits
        .into_iter()
        .filter(|h| is_texts(&h.thread))
        .take(limit as usize)
        .map(|h| {
            json!({
                "conversation": h.thread.0,
                "with": h.thread_title,
                "line": line(h.channel),
                "from": if h.from_me { "me" } else { h.sender_name.as_str() },
                "sent_at": h.sent_at,
                "snippet": h.snippet,
            })
        })
        .collect();
    Ok(json!({ "matches": rows }))
}

// ---- send_text -----------------------------------------------------------------------------

#[derive(Deserialize)]
struct SendInput {
    to: String,
    text: String,
}

async fn send(engine: &EngineHandle, input: SendInput) -> Result<Value, String> {
    if input.text.trim().is_empty() {
        return Err("there's no text to send".into());
    }
    let thread = match find(engine, &input.to).await? {
        Found::One(t) => t,
        Found::Many(names) => return Err(ambiguous(&input.to, &names)),
        Found::None if is_phone_number(&input.to) => {
            let account = account(engine).await?;
            engine
                .start_conversation(&account.id, std::slice::from_ref(&input.to))
                .await
                .map_err(|e| e.to_string())?
        }
        Found::None => return Err(no_conversation(&input.to)),
    };
    let message = engine.send(&thread, &input.text, None).await.map_err(|e| e.to_string())?;
    // Queued: the outbox sends it, and retries while the phone is offline.
    Ok(json!({ "conversation": thread.0, "message": message.0, "status": "sending" }))
}

/// The Google Messages account to start a new conversation on: the one that's connected, else
/// the first one.
async fn account(engine: &EngineHandle) -> Result<Account, String> {
    let mut texts = accounts(engine).await?.into_iter();
    let first = texts.next().ok_or("Google Messages isn't paired with a phone yet")?;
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
async fn find(engine: &EngineHandle, wanted: &str) -> Result<Found, String> {
    let wanted = wanted.trim();
    if wanted.is_empty() {
        return Ok(Found::None);
    }
    let as_id = ThreadId(wanted.to_owned());
    if is_texts(&as_id) {
        let exists = engine
            .query(move |s| s.thread(&as_id).map(|t| t.map(|t| t.id)))
            .await
            .map_err(|e| e.to_string())?;
        return Ok(exists.map_or(Found::None, Found::One));
    }
    let q = InboxQuery {
        archived: None,
        text: wanted.to_owned(),
        limit: 50,
        ..InboxQuery::default()
    };
    let threads = inbox(engine, q).await?;
    let lower = wanted.to_lowercase();
    if let Some(t) = threads.iter().find(|t| t.title.to_lowercase() == lower) {
        return Ok(Found::One(t.id.clone()));
    }
    // The inbox query also matches message text; only names count here.
    let mut named: Vec<_> = threads
        .into_iter()
        .filter(|t| t.title.to_lowercase().contains(&lower))
        .collect();
    Ok(match named.len() {
        0 => Found::None,
        1 => Found::One(named.swap_remove(0).id),
        _ => Found::Many(named.into_iter().take(5).map(|t| t.title).collect()),
    })
}

#[cold]
#[inline(never)]
fn no_conversation(wanted: &str) -> String {
    format!("no Google Messages conversation with {wanted:?}")
}

#[cold]
#[inline(never)]
fn ambiguous(wanted: &str, names: &[String]) -> String {
    format!("more than one conversation fits {wanted:?}: {}", names.join(", "))
}
