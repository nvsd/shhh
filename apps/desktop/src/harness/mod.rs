//! The harness behind a voice conversation. The live voice model only talks; anything that
//! needs doing (look something up, read a thread, draft or send a message) it hands to
//! [`delegate`] as one plain-language task. A [`Worker`] (Claude by default: Sonnet, or Opus
//! when the task is marked hard) does it with the app's own tools, one [`machine`] run at a
//! time, and answers in a few short sentences for the voice model to say.
//!
//! - Workers are swappable: anything that can take a turn and accept tool results.
//! - Each tool the worker runs is reported as it starts, for the Shhh drawer.
//! - Sends are held: `send_message` fails unless the voice model said the user confirmed the
//!   recipient and the exact words.
//! - Cancelling (hanging up, or the model dropping the call) aborts the run's task.

pub mod claude;
pub mod machine;

use async_trait::async_trait;
use serde_json::{Value, json};
use shhh_ai::{AiSecret, Provider};
use shhh_core::Channel;
use shhh_sync::EngineHandle;

use crate::ops::Ops;
use machine::{Effect, Event, Reply, State, ToolCall};

/// The function the live model calls.
pub const DELEGATE: &str = "delegate";
/// The most of one tool's answer a worker is shown.
const RESULT_CAP: usize = 24 * 1024;

const SYSTEM: &str = "You are the worker behind Shhh, a voice assistant on the user's Mac. \
A voice model is talking with the user and hands you one task at a time. Do it with the tools, \
which reach the user's messages on every account (email, Google Messages, Discord, AI chats). \
Sending only works when the user confirmed it; otherwise find the conversation, write the \
message, and answer with who it would go to and what it says, so the voice model can read it \
back. Answer in one to three short sentences meant to be spoken: no lists, no markdown, no ids.";

/// Takes turns for a run. One worker per run; it keeps the run's conversation.
#[async_trait]
pub trait Worker: Send {
    /// The next turn: an answer, tools to run, or why it failed.
    async fn turn(&mut self) -> Reply;
    /// A finished tool's result (its JSON, or why it failed), for the next turn.
    fn result(&mut self, call: &ToolCall, result: Result<String, String>);
}

/// The live model's one function.
pub fn declaration() -> (&'static str, String, Value) {
    (
        DELEGATE,
        "Hand a task to Shhh's worker, which can search, read and summarise the user's messages \
         on every account, draft replies, and send them. Use it for anything beyond small talk. \
         Describe the task fully in plain words, with names and details the user gave."
            .to_owned(),
        json!({
            "type": "object",
            "properties": {
                "task": { "type": "string", "description": "What to do, in full." },
                "hard": { "type": "boolean", "description": "True for tasks that need careful reasoning over many messages." },
                "confirmed_send": { "type": "boolean", "description": "True only when the user said yes to sending this exact message to this recipient." },
            },
            "required": ["task"],
        }),
    )
}

/// Runs one delegated task to its end and returns what the voice model should say, as
/// `{ "answer": … }` or `{ "error": … }`. `progress` hears each step as it starts.
pub async fn delegate(engine: EngineHandle, args: &Value, progress: impl Fn(String) + Send + Sync) -> Value {
    let task = args["task"].as_str().unwrap_or_default().trim();
    if task.is_empty() {
        return json!({ "error": "No task given." });
    }
    let Some(key) = claude_key(&engine).await else {
        return json!({ "error": "Shhh's worker needs a Claude API key. Add one with /connect Claude." });
    };
    let model = if args["hard"].as_bool().unwrap_or(false) { claude::OPUS } else { claude::SONNET };
    let tools = crate::mcp::voice_tools()
        .map(|(name, description, schema)| json!({ "name": name, "description": description, "input_schema": schema }))
        .collect();
    tracing::info!(model, "delegating a voice task");
    let mut worker = claude::Claude::new(key, model, SYSTEM, tools, task);
    let confirmed = args["confirmed_send"].as_bool().unwrap_or(false);
    match drive(&engine, &mut worker, confirmed, &progress).await {
        Ok(answer) => json!({ "answer": answer }),
        Err(why) => json!({ "error": why }),
    }
}

/// Runs the machine's effects until the run ends.
async fn drive(engine: &EngineHandle, worker: &mut dyn Worker, confirmed: bool, progress: &(dyn Fn(String) + Sync)) -> Result<String, String> {
    let mut state = State::Thinking { step: 0 };
    let mut queue = std::collections::VecDeque::from([Effect::Ask]);
    while let Some(effect) = queue.pop_front() {
        let event = match effect {
            Effect::Ask => Event::Replied(worker.turn().await),
            Effect::RunTool(call) => {
                progress(describe(&call));
                let result = run_tool(engine, &call, confirmed).await;
                worker.result(&call, result);
                Event::ToolDone
            }
            Effect::Finish(text) => return Ok(text),
            Effect::Fail(why) => return Err(why),
        };
        queue.extend(machine::step(&mut state, event));
    }
    Err("The worker stopped without an answer.".into())
}

async fn run_tool(engine: &EngineHandle, call: &ToolCall, confirmed: bool) -> Result<String, String> {
    if call.name == "send_message" && !confirmed {
        return Err("Not sent: the user hasn't confirmed. Answer with the draft and who it goes to instead.".into());
    }
    let out = crate::mcp::call_tool(Ops::new(engine.clone()), &call.name, &call.input).await?;
    let mut text = out.to_string();
    if text.len() > RESULT_CAP {
        let mut cut = RESULT_CAP;
        while !text.is_char_boundary(cut) {
            cut -= 1;
        }
        text.truncate(cut);
        text.push_str(" …(cut)");
    }
    Ok(text)
}

/// A line for the Shhh drawer saying what the worker is doing.
fn describe(call: &ToolCall) -> String {
    let what = match call.name.as_str() {
        "status" => "Checking your accounts",
        "inbox" | "salient" => "Looking through your inbox",
        "read_thread" => "Reading a conversation",
        "send_message" => "Sending",
        "search" => "Searching your messages",
        "people" => "Looking people up",
        "mark_read" => "Marking it read",
        "ai_ask" => "Asking about your messages",
        "ai_draft" => "Drafting a reply",
        "ai_summarise" => "Summarising",
        other => other,
    };
    format!("{what}…")
}

/// The first Claude account's API key.
async fn claude_key(engine: &EngineHandle) -> Option<String> {
    let accounts = engine.accounts().await.ok()?;
    for account in accounts.iter().filter(|a| a.channel == Channel::Ai) {
        let Ok(Some(raw)) = engine.secret(&account.id).await else { continue };
        let Ok(secret) = serde_json::from_slice::<AiSecret>(&raw) else { continue };
        if secret.provider == Provider::Claude
            && let Some(key) = secret.api_key
        {
            return Some(key);
        }
    }
    None
}
