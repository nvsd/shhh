//! The harness behind a voice conversation. The live voice model only talks; anything that
//! needs doing (look something up, read a thread, draft or send a message, work on code) it
//! hands to [`delegate`] as one plain-language task, naming which worker should do it. The
//! worker answers in a few short sentences for the voice model to say.
//!
//! Workers ([`Choice`]):
//! - Agents over ACP ([`acp`]), on the person's own subscriptions, with Shhh's tools attached
//!   as an MCP server: Antigravity (`agy`, the default when it's on the Mac), Claude Code,
//!   Codex and OpenCode.
//! - Models through [rig](https://rig.rs) ([`models`]): Claude, Gemini or OpenAI on an API key,
//!   with Shhh's tools as rig tools and rig's agent runtime doing the tool loop. Fastest for
//!   quick inbox questions.
//!
//! `SHHH_VOICE_WORKER` sets the default. Each tool a worker starts is reported for the Shhh
//! drawer. A run's sends are held unless the voice model said the user confirmed the recipient
//! and the exact words: rig tools check it directly, and an agent's tools come through Shhh's
//! MCP server, which checks [`held`] for that run alone. A run has no time limit and outlives
//! a hang-up; the voice model's stop_work stops it, killing an agent's process.

pub mod acp;
pub mod models;

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};
use shhh_ai::{AiSecret, Provider};
use shhh_core::Channel;
use shhh_sync::EngineHandle;

/// The function the live model calls.
pub const DELEGATE: &str = "delegate";
/// Sets the default worker, by its [`Choice::key`].
const WORKER_ENV: &str = "SHHH_VOICE_WORKER";

/// Hears what a worker is doing, a line at a time, for the Shhh drawer.
pub type Progress = Arc<dyn Fn(String) + Send + Sync>;

/// Who does a delegated task.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Choice {
    Agy,
    ClaudeCode,
    Codex,
    OpenCode,
    Claude,
    Gemini,
    OpenAi,
}

impl Choice {
    pub const ALL: [Choice; 7] =
        [Choice::Agy, Choice::ClaudeCode, Choice::Codex, Choice::OpenCode, Choice::Claude, Choice::Gemini, Choice::OpenAi];

    pub fn key(self) -> &'static str {
        match self {
            Choice::Agy => "agy",
            Choice::ClaudeCode => "claude-code",
            Choice::Codex => "codex",
            Choice::OpenCode => "opencode",
            Choice::Claude => "claude",
            Choice::Gemini => "gemini",
            Choice::OpenAi => "openai",
        }
    }

    fn from_key(key: &str) -> Option<Choice> {
        Choice::ALL.into_iter().find(|c| c.key() == key)
    }

    /// The ACP agent behind this choice, if it is one.
    fn agent(self) -> Option<acp::Agent> {
        match self {
            Choice::Agy => Some(acp::Agent::Agy),
            Choice::ClaudeCode => Some(acp::Agent::ClaudeCode),
            Choice::Codex => Some(acp::Agent::Codex),
            Choice::OpenCode => Some(acp::Agent::OpenCode),
            Choice::Claude | Choice::Gemini | Choice::OpenAi => None,
        }
    }

    /// The API provider behind this choice, if it is a model.
    fn provider(self) -> Option<Provider> {
        match self {
            Choice::Claude => Some(Provider::Claude),
            Choice::Gemini => Some(Provider::Gemini),
            Choice::OpenAi => Some(Provider::OpenAi),
            Choice::Agy | Choice::ClaudeCode | Choice::Codex | Choice::OpenCode => None,
        }
    }
}

/// The coding agents on this Mac that can take a task, as (worker key, name). Looking runs a
/// login shell per agent, so call it off the UI thread.
pub fn agents_here() -> Vec<(&'static str, &'static str)> {
    Choice::ALL.into_iter().filter_map(|c| c.agent().filter(|a| a.present()).map(|a| (c.key(), a.name()))).collect()
}

/// Names a delegated run to Shhh's MCP server, so a hold covers that run's calls alone
/// (`shhh-cli mcp` reads it and passes it on).
pub const RUN_ENV: &str = "SHHH_RUN";

/// The runs going whose sends the user hasn't confirmed. One entry per running task.
static HELD: Mutex<Vec<u64>> = Mutex::new(Vec::new());
static NEXT_RUN: AtomicU64 = AtomicU64::new(1);

