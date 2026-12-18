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

/// The plugin's `plugin.json`, as shipped.
pub const MANIFEST: &str = include_str!("../plugin.json");

/// The parsed manifest, with this build's version.
pub fn manifest() -> Manifest {
    // Checked in the repo and parsed on first run; a bad one is caught there.
    let mut m = Manifest::from_json(MANIFEST).expect("shhh-discord plugin.json");
    m.version = env!("CARGO_PKG_VERSION").into();
    m
}

/// Runs one of the tools the manifest declares. `input` is the call's JSON arguments.
pub async fn call(engine: &EngineHandle, tool: &str, input: &Value) -> Result<Value, String> {
    match tool {
        "list_conversations" => list(engine, input).await,
        "read_conversation" => read(engine, input).await,
        "send_message" => send(engine, input).await,
        _ => Err(unknown_tool(tool)),
    }
}

#[cold]
#[inline(never)]
fn unknown_tool(tool: &str) -> String {
    format!("Discord has no tool called {tool}")
}

fn text<'a>(input: &'a Value, key: &str) -> Option<&'a str> {
    input.get(key).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty())
}

fn limit(input: &Value, default: u32, max: u32) -> u32 {
    input.get("limit").and_then(Value::as_u64).map_or(default, |n| n.clamp(1, max as u64) as u32)
}

async fn list(engine: &EngineHandle, input: &Value) -> Result<Value, String> {
    let q = InboxQuery {
        unread_only: input.get("unread").and_then(Value::as_bool).unwrap_or(false),
        archived: Some(false),
        channel: Some(Channel::Discord),
        text: text(input, "text").unwrap_or_default().to_owned(),
        limit: limit(input, 20, 100),
        ..Default::default()
    };
    let rows = engine.query(move |s| s.inbox(&q)).await.map_err(|e| e.to_string())?;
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
async fn resolve(engine: &EngineHandle, input: &Value) -> Result<ThreadId, String> {
    let want = text(input, "conversation").ok_or("say which conversation")?.to_owned();
    let id = ThreadId(want.clone());
    let by_id = engine.query(move |s| s.thread(&id)).await.map_err(|e| e.to_string())?;
    if let Some(t) = by_id.filter(|t| t.channel == Channel::Discord) {
        return Ok(t.id);
    }
    let q = InboxQuery { channel: Some(Channel::Discord), limit: 500, ..Default::default() };
    let rows = engine.query(move |s| s.inbox(&q)).await.map_err(|e| e.to_string())?;
    let lower = want.to_lowercase();
    let exact: Vec<_> = rows.iter().filter(|t| t.title.to_lowercase() == lower).collect();
    let found = if exact.is_empty() {
        rows.iter().filter(|t| t.title.to_lowercase().contains(&lower)).collect()
    } else {
        exact
    };
    match found.as_slice() {
        [one] => Ok(one.id.clone()),
        [] => Err(format!("no Discord conversation with {want}")),
        many => {
            let names: Vec<&str> = many.iter().take(5).map(|t| t.title.as_str()).collect();
            Err(format!("more than one Discord conversation matches {want}: {}", names.join(", ")))
        }
    }
}

async fn read(engine: &EngineHandle, input: &Value) -> Result<Value, String> {
    let id = resolve(engine, input).await?;
    let n = limit(input, 30, 200);
    let tid = id.clone();
    let (summary, people, msgs) = engine
        .query(move |s| (s.thread(&tid), s.participants(&tid), s.messages(&tid, None, n)))
        .await;
    let summary = summary.map_err(|e| e.to_string())?.ok_or("that conversation is gone")?;
    let messages: Vec<Value> = msgs
        .map_err(|e| e.to_string())?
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
            json!({
                "id": m.remote_id, "from": if m.from_me { "Me" } else { m.sender_name.as_str() },
                "sent_at": m.sent_at, "text": m.text, "files": files, "reply_to": m.reply_to,
            })
        })
        .collect();
    if input.get("mark_read").and_then(Value::as_bool).unwrap_or(false) {
        engine.mark_read(&id).await.map_err(|e| e.to_string())?;
    }
    Ok(json!({
        "id": summary.id.as_str(), "name": summary.title, "unread": summary.unread,
        "people": people.unwrap_or_default().iter().filter(|p| !p.is_me).map(|p| &p.name).collect::<Vec<_>>(),
        "messages": messages,
    }))
}

async fn send(engine: &EngineHandle, input: &Value) -> Result<Value, String> {
    let body = text(input, "text").ok_or("nothing to send")?;
    let id = resolve(engine, input).await?;
    let sent = engine.send(&id, body, text(input, "reply_to")).await.map_err(|e| e.to_string())?;
    // The message's own id changes once Discord assigns one, so follow it by its outbox id.
    let local = engine.query(move |s| s.message(&sent).ok().flatten().and_then(|m| m.local_id)).await;
    let Some(local) = local else {
        return Ok(json!({ "conversation": id.as_str(), "status": "pending" }));
    };
    // The outbox sends it once; report where it got to without waiting on the network for long.
    let until = tokio::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        let l = local.clone();
        let status = engine.query(move |s| s.message_by_local(&l).ok().flatten().map(|m| m.status)).await;
        match status {
            Some(MessageStatus::Pending) | None if tokio::time::Instant::now() < until => {
                tokio::time::sleep(std::time::Duration::from_millis(150)).await;
            }
            Some(MessageStatus::Failed(why)) => return Err(format!("Discord didn't take it: {why}")),
            Some(s) => return Ok(json!({ "conversation": id.as_str(), "status": s.key() })),
            None => return Ok(json!({ "conversation": id.as_str(), "status": "pending" })),
        }
    }
}
