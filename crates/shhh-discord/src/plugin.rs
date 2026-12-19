//! Discord as a Shhh plugin: its manifest (`plugin.json` beside this crate's `Cargo.toml`) and
//! the tools it declares there, run against the engine's store and outbox.
//!
//! The connector itself ([`crate::DiscordFactory`]) is what the manifest's `builtin` runtime
//! names; these tools only read what the connector has already synced and queue sends through
//! the same outbox the composer uses, so a send from a tool behaves exactly like one the person
//! typed (one attempt, never retried).

use serde_json::{Value, json};
use shhh_core::model::MessageStatus;
use shhh_core::{Channel, Part, ThreadId};
use shhh_plugin::Manifest;
use shhh_sync::{EngineHandle, InboxQuery};

/// How long `send_message` waits to hear whether Discord took the message.
const SEND_WAIT: std::time::Duration = std::time::Duration::from_secs(10);

/// The plugin's `plugin.json`, as shipped.
pub const MANIFEST: &str = include_str!("../plugin.json");

/// The parsed manifest, with this build's version.
pub fn manifest() -> Manifest {
    // Checked in the repo and parsed on first run; a bad one is caught there.
    let mut m = Manifest::from_json(MANIFEST).expect("shhh-discord plugin.json");
    m.version = env!("CARGO_PKG_VERSION").into();
    m
}

/// Why a tool call failed, in words the model can pass on. One pointer, so `Result`s stay small.
#[derive(Debug)]
pub struct ToolError(Box<ToolErrorInner>);

#[derive(Debug)]
struct ToolErrorInner {
    message: Box<str>,
}

impl ToolError {
    #[cold]
    #[inline(never)]
    fn new(message: impl Into<Box<str>>) -> Self {
        ToolError(Box::new(ToolErrorInner { message: message.into() }))
    }

    pub fn message(&self) -> &str {
        &self.0.message
    }
}

impl std::fmt::Display for ToolError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0.message)
    }
}

impl std::error::Error for ToolError {}

impl From<&str> for ToolError {
    fn from(message: &str) -> Self {
        ToolError::new(message)
    }
}

impl From<String> for ToolError {
    fn from(message: String) -> Self {
        ToolError::new(message)
    }
}

impl From<shhh_sync::EngineError> for ToolError {
    fn from(e: shhh_sync::EngineError) -> Self {
        ToolError::new(e.to_string())
    }
}

impl From<shhh_sync::StoreError> for ToolError {
    fn from(e: shhh_sync::StoreError) -> Self {
        ToolError::new(e.to_string())
    }
}

type Out<T> = Result<T, ToolError>;

#[cfg(target_pointer_width = "64")]
const _: () = assert!(std::mem::size_of::<Out<Box<Value>>>() == 16);

/// Runs one of the tools the manifest declares. `input` is the call's JSON arguments.
pub async fn call(engine: &EngineHandle, tool: &str, input: &Value) -> Out<Box<Value>> {
    let out = match tool {
        "list_conversations" => list(engine, input).await,
        "read_conversation" => read(engine, input).await,
        "search_messages" => search(engine, input).await,
        "send_message" => send(engine, input).await,
        _ if shhh_sync::thread_tools::NAMES.contains(&tool) => {
            let id = resolve(engine, input).await?;
            match shhh_sync::thread_tools::run(engine, &id, tool, input).await {
                Some(answer) => answer.map_err(ToolError::new),
                None => Err(ToolError::new(format!("Discord has no tool called {tool}"))),
            }
        }
        _ => Err(ToolError::new(format!("Discord has no tool called {tool}"))),
    };
    out.map(Box::new)
}

fn text<'a>(input: &'a Value, key: &str) -> Option<&'a str> {
    input.get(key).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty())
}

fn limit(input: &Value, default: u32, max: u32) -> u32 {
    input.get("limit").and_then(Value::as_u64).map_or(default, |n| n.clamp(1, max as u64) as u32)
}

async fn list(engine: &EngineHandle, input: &Value) -> Out<Value> {
    let q = InboxQuery {
        unread_only: input.get("unread").and_then(Value::as_bool).unwrap_or(false),
        archived: Some(false),
        channel: Some(Channel::Discord),
        text: text(input, "text").unwrap_or_default().to_owned(),
        limit: limit(input, 20, 100),
        ..Default::default()
    };
    let rows = engine.query(move |s| s.inbox(&q)).await?;
    Ok(json!(rows
        .iter()
        .map(|t| json!({
            "id": t.id.as_str(), "name": t.title, "kind": t.kind.key(), "unread": t.unread,
            "last_activity": t.last_activity, "last_message": t.preview, "last_from_me": t.preview_from_me,
        }))
        .collect::<Vec<_>>()))
}

