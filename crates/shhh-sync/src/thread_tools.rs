//! The tools every messaging plugin has for one conversation, once the plugin has worked out
//! which conversation is meant: read state, archive, mute, pin, older messages, drafts,
//! attachments, failed sends, and the network actions of [`shhh_core::Action`] (react, edit,
//! delete). Discord, Google Messages and Gmail declare these in their own `plugin.json` with the
//! same names and inputs, and hand the call here with [`run`].
//!
//! Local changes (archive, mute, pin) take effect here at once; where the network keeps the same
//! state it is told too, and a network that doesn't is no error. Actions that only make sense
//! on the network (react, edit, delete) fail with the network's own refusal.

use std::path::{Path, PathBuf};

use serde_json::{Value, json};
use shhh_core::connector::OutgoingAttachment;
use shhh_core::model::MessageId;
use shhh_core::{Action, ConnectorError, Part, ThreadId};

use crate::{EngineError, EngineHandle};

/// The tools [`run`] answers, by name.
pub const NAMES: [&str; 13] = [
    "mark_read",
    "mark_unread",
    "archive",
    "mute",
    "pin",
    "load_older",
    "save_draft",
    "save_attachment",
    "retry_send",
    "discard_send",
    "react",
    "edit_message",
    "delete_message",
];

/// Runs common tool `tool` on `thread`. `None` when `tool` isn't one of [`NAMES`].
pub async fn run(engine: &EngineHandle, thread: &ThreadId, tool: &str, input: &Value) -> Option<Result<Value, String>> {
    if !NAMES.contains(&tool) {
        return None;
    }
    Some(Box::pin(run_inner(engine, thread, tool, input)).await)
}

async fn run_inner(engine: &EngineHandle, thread: &ThreadId, tool: &str, input: &Value) -> Result<Value, String> {
    let on = |key: &str| input.get(key).and_then(Value::as_bool).unwrap_or(true);
    let id = thread.as_str();
    match tool {
        "mark_read" => {
            engine.mark_read(thread).await.map_err(text)?;
            Ok(json!({ "conversation": id, "read": true }))
        }
        "mark_unread" => {
            engine.mark_unread(thread).await.map_err(text)?;
            let network = also(engine.act(thread, &Action::MarkUnread).await)?;
            Ok(json!({ "conversation": id, "unread": true, "on_network": network }))
        }
        "archive" => {
            let archived = on("archived");
            engine.set_archived(thread, archived).await.map_err(text)?;
            let network = also(engine.act(thread, &Action::Archive(archived)).await)?;
            Ok(json!({ "conversation": id, "archived": archived, "on_network": network }))
        }
        "mute" => {
            let muted = on("muted");
            engine.set_muted(thread, muted).await.map_err(text)?;
            let network = also(engine.act(thread, &Action::Mute(muted)).await)?;
            Ok(json!({ "conversation": id, "muted": muted, "on_network": network }))
        }
        "pin" => {
            let pinned = on("pinned");
            engine.set_pinned(thread, pinned).await.map_err(text)?;
            Ok(json!({ "conversation": id, "pinned": pinned }))
        }
        "load_older" => {
            let limit = input.get("limit").and_then(Value::as_u64).map_or(50, |n| n.clamp(1, 1000)) as u32;
            let more = engine.backfill(thread, limit).await.map_err(text)?;
            Ok(json!({ "conversation": id, "more": more }))
        }
        "save_draft" => {
            let body = input.get("text").and_then(Value::as_str).unwrap_or_default();
            engine.set_draft(thread, body, false).await.map_err(text)?;
            Ok(json!({ "conversation": id, "draft": body }))
        }
        "save_attachment" => save_attachment(engine, thread, input).await,
        "retry_send" => {
            engine.retry(need(input, "local_id")?).await.map_err(text)?;
            Ok(json!({ "conversation": id, "retrying": true }))
        }
        "discard_send" => {
            engine.discard(need(input, "local_id")?).await.map_err(text)?;
            Ok(json!({ "conversation": id, "discarded": true }))
        }
        "react" => {
            let (message, emoji) = (need(input, "message")?.to_owned(), need(input, "emoji")?.to_owned());
            let remove = input.get("remove").and_then(Value::as_bool).unwrap_or(false);
            let action = if remove { Action::Unreact { message, emoji } } else { Action::React { message, emoji } };
            engine.act(thread, &action).await.map_err(|e| refused(thread, e))?;
            Ok(json!({ "conversation": id, "reacted": !remove }))
        }
        "edit_message" => {
            let action = Action::Edit { message: need(input, "message")?.to_owned(), text: need(input, "text")?.to_owned() };
            engine.act(thread, &action).await.map_err(|e| refused(thread, e))?;
            Ok(json!({ "conversation": id, "edited": true }))
        }
        "delete_message" => {
            let action = Action::Delete { message: need(input, "message")?.to_owned() };
            engine.act(thread, &action).await.map_err(|e| refused(thread, e))?;
            Ok(json!({ "conversation": id, "deleted": true }))
        }
        _ => Err(format!("no tool called {tool}")),
    }
}

/// Whether a network-side follow-up happened: an unsupported action is fine (the change is
/// local), anything else is an error worth reporting.
fn also(r: Result<(), EngineError>) -> Result<bool, String> {
    match r {
        Ok(()) => Ok(true),
        Err(EngineError::Connector(ConnectorError::Unsupported)) => Ok(false),
        Err(e) => Err(format!("Done here, but the network refused it: {e}")),
    }
}

