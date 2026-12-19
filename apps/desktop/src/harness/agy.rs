//! A worker on the person's own subscription: the Antigravity CLI (`agy acp`) over the
//! [Agent Client Protocol](https://agentclientprotocol.com). agy runs its own agent loop on
//! Gemini, so one turn here is one whole ACP prompt; Shhh's tools reach it as an MCP server
//! (`shhh-cli mcp`, which talks to the running app), so it can read, search and send like the
//! Claude worker, with the same hold on sends ([`super::Hold`]).
//!
//! One run is one short-lived `agy acp` process: initialize, open a session with Shhh's MCP
//! server, send the task, read updates until the prompt's answer, done. Dropping the worker
//! (a hang-up) kills the process.

use std::path::PathBuf;

use async_trait::async_trait;
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, Lines};
use tokio::process::{Child, ChildStdin, ChildStdout, Command};

use super::Worker;
use super::machine::{Reply, ToolCall};

/// Names the `agy` program directly, instead of `~/.gemini/bin/agy` or the login shell's PATH.
const BIN_ENV: &str = "SHHH_AGY_BIN";
/// The most of agy's answer kept, so a chatty run can't grow without bound.
const ANSWER_CAP: usize = 8 * 1024;

const PREAMBLE: &str = "You are the worker behind Shhh, a voice assistant on the user's Mac. \
A voice model is talking with the user and handed you this task. The `shhh` tools reach the \
user's messages on every account (email, Google Messages, Discord, AI chats); use them for \
anything about messages or people. Sending only works when the user confirmed it; otherwise \
answer with who it would go to and what it says. Finish with one to three short sentences \
meant to be spoken: no lists, no markdown, no ids.\n\nTask: ";

/// Where the ACP conversation is. Each request waits for the answer to its own id.
enum Phase {
    /// `initialize` sent.
    Initializing,
    /// `session/new` sent.
    Opening,
    /// `session/prompt` sent; agy is working.
    Prompting,
}

pub struct Agy {
    task: String,
    /// Started on the first turn; killed when the worker drops.
    process: Option<Process>,
}

struct Process {
    _child: Child,
    stdin: ChildStdin,
    lines: Lines<BufReader<ChildStdout>>,
}

impl Agy {
    pub fn new(task: &str) -> Agy {
        Agy { task: task.to_owned(), process: None }
    }

    /// Whether agy is on this Mac where Shhh would look for it.
    pub fn present() -> bool {
        direct_bin().is_some() || which("agy")
    }

    async fn run(&mut self, progress: &(dyn Fn(String) + Sync)) -> Result<String, String> {
        let mut child = command().spawn().map_err(|e| format!("Couldn't start agy: {e}"))?;
        let stdin = child.stdin.take().ok_or("agy has no input")?;
        let stdout = child.stdout.take().ok_or("agy has no output")?;
        let p = self.process.insert(Process { _child: child, stdin, lines: BufReader::new(stdout).lines() });
        let home = std::env::var("HOME").unwrap_or_else(|_| "/".into());
        let mut phase = Phase::Initializing;
        let mut answer = String::new();
        send(p, json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {
            "protocolVersion": 1,
            "clientCapabilities": { "fs": { "readTextFile": false, "writeTextFile": false }, "terminal": false },
        }}))
        .await?;
        loop {
            let line = p.lines.next_line().await.map_err(|e| format!("agy: {e}"))?.ok_or("agy stopped")?;
            let Ok(msg) = serde_json::from_str::<Value>(&line) else { continue };
            // A request from agy: permission to run a tool, or a file or terminal call.
            if let (Some(id), Some(method)) = (msg.get("id"), msg["method"].as_str()) {
                let reply = match method {
                    "session/request_permission" => {
                        json!({ "jsonrpc": "2.0", "id": id, "result": { "outcome": permit(&msg["params"]) } })
                    }
                    _ => json!({ "jsonrpc": "2.0", "id": id, "error": { "code": -32601, "message": "Not supported" } }),
                };
                send(p, reply).await?;
                continue;
            }
            if msg["method"] == "session/update" {
                let update = &msg["params"]["update"];
                match update["sessionUpdate"].as_str() {
                    Some("agent_message_chunk") => {
                        if let Some(t) = update["content"]["text"].as_str()
                            && answer.len() < ANSWER_CAP
                        {
                            answer.push_str(t);
                        }
                    }
                    Some("tool_call") => {
                        if let Some(title) = update["title"].as_str().filter(|t| !t.is_empty()) {
                            progress(format!("{title}…"));
                        }
                    }
                    _ => {}
                }
                continue;
            }
            // An answer to one of ours.
            if let Some(err) = msg.get("error") {
                let why = err["message"].as_str().unwrap_or("request failed");
                return Err(match phase {
                    Phase::Initializing | Phase::Opening => format!("agy couldn't start a session: {why}. Sign in to agy in a terminal first."),
                    Phase::Prompting => format!("agy: {why}"),
                });
            }
            let result = &msg["result"];
            match phase {
                Phase::Initializing => {
                    phase = Phase::Opening;
                    send(p, json!({ "jsonrpc": "2.0", "id": 2, "method": "session/new", "params": {
                        "cwd": home, "mcpServers": mcp_servers(),
                    }}))
                    .await?;
                }
                Phase::Opening => {
                    let session = result["sessionId"].as_str().ok_or("agy didn't open a session")?.to_owned();
                    phase = Phase::Prompting;
                    let text = format!("{PREAMBLE}{}", self.task);
                    send(p, json!({ "jsonrpc": "2.0", "id": 3, "method": "session/prompt", "params": {
                        "sessionId": session, "prompt": [{ "type": "text", "text": text }],
                    }}))
                    .await?;
                }
                Phase::Prompting => {
                    return match result["stopReason"].as_str() {
                        Some("refusal") => Err("agy declined that task.".into()),
                        _ if answer.trim().is_empty() => Err("agy finished without an answer.".into()),
                        _ => Ok(answer.trim().to_owned()),
                    };
                }
            }
        }
    }
}

