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
use shhh_core::model::MessageStatus;
use shhh_core::{Action, Channel, Part, ThreadId};
use shhh_plugin::Manifest;
use shhh_sync::{EngineHandle, InboxQuery};

/// The plugin's `plugin.json`, as shipped.
pub const MANIFEST: &str = include_str!("../plugin.json");

/// The connector name `plugin.json` gives under `runtime.connector`.
pub const CONNECTOR: &str = "gmail";

const DEFAULT_LIMIT: u32 = 10;
const MAX_LIMIT: u32 = 500;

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

/// The tools `plugin.json` declares that are Gmail's own. The rest are the ones every
/// messaging plugin has ([`shhh_sync::thread_tools`]).
#[derive(Clone, Copy)]
enum Tool {
    ListThreads,
    ReadThread,
    SearchMail,
    Reply,
    SendEmail,
    Forward,
    MarkRead,
    Star,
    Trash,
    Spam,
    Label,
}

impl Tool {
    fn from_name(name: &str) -> Option<Tool> {
        Some(match name {
            "list_threads" => Tool::ListThreads,
            "read_thread" => Tool::ReadThread,
            "search_mail" => Tool::SearchMail,
            "reply" => Tool::Reply,
            "send_email" => Tool::SendEmail,
            "forward" => Tool::Forward,
            "mark_read" => Tool::MarkRead,
            "star" => Tool::Star,
            "trash" => Tool::Trash,
            "spam" => Tool::Spam,
            "label" => Tool::Label,
            _ => return None,
        })
    }
}

#[derive(Deserialize)]
struct ListThreads {
    #[serde(default)]
    unread_only: bool,
    #[serde(default)]
    archived: bool,
    #[serde(default)]
    text: String,
    limit: Option<u32>,
}

#[derive(Deserialize)]
struct ReadThread {
    thread: String,
    limit: Option<u32>,
    #[serde(default)]
    mark_read: bool,
}

#[derive(Deserialize)]
struct Search {
    query: String,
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
    #[serde(default)]
    subject: String,
    body: String,
    #[serde(default)]
    cc: Vec<String>,
    #[serde(default)]
    bcc: Vec<String>,
    from: Option<String>,
}

#[derive(Deserialize)]
struct Forward {
    thread: String,
    message: Option<String>,
    to: Vec<String>,
    #[serde(default)]
    note: String,
}

#[derive(Deserialize)]
struct ThreadOnly {
    thread: String,
}

#[derive(Deserialize)]
struct Flag {
    thread: String,
    #[serde(alias = "starred", alias = "trashed", alias = "spam")]
    on: Option<bool>,
}

#[derive(Deserialize)]
struct Labels {
    thread: String,
    #[serde(default)]
    add: Vec<String>,
    #[serde(default)]
    remove: Vec<String>,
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
    id: &'a str,
    from: &'a str,
    sent_at: u64,
    text: &'a str,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    attachments: Vec<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    failed: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    local_id: Option<&'a str>,
}

#[derive(Serialize)]
struct ReadOut<'a> {
    thread: &'a str,
    subject: &'a str,
    people: Vec<&'a str>,
    messages: Vec<MessageRow<'a>>,
}

#[derive(Serialize)]
struct Hit<'a> {
    thread: &'a str,
    subject: &'a str,
    from: &'a str,
    sent_at: u64,
    snippet: &'a str,
}

#[derive(Serialize)]
struct Queued<'a> {
    queued: &'a str,
    thread: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    from: Option<&'a str>,
}

#[derive(Serialize)]
struct Done<'a> {
    thread: &'a str,
    done: &'a str,
}

/// Runs one of Gmail's tools. `input` is the call's JSON arguments, shaped by the tool's schema
/// in `plugin.json`; the result is JSON for the model.
pub async fn call(engine: &EngineHandle, tool: &str, input: &Value) -> Out {
    let Some(which) = Tool::from_name(tool) else {
        return common(engine, tool, input).await;
    };
    match which {
        Tool::ListThreads => list_threads(engine, args(tool, input)?).await,
        Tool::ReadThread => read_thread(engine, args(tool, input)?).await,
        Tool::SearchMail => search_mail(engine, args(tool, input)?).await,
        Tool::Reply => reply(engine, args(tool, input)?, files(input)?).await,
        Tool::SendEmail => send_email(engine, args(tool, input)?, files(input)?).await,
        Tool::Forward => Box::pin(forward(engine, args(tool, input)?)).await,
        Tool::MarkRead => mark_read(engine, args(tool, input)?).await,
        Tool::Star => flag(engine, args(tool, input)?, Action::Star, "starred", "unstarred").await,
        Tool::Trash => flag(engine, args(tool, input)?, Action::Trash, "trashed", "restored").await,
        Tool::Spam => flag(engine, args(tool, input)?, Action::Spam, "reported as spam", "moved to the inbox").await,
        Tool::Label => label(engine, args(tool, input)?).await,
    }
}