/// Whether `run`'s sends must wait: it's a delegated run the user hasn't confirmed a send for.
/// Calls from outside a run (the person's own agents on `shhh-cli mcp`) are never held.
pub fn held(run: Option<&str>) -> bool {
    let Some(run) = run.and_then(|r| r.parse::<u64>().ok()) else { return false };
    let runs = HELD.lock().unwrap_or_else(|e| e.into_inner());
    runs.contains(&run)
}

/// Holds one run's sends for as long as it lives.
struct Hold(u64);

impl Hold {
    fn new(id: u64) -> Hold {
        let mut runs = HELD.lock().unwrap_or_else(|e| e.into_inner());
        runs.push(id);
        drop(runs);
        Hold(id)
    }
}

impl Drop for Hold {
    fn drop(&mut self) {
        let mut runs = HELD.lock().unwrap_or_else(|e| e.into_inner());
        runs.retain(|r| *r != self.0);
        if runs.is_empty() {
            runs.shrink_to(4);
        }
    }
}

/// The live model's one function.
pub fn declaration() -> (&'static str, String, Value) {
    let workers: Vec<&str> = Choice::ALL.iter().map(|c| c.key()).collect();
    (
        DELEGATE,
        "Hand any task to a worker: anything the user asks for that takes more than the app's \
         quick tools (look, show, open_message...). Workers have every tool Shhh has: the user's \
         messages on every account (search, read, summarise, draft, send, react, edit), Shhh \
         Browser (open sites, read, click, type, fill forms), Google Home, AI chats and every \
         plugin, and coding agents can also do anything on the Mac a developer would: write, fix, \
         review or explain code, run builds, tests, git and other commands, work with files. If \
         you're not sure a worker can do something, delegate it and let the worker try. Tasks \
         run as long as they need and keep going after the call ends. Describe the task fully in \
         plain words, with names and details the user gave. Workers: agy (Antigravity, on the \
         user's Google subscription), claude-code, codex and opencode (coding agents on the \
         user's subscriptions), claude, gemini and openai (direct models, fastest for quick \
         questions about messages). Leave worker out to use the user's default, unless they \
         name one."
            .to_owned(),
        json!({
            "type": "object",
            "properties": {
                "task": { "type": "string", "description": "What to do, in full." },
                "worker": { "type": "string", "enum": workers, "description": "Who does it; leave out for the default." },
                "hard": { "type": "boolean", "description": "True for tasks that need careful reasoning over many messages." },
                "model": { "type": "string", "description": "Direct models only (claude, gemini, openai): the exact model id to use when the user names one. Leave out for the default." },
                "folder": { "type": "string", "description": "Coding agents only: the folder to work in (absolute or ~/...). It becomes the working folder from now on. Leave out to use the current one (look shows it)." },
                "confirmed_send": { "type": "boolean", "description": "True only when the user said yes to sending this exact message to this recipient." },
            },
            "required": ["task"],
        }),
    )
}

/// What every worker is told.
const BRIEF: &str = "You are a worker behind Shhh, a voice assistant on the user's Mac. A voice \
model is talking with the user and handed you this task. Do it fully, with every tool you have: \
Shhh's tools reach the user's messages on every account (email, Google Messages, Discord, AI \
chats), Shhh Browser (browser_open, browser_cdp: read, click, type, fill in forms), Google Home \
(home_ tools) and every plugin (plugin__tool). Coding agents run in the user's project folder: \
work there as you always would (read and change files, run builds, tests, git and any other \
command), then say what you did. Take as long as the task needs, but the user is often waiting \
on the line: go straight to the tools that do the job (each tool's description is all there is \
to know about it). Sending a message, reacting, editing or deleting one only works once the user \
confirmed it; otherwise save the message as a draft in its conversation and answer with who it \
would go to, what it says and the conversation id, so the voice model can read it back and send \
it itself when the user says yes. When the task says the user confirmed, do it straight away \
without checking again, and answer as soon as it's done. Likewise ask before you \
post, buy or submit anything on a website for the user. Finish with a short answer meant to be \
spoken (no lists, no markdown), and add any thread ids, links or file paths the voice model \
may need to open what you found.";