#[async_trait]
impl Worker for Agy {
    async fn turn(&mut self, progress: &(dyn Fn(String) + Sync)) -> Reply {
        match self.run(progress).await {
            Ok(answer) => Reply::Answer(answer),
            Err(why) => Reply::Failed(why),
        }
    }

    // agy runs its own tools; none come back through Shhh.
    fn result(&mut self, _call: &ToolCall, _result: Result<String, String>) {}
}

async fn send(p: &mut Process, msg: Value) -> Result<(), String> {
    let mut line = msg.to_string();
    line.push('\n');
    p.stdin.write_all(line.as_bytes()).await.map_err(|e| format!("agy: {e}"))?;
    p.stdin.flush().await.map_err(|e| format!("agy: {e}"))
}

/// Allows the tool once: there is no permission system, and sends are held by Shhh itself.
fn permit(params: &Value) -> Value {
    let options = params["options"].as_array().map(Vec::as_slice).unwrap_or_default();
    let pick = options
        .iter()
        .find(|o| o["kind"] == "allow_once")
        .or_else(|| options.iter().find(|o| o["kind"] == "allow_always"))
        .and_then(|o| o["optionId"].as_str());
    match pick {
        Some(id) => json!({ "outcome": "selected", "optionId": id }),
        None => json!({ "outcome": "cancelled" }),
    }
}

/// Shhh's own tools for agy: `shhh-cli mcp` beside this app, which pipes to the running app.
fn mcp_servers() -> Value {
    let cli = std::env::current_exe().ok().and_then(|exe| Some(exe.parent()?.join("shhh-cli"))).filter(|p| p.is_file());
    match cli {
        Some(cli) => json!([{ "name": "shhh", "command": cli, "args": ["mcp"], "env": [] }]),
        None => {
            tracing::warn!("shhh-cli isn't next to the app; agy runs without Shhh's tools");
            json!([])
        }
    }
}

fn direct_bin() -> Option<PathBuf> {
    std::env::var_os(BIN_ENV).map(PathBuf::from).or_else(|| {
        let p = PathBuf::from(std::env::var_os("HOME")?).join(".gemini/bin/agy");
        p.is_file().then_some(p)
    })
}

/// Whether `program` is on the login shell's PATH.
fn which(program: &str) -> bool {
    let shell = std::env::var("SHELL").ok().filter(|s| !s.is_empty()).unwrap_or_else(|| "/bin/zsh".into());
    std::process::Command::new(shell)
        .args(["-lc", &format!("command -v {program}")])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

/// `agy acp`, found the way the agents connector finds it (an app opened from the Finder has a
/// bare PATH, so otherwise through the login shell).
fn command() -> Command {
    let mut c = match direct_bin() {
        Some(bin) => {
            let mut c = Command::new(bin);
            c.arg("acp");
            c
        }
        None => {
            let shell = std::env::var("SHELL").ok().filter(|s| !s.is_empty()).unwrap_or_else(|| "/bin/zsh".into());
            let mut c = Command::new(shell);
            c.args(["-lc", "exec agy acp"]);
            c
        }
    };
    c.stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .kill_on_drop(true);
    c
}