/// A tool every messaging plugin has, on the thread `input` names.
async fn common(engine: &EngineHandle, tool: &str, input: &Value) -> Out {
    let unknown = || ToolError::new(format_args!("Gmail has no tool named {tool:?}"));
    // Gmail has no reactions or edits; deleting is the trash's job.
    if matches!(tool, "react" | "edit_message" | "delete_message") {
        return Err(unknown());
    }
    let thread = gmail_thread(input.get("thread").and_then(Value::as_str).unwrap_or_default())?;
    match shhh_sync::thread_tools::run(engine, &thread, tool, input).await {
        Some(answer) => out(&answer.map_err(ToolError::new)?),
        None => Err(unknown()),
    }
}

fn args<'de, T: Deserialize<'de>>(tool: &str, input: &'de Value) -> Result<T, ToolError> {
    T::deserialize(input).map_err(|e| ToolError::new(format_args!("{tool}: {e}")))
}

fn files(input: &Value) -> Result<Vec<shhh_core::connector::OutgoingAttachment>, ToolError> {
    shhh_sync::thread_tools::files(input).map_err(ToolError::new)
}

fn out(value: &impl Serialize) -> Out {
    serde_json::value::to_raw_value(value).map_err(ToolError::new)
}

async fn list_threads(engine: &EngineHandle, a: ListThreads) -> Out {
    let q = InboxQuery {
        unread_only: a.unread_only,
        archived: Some(a.archived),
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
    let t = thread.clone();
    let (summary, people, messages) = engine
        .query(move |s| (s.thread(&t), s.participants(&t), s.messages(&t, None, n)))
        .await;
    let summary = summary.map_err(ToolError::new)?.ok_or_else(|| ToolError::new("that thread is gone"))?;
    let people = people.unwrap_or_default();
    let messages = messages.map_err(ToolError::new)?;
    let rows: Vec<MessageRow<'_>> = messages
        .iter()
        .map(|m| {
            let failed = match &m.status {
                MessageStatus::Failed(why) => Some(why.as_str()),
                _ => None,
            };
            MessageRow {
                id: &m.remote_id,
                from: if m.from_me { "me" } else { &m.sender_name },
                sent_at: m.sent_at,
                text: &m.text,
                attachments: m
                    .parts
                    .iter()
                    .filter_map(|p| match p {
                        Part::Attachment { name, .. } => Some(name.as_str()),
                        _ => None,
                    })
                    .collect(),
                failed,
                local_id: failed.and(m.local_id.as_deref()),
            }
        })
        .collect();
    if a.mark_read {
        engine.mark_read(&thread).await.map_err(ToolError::new)?;
    }
    out(&ReadOut {
        thread: thread.as_str(),
        subject: &summary.title,
        people: people.iter().filter(|p| !p.is_me).map(|p| p.handle.as_deref().unwrap_or(&p.name)).collect(),
        messages: rows,
    })
}

async fn search_mail(engine: &EngineHandle, a: Search) -> Out {
    let n = limit(a.limit);
    // The store searches every network; ask for more so enough are mail after filtering.
    let hits = engine
        .query(move |s| s.search(&a.query, n.saturating_mul(4)))
        .await
        .map_err(ToolError::new)?;
    let rows: Vec<Hit<'_>> = hits
        .iter()
        .filter(|h| h.channel == Channel::Email)
        .take(n as usize)
        .map(|h| Hit {
            thread: h.thread.as_str(),
            subject: &h.thread_title,
            from: if h.from_me { "me" } else { &h.sender_name },
            sent_at: h.sent_at,
            snippet: &h.snippet,
        })
        .collect();
    out(&rows)
}

async fn reply(engine: &EngineHandle, a: Reply, files: Vec<shhh_core::connector::OutgoingAttachment>) -> Out {
    let thread = gmail_thread(&a.thread)?;
    if files.is_empty() {
        nonempty(&a.body)?;
    }
    let id = engine.send_with_attachments(&thread, &a.body, None, files).await.map_err(ToolError::new)?;
    out(&Queued { queued: &id.0, thread: thread.as_str(), from: None })
}

/// Addresses from the model, trimmed, with anything that isn't one dropped.
fn addresses(list: &[String]) -> impl Iterator<Item = &str> {
    list.iter().map(|t| t.trim()).filter(|t| t.contains('@'))
}

async fn send_email(engine: &EngineHandle, a: SendEmail, files: Vec<shhh_core::connector::OutgoingAttachment>) -> Out {
    if files.is_empty() {
        nonempty(&a.body)?;
    }
    // Cc and Bcc ride along as `cc:` / `bcc:` recipients, which the connector puts in place.
    let mut to: Vec<String> = addresses(&a.to).map(str::to_owned).collect();
    if to.is_empty() {
        return Err(ToolError::new("send_email needs at least one email address in \"to\""));
    }
    to.extend(addresses(&a.cc).map(|c| format!("cc:{c}")));
    to.extend(addresses(&a.bcc).map(|b| format!("bcc:{b}")));
    let account = account(engine, a.from.as_deref()).await?;
    let subject = Some(a.subject.trim()).filter(|s| !s.is_empty());
    let thread = engine.start_conversation_titled(&account.id, &to, subject).await.map_err(ToolError::new)?;
    let id = engine.send_with_attachments(&thread, &a.body, None, files).await.map_err(ToolError::new)?;
    out(&Queued { queued: &id.0, thread: thread.as_str(), from: Some(&account.handle) })
}

/// The signed-in Gmail account `from` names (an address), or the first one.
async fn account(engine: &EngineHandle, from: Option<&str>) -> Result<shhh_core::model::Account, ToolError> {
    let accounts = engine.accounts().await.map_err(ToolError::new)?;
    let mut gmail = accounts.into_iter().filter(|acc| acc.channel == Channel::Email);
    match from.map(str::trim).filter(|f| !f.is_empty()) {
        Some(f) => gmail.find(|acc| acc.handle.eq_ignore_ascii_case(f) || acc.id.who().eq_ignore_ascii_case(f)),
        None => gmail.next(),
    }
    .ok_or_else(|| ToolError::new("No signed-in Gmail account matches"))
}

/// A new email to `to` carrying one message of a thread: its text quoted under the usual
/// header, and its attachments.
async fn forward(engine: &EngineHandle, a: Forward) -> Out {
    let thread = gmail_thread(&a.thread)?;
    let to: Vec<String> = addresses(&a.to).map(str::to_owned).collect();
    if to.is_empty() {
        return Err(ToolError::new("forward needs at least one email address in \"to\""));
    }
    let t = thread.clone();
    let (summary, messages) = engine.query(move |s| (s.thread(&t), s.messages(&t, None, MAX_LIMIT))).await;
    let subject = summary.map_err(ToolError::new)?.map(|s| s.title).unwrap_or_default();
    let messages = messages.map_err(ToolError::new)?;
    let wanted = a.message.as_deref().map(str::trim).filter(|m| !m.is_empty());
    let m = match wanted {
        Some(id) => messages.iter().find(|m| m.remote_id == id),
        None => messages.last(),
    }
    .ok_or_else(|| ToolError::new("no such message in that thread"))?;
    let mut files = Vec::new();
    let folder = std::env::temp_dir().join("shhh-forward").join(&m.remote_id);
    for p in &m.parts {
        let Part::Attachment { remote, name, mime, .. } = p else { continue };
        let bytes = engine.attachment(&thread, remote).await.map_err(ToolError::new)?;
        std::fs::create_dir_all(&folder).map_err(ToolError::new)?;
        let path = folder.join(name.replace(['/', '\\'], "_"));
        std::fs::write(&path, bytes).map_err(ToolError::new)?;
        files.push(shhh_core::connector::OutgoingAttachment { name: name.clone(), mime: mime.clone(), path: path.display().to_string() });
    }
    let from = if m.from_me { "me" } else { m.sender_name.as_str() };
    let body = format!(
        "{}\n\n---------- Forwarded message ---------\nFrom: {from}\nSubject: {subject}\n\n{}",
        a.note.trim(),
        m.text
    );
    let (account, _) = thread.split().ok_or_else(|| ToolError::new("not a Gmail thread"))?;
    let title = if subject.to_ascii_lowercase().starts_with("fwd:") { subject.clone() } else { format!("Fwd: {subject}") };
    let new = engine.start_conversation_titled(&account, &to, Some(&title)).await.map_err(ToolError::new)?;
    let id = engine.send_with_attachments(&new, body.trim_start(), None, files).await.map_err(ToolError::new)?;
    out(&Queued { queued: &id.0, thread: new.as_str(), from: None })
}

async fn mark_read(engine: &EngineHandle, a: ThreadOnly) -> Out {
    let thread = gmail_thread(&a.thread)?;
    engine.mark_read(&thread).await.map_err(ToolError::new)?;
    out(&Done { thread: thread.as_str(), done: "read" })
}

/// Star, trash or spam: one label change on the thread in Gmail.
async fn flag(engine: &EngineHandle, a: Flag, action: fn(bool) -> Action, yes: &str, no: &str) -> Out {
    let thread = gmail_thread(&a.thread)?;
    let on = a.on.unwrap_or(true);
    engine.act(&thread, &action(on)).await.map_err(ToolError::new)?;
    if action(on) == Action::Trash(true) || action(on) == Action::Spam(true) {
        // Gone from the inbox in Gmail; out of it here too, at once.
        engine.set_archived(&thread, true).await.map_err(ToolError::new)?;
    }
    out(&Done { thread: thread.as_str(), done: if on { yes } else { no } })
}

async fn label(engine: &EngineHandle, a: Labels) -> Out {
    let thread = gmail_thread(&a.thread)?;
    if a.add.is_empty() && a.remove.is_empty() {
        return Err(ToolError::new("say which labels to add or remove"));
    }
    engine.act(&thread, &Action::Labels { add: a.add, remove: a.remove }).await.map_err(ToolError::new)?;
    out(&Done { thread: thread.as_str(), done: "labelled" })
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