/// Finds the conversation a tool call means: its id, or else the one DM or group DM whose name
/// matches (exactly first, then by substring). Several matches is an error that names them, so
/// the model asks instead of guessing who to message.
async fn resolve(engine: &EngineHandle, input: &Value) -> Out<ThreadId> {
    let want = text(input, "conversation").ok_or("say which conversation")?.to_owned();
    let id = ThreadId(want.clone());
    let by_id = engine.query(move |s| s.thread(&id)).await?;
    if let Some(t) = by_id.filter(|t| t.channel == Channel::Discord) {
        return Ok(t.id);
    }
    let q = InboxQuery { channel: Some(Channel::Discord), limit: 500, ..Default::default() };
    let rows = engine.query(move |s| s.inbox(&q)).await?;
    let lower = want.to_lowercase();
    let mut exact = Vec::new();
    let mut partial = Vec::new();
    for t in &rows {
        let title = t.title.to_lowercase();
        if title == lower {
            exact.push(t);
        } else if title.contains(&lower) {
            partial.push(t);
        }
    }
    let found = if exact.is_empty() { partial } else { exact };
    match found.as_slice() {
        [one] => Ok(one.id.clone()),
        [] => Err(ToolError::new(format!("no Discord conversation with {want}"))),
        many => {
            let names: Vec<&str> = many.iter().take(5).map(|t| t.title.as_str()).collect();
            Err(ToolError::new(format!("more than one Discord conversation matches {want}: {}", names.join(", "))))
        }
    }
}

async fn read(engine: &EngineHandle, input: &Value) -> Out<Value> {
    let id = resolve(engine, input).await?;
    let n = limit(input, 30, 200);
    let tid = id.clone();
    let (summary, people, msgs) = engine
        .query(move |s| (s.thread(&tid), s.participants(&tid), s.messages(&tid, None, n)))
        .await;
    let summary = summary?.ok_or("that conversation is gone")?;
    let messages: Vec<Value> = msgs
        ?
        .iter()
        .map(|m| {
            let files: Vec<&str> = m
                .parts
                .iter()
                .filter_map(|p| match p {
                    Part::Attachment { name, .. } => Some(name.as_str()),
                    _ => None,
                })
                .collect();
            let mut row = json!({
                "id": m.remote_id, "from": if m.from_me { "Me" } else { m.sender_name.as_str() },
                "sent_at": m.sent_at, "text": m.text, "files": files, "reply_to": m.reply_to,
            });
            if !m.reactions.is_empty() {
                row["reactions"] = json!(m.reactions.iter().map(|r| json!({ "emoji": r.emoji, "count": r.by.len() })).collect::<Vec<_>>());
            }
            if m.edited_at.is_some() {
                row["edited"] = json!(true);
            }
            if let MessageStatus::Failed(why) = &m.status {
                row["failed"] = json!(why);
                row["local_id"] = json!(m.local_id);
            }
            row
        })
        .collect();
    if input.get("mark_read").and_then(Value::as_bool).unwrap_or(false) {
        engine.mark_read(&id).await?;
    }
    Ok(json!({
        "id": summary.id.as_str(), "name": summary.title, "unread": summary.unread,
        "people": people.unwrap_or_default().iter().filter(|p| !p.is_me).map(|p| &p.name).collect::<Vec<_>>(),
        "messages": messages,
    }))
}

async fn search(engine: &EngineHandle, input: &Value) -> Out<Value> {
    let query = text(input, "query").ok_or("say what to look for")?.to_owned();
    let n = limit(input, 10, 50);
    // The store searches every network; ask for more so enough are Discord's after filtering.
    let hits = engine.query(move |s| s.search(&query, n.saturating_mul(4))).await?;
    Ok(json!(hits
        .iter()
        .filter(|h| h.channel == Channel::Discord)
        .take(n as usize)
        .map(|h| json!({
            "conversation": h.thread.as_str(), "name": h.thread_title, "from": if h.from_me { "Me" } else { h.sender_name.as_str() },
            "sent_at": h.sent_at, "snippet": h.snippet,
        }))
        .collect::<Vec<_>>()))
}

async fn send(engine: &EngineHandle, input: &Value) -> Out<Value> {
    let files = shhh_sync::thread_tools::files(input).map_err(ToolError::new)?;
    let body = text(input, "text").unwrap_or_default();
    if body.is_empty() && files.is_empty() {
        return Err("nothing to send".into());
    }
    let id = resolve(engine, input).await?;
    // Listen before queueing, so the outbox's answer can't slip past.
    let mut changes = engine.subscribe();
    let sent = engine.send_with_attachments(&id, body, text(input, "reply_to"), files).await?;
    // The message's own id changes once Discord assigns one, so follow it by its outbox id.
    let local = engine.query(move |s| s.message(&sent).ok().flatten().and_then(|m| m.local_id)).await;
    let status = match local {
        // The outbox sends it once. Each committed change wakes the check; give up waiting
        // (not sending) after a short while and report it as still going.
        Some(local) => {
            let settled = async {
                loop {
                    let l = local.clone();
                    let now = engine.query(move |s| s.message_by_local(&l).ok().flatten().map(|m| m.status)).await;
                    match now {
                        Some(MessageStatus::Pending) | None => {}
                        Some(done) => return done,
                    }
                    if let Err(tokio::sync::broadcast::error::RecvError::Closed) = changes.recv().await {
                        return MessageStatus::Pending;
                    }
                }
            };
            tokio::time::timeout(SEND_WAIT, settled).await.unwrap_or(MessageStatus::Pending)
        }
        None => MessageStatus::Pending,
    };
    match status {
        MessageStatus::Failed(why) => Err(ToolError::new(format!("Not sent on Discord: {why}"))),
        s => Ok(json!({ "conversation": id.as_str(), "status": s.key() })),
    }
}