/// Runs one delegated task to its end and returns what the voice model should say, as
/// `{ "answer": … }` or `{ "error": … }`.
pub async fn delegate(engine: EngineHandle, args: &Value, progress: Progress) -> Value {
    let task = args["task"].as_str().unwrap_or_default().trim();
    if task.is_empty() {
        return json!({ "error": "No task given." });
    }
    let choice = match pick(args["worker"].as_str()) {
        Ok(choice) => choice,
        Err(why) => return json!({ "error": why }),
    };
    let confirmed = args["confirmed_send"].as_bool().unwrap_or(false);
    // The worker hears that the user said yes, or it spends the run checking for itself.
    let confirmed_task;
    let task = if confirmed {
        confirmed_task = format!("{task}\n\nThe user heard this read back and confirmed it.");
        confirmed_task.as_str()
    } else {
        task
    };
    let run = NEXT_RUN.fetch_add(1, Ordering::Relaxed);
    let _hold = (!confirmed).then(|| Hold::new(run));
    let hard = args["hard"].as_bool().unwrap_or(false);
    let model = args["model"].as_str().map(str::trim).filter(|m| !m.is_empty());
    tracing::info!(worker = choice.key(), "delegating a voice task");
    // Plugins never seen before start once, so the worker gets their tools.
    crate::plugins::warm().await;
    let run = async {
        if let Some(agent) = choice.agent() {
            // This run's folder, else the one picked in the app ([`crate::choices`]).
            let folder = match args["folder"].as_str() {
                Some(f) => crate::choices::set_folder(f)?,
                None => crate::choices::folder(),
            };
            progress(format!("{} is working in {}", agent.name(), folder.display()));
            return acp::run(agent, task, &folder, run, &progress).await;
        }
        let provider = choice.provider().ok_or("No such worker")?;
        let key = api_key(&engine, provider)
            .await
            .ok_or_else(|| format!("The {} worker needs an API key: add one with /connect {}.", choice.key(), provider.name()))?;
        models::run(engine.clone(), provider, key, models::Pick { hard, model }, confirmed, task, progress.clone()).await
    };
    match run.await {
        Ok(answer) => json!({ "answer": answer }),
        Err(why) => json!({ "error": why }),
    }
}

/// The worker asked for, else `SHHH_VOICE_WORKER`, else agy when it's here, else Claude.
fn pick(asked: Option<&str>) -> Result<Choice, String> {
    if let Some(key) = asked.filter(|k| !k.is_empty()) {
        return Choice::from_key(key).ok_or_else(|| format!("There's no worker called {key}."));
    }
    if let Some(choice) = std::env::var(WORKER_ENV).ok().as_deref().and_then(Choice::from_key) {
        return Ok(choice);
    }
    Ok(if acp::Agent::Agy.present() { Choice::Agy } else { Choice::Claude })
}

/// The first `provider` AI account's API key.
async fn api_key(engine: &EngineHandle, provider: Provider) -> Option<String> {
    let accounts = engine.accounts().await.ok()?;
    for account in accounts.iter().filter(|a| a.channel == Channel::Ai) {
        let Ok(Some(raw)) = engine.secret(&account.id).await else { continue };
        let Ok(secret) = serde_json::from_slice::<AiSecret>(&raw) else { continue };
        if secret.provider == provider
            && let Some(key) = secret.api_key
        {
            return Some(key);
        }
    }
    None
}

/// A line for the Shhh drawer saying what a tool is doing.
fn describe(tool: &str) -> String {
    // A built-in plugin's tool reads like the app's own (`gmail__reply` is replying).
    let tool = tool.rsplit_once("__").map_or(tool, |(_, t)| t);
    let what = match tool {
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
        "home_devices" => "Checking the house",
        "home_control" => "Controlling the house",
        "home_routines" | "home_run_routine" => "Running a routine",
        "list_conversations" | "list_texts" | "list_threads" => "Looking through your inbox",
        "read_conversation" | "read_texts" => "Reading a conversation",
        "search_messages" | "search_texts" | "search_mail" => "Searching your messages",
        "send_text" | "send_email" | "reply" | "forward" | "retry_send" => "Sending",
        "mark_unread" => "Marking it unread",
        "archive" => "Archiving",
        "mute" => "Muting",
        "pin" | "pin_thread" => "Pinning",
        "load_older" => "Loading older messages",
        "save_draft" => "Saving a draft",
        "save_attachment" => "Saving the attachment",
        "discard_send" => "Throwing away the failed message",
        "react" => "Reacting",
        "edit_message" => "Editing the message",
        "delete_message" => "Deleting the message",
        "star" => "Starring",
        "trash" => "Moving it to the trash",
        "spam" => "Reporting spam",
        "label" => "Labelling",
        other => other,
    };
    format!("{what}…")
}