#[cold]
#[inline(never)]
fn refused(thread: &ThreadId, e: EngineError) -> String {
    let network = thread.split().and_then(|(a, _)| a.channel()).map_or("this network", |c| c.name());
    match e {
        EngineError::Connector(ConnectorError::Unsupported) => format!("{network} can't do that"),
        e => e.to_string(),
    }
}

#[cold]
#[inline(never)]
fn text(e: EngineError) -> String {
    e.to_string()
}

fn need<'a>(input: &'a Value, key: &str) -> Result<&'a str, String> {
    input.get(key).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()).ok_or_else(|| format!("missing `{key}`"))
}

/// Saves one attachment of a message to a folder (Downloads unless `folder` says otherwise)
/// and answers with where it went.
async fn save_attachment(engine: &EngineHandle, thread: &ThreadId, input: &Value) -> Result<Value, String> {
    let (account, _) = thread.split().ok_or("not a conversation id")?;
    let id = MessageId::scoped(&account, need(input, "message")?);
    let message = engine.query(move |s| s.message(&id)).await.map_err(|e| e.to_string())?.ok_or("no such message here")?;
    let wanted = input.get("name").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty());
    let (remote, name) = message
        .parts
        .iter()
        .find_map(|p| match p {
            Part::Attachment { remote, name, .. } if wanted.is_none_or(|w| name.eq_ignore_ascii_case(w)) => Some((remote.clone(), name.clone())),
            _ => None,
        })
        .ok_or("that message has no such attachment")?;
    let bytes = engine.attachment(thread, &remote).await.map_err(text)?;
    let folder = match input.get("folder").and_then(Value::as_str).filter(|f| !f.trim().is_empty()) {
        Some(f) => expand_home(f.trim()),
        None => downloads(),
    };
    std::fs::create_dir_all(&folder).map_err(|e| format!("couldn't make {}: {e}", folder.display()))?;
    let path = free_path(&folder, &safe_name(&name));
    std::fs::write(&path, &bytes).map_err(|e| format!("couldn't write {}: {e}", path.display()))?;
    Ok(json!({ "saved": path.display().to_string(), "bytes": bytes.len() }))
}

fn home() -> Option<PathBuf> {
    std::env::var_os("HOME").filter(|h| !h.is_empty()).map(PathBuf::from)
}

fn expand_home(path: &str) -> PathBuf {
    match (path.strip_prefix("~/"), home()) {
        (Some(rest), Some(h)) => h.join(rest),
        _ => PathBuf::from(path),
    }
}

fn downloads() -> PathBuf {
    home().map(|h| h.join("Downloads")).filter(|d| d.is_dir()).unwrap_or_else(std::env::temp_dir)
}

fn safe_name(name: &str) -> String {
    let cleaned: String = name.chars().map(|c| if matches!(c, '/' | '\\' | ':' | '\0') { '_' } else { c }).collect();
    let trimmed = cleaned.trim().trim_start_matches('.');
    if trimmed.is_empty() { "attachment".into() } else { trimmed.to_owned() }
}

/// `folder/name`, or `name (2)` and so on when that's taken.
fn free_path(folder: &Path, name: &str) -> PathBuf {
    let first = folder.join(name);
    if !first.exists() {
        return first;
    }
    let (stem, ext) = match name.rsplit_once('.') {
        Some((s, e)) if !s.is_empty() => (s, Some(e)),
        _ => (name, None),
    };
    (2..1000)
        .map(|n| match ext {
            Some(e) => folder.join(format!("{stem} ({n}).{e}")),
            None => folder.join(format!("{stem} ({n})")),
        })
        .find(|p| !p.exists())
        .unwrap_or(first)
}

/// Local files to send, from the paths a tool call gave (`files`). Each must exist.
pub fn files(input: &Value) -> Result<Vec<OutgoingAttachment>, String> {
    let Some(list) = input.get("files").and_then(Value::as_array) else {
        return Ok(Vec::new());
    };
    let mut out = Vec::with_capacity(list.len());
    for p in list.iter().filter_map(Value::as_str) {
        let path = expand_home(p.trim());
        if !path.is_file() {
            return Err(format!("no file at {}", path.display()));
        }
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "file".into());
        out.push(OutgoingAttachment { mime: mime_for(&name).into(), name, path: path.display().to_string() });
    }
    Ok(out)
}

/// A file's MIME type from its extension; networks sniff the rest.
fn mime_for(name: &str) -> &'static str {
    let ext = name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()).unwrap_or_default();
    match ext.as_str() {
        "jpg" | "jpeg" => "image/jpeg",
        "png" => "image/png",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "heic" => "image/heic",
        "mp4" => "video/mp4",
        "mov" => "video/quicktime",
        "mp3" => "audio/mpeg",
        "m4a" => "audio/mp4",
        "pdf" => "application/pdf",
        "txt" | "md" => "text/plain",
        "csv" => "text/csv",
        "html" | "htm" => "text/html",
        "json" => "application/json",
        "zip" => "application/zip",
        "doc" => "application/msword",
        "docx" => "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        "xlsx" => "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        "pptx" => "application/vnd.openxmlformats-officedocument.presentationml.presentation",
        _ => "application/octet-stream",
    }
}
