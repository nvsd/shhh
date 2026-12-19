//! Agent workers on the person's own subscriptions, over the
//! [Agent Client Protocol](https://agentclientprotocol.com): Antigravity (`agy acp`), Claude
//! Code, Codex and OpenCode. Each runs its own agent loop; Shhh's tools reach it as an MCP
//! server (`shhh-cli mcp`, which talks to the running app), so it can read, search and send,
//! with the same hold on sends ([`super::sends_held`]).
//!
//! One run is one short-lived agent process: initialize, open a session with Shhh's MCP
//! server, send the task, read updates until the prompt's answer, done. Dropping the run (a
//! hang-up) kills the process.

use std::path::PathBuf;

use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, Lines};
use tokio::process::{Child, ChildStdin, ChildStdout, Command};

use super::BRIEF;

/// Names the `agy` program directly, instead of `~/.gemini/bin/agy` or the login shell's PATH.
const AGY_BIN_ENV: &str = "SHHH_AGY_BIN";
/// The most of an agent's answer kept, so a chatty run can't grow without bound.
const ANSWER_CAP: usize = 8 * 1024;

/// An ACP agent Shhh can hand work to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Agent {
    Agy,
    ClaudeCode,
    Codex,
    OpenCode,
}

impl Agent {
    pub fn name(self) -> &'static str {
        match self {
            Agent::Agy => "agy",
            Agent::ClaudeCode => "Claude Code",
            Agent::Codex => "Codex",
            Agent::OpenCode => "OpenCode",
        }
    }

    /// The shell command that starts it speaking ACP on stdio.
    fn launch(self) -> &'static str {
        match self {
            Agent::Agy => "exec agy acp",
            Agent::ClaudeCode => "exec npx -y @agentclientprotocol/claude-agent-acp",
            Agent::Codex => "exec npx -y @agentclientprotocol/codex-acp",
            Agent::OpenCode => "exec opencode acp",
        }
    }

    /// Whether its program is on this Mac where Shhh would look for it.
    pub fn present(self) -> bool {
        match self {
            Agent::Agy => direct_agy().is_some() || which("agy"),
            Agent::ClaudeCode | Agent::Codex => which("npx"),
            Agent::OpenCode => which("opencode"),
        }
    }
}

/// Where the ACP conversation is. Each request waits for the answer to its own id.
enum Phase {
    /// `initialize` sent.
    Initializing,
    /// `session/new` sent.
    Opening,
    /// `session/prompt` sent; agy is working.
    Prompting,
}

/// The running agent process, killed when it drops.
struct Process {
    _child: Child,
    stdin: ChildStdin,
    lines: Lines<BufReader<ChildStdout>>,
}

/// Does `task` with `agent` and returns what it answered.
/// `extra` are more MCP servers for the session (Google Home), beside Shhh's own.
pub async fn run(agent: Agent, task: &str, mut extra: Vec<Value>, progress: &super::Progress) -> Result<String, String> {
    let name = agent.name();
    let mut child = command(agent).spawn().map_err(|e| format!("Couldn't start {name}: {e}"))?;
    let stdin = child.stdin.take().ok_or("The agent has no input")?;
    let stdout = child.stdout.take().ok_or("The agent has no output")?;
    let mut p = Process { _child: child, stdin, lines: BufReader::new(stdout).lines() };
    let p = &mut p;
    let home = std::env::var("HOME").unwrap_or_else(|_| "/".into());
    let mut phase = Phase::Initializing;
    let mut answer = String::new();
    send(p, name, json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {
        "protocolVersion": 1,
        "clientCapabilities": { "fs": { "readTextFile": false, "writeTextFile": false }, "terminal": false },
    }}))
    .await?;
    loop {
        let line = p.lines.next_line().await.map_err(|e| format!("{name}: {e}"))?.ok_or_else(|| format!("{name} stopped"))?;
        let Ok(msg) = serde_json::from_str::<Value>(&line) else { continue };
        // A request from the agent: permission to run a tool, or a file or terminal call.
        if let (Some(id), Some(method)) = (msg.get("id"), msg["method"].as_str()) {
            let reply = match method {
                "session/request_permission" => {
                    json!({ "jsonrpc": "2.0", "id": id, "result": { "outcome": permit(&msg["params"]) } })
                }
                _ => json!({ "jsonrpc": "2.0", "id": id, "error": { "code": -32601, "message": "Not supported" } }),
            };
            send(p, name, reply).await?;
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
                Phase::Initializing | Phase::Opening => format!("{name} couldn't start a session: {why}. Sign in to it in a terminal first."),
                Phase::Prompting => format!("{name}: {why}"),
            });
        }
        let result = &msg["result"];
        match phase {
            Phase::Initializing => {
                phase = Phase::Opening;
                send(p, name, json!({ "jsonrpc": "2.0", "id": 2, "method": "session/new", "params": {
                    "cwd": home, "mcpServers": mcp_servers(std::mem::take(&mut extra)),
                }}))
                .await?;
            }
            Phase::Opening => {
                let session = result["sessionId"].as_str().ok_or_else(|| format!("{name} didn't open a session"))?.to_owned();
                phase = Phase::Prompting;
                let text = format!("{BRIEF}\n\nTask: {task}");
                send(p, name, json!({ "jsonrpc": "2.0", "id": 3, "method": "session/prompt", "params": {
                    "sessionId": session, "prompt": [{ "type": "text", "text": text }],
                }}))
                .await?;
            }
            Phase::Prompting => {
                return match result["stopReason"].as_str() {
                    Some("refusal") => Err(format!("{name} declined that task.")),
                    _ if answer.trim().is_empty() => Err(format!("{name} finished without an answer.")),
                    _ => Ok(answer.trim().to_owned()),
                };
            }
        }
    }
}

async fn send(p: &mut Process, name: &str, msg: Value) -> Result<(), String> {
    let mut line = msg.to_string();
    line.push('\n');
    p.stdin.write_all(line.as_bytes()).await.map_err(|e| format!("{name}: {e}"))?;
    p.stdin.flush().await.map_err(|e| format!("{name}: {e}"))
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

/// Shhh's own tools for agy: `shhh-cli mcp` beside this app, which pipes to the running app,
/// then `extra`.
fn mcp_servers(mut extra: Vec<Value>) -> Value {
    let cli = std::env::current_exe().ok().and_then(|exe| Some(exe.parent()?.join("shhh-cli"))).filter(|p| p.is_file());
    match cli {
        Some(cli) => extra.insert(0, json!({ "name": "shhh", "command": cli, "args": ["mcp"], "env": [] })),
        None => tracing::warn!("shhh-cli isn't next to the app; the agent runs without Shhh's tools"),
    }
    Value::Array(extra)
}

fn direct_agy() -> Option<PathBuf> {
    std::env::var_os(AGY_BIN_ENV).map(PathBuf::from).or_else(|| {
        let p = PathBuf::from(std::env::var_os("HOME")?).join(".gemini/bin/agy");
        p.is_file().then_some(p)
    })
}

/// Whether `program` is on the login shell's PATH.
fn which(program: &str) -> bool {
    resolve(program).is_some()
}

/// Where `program` is on the login shell's PATH (an app opened from the Finder has a bare one),
/// for servers an agent starts itself without a shell.
pub fn resolve(program: &str) -> Option<PathBuf> {
    let shell = std::env::var("SHELL").ok().filter(|s| !s.is_empty()).unwrap_or_else(|| "/bin/zsh".into());
    let out = std::process::Command::new(shell)
        .args(["-lc", &format!("command -v {program}")])
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output()
        .ok()?;
    let path = PathBuf::from(String::from_utf8(out.stdout).ok()?.trim());
    (out.status.success() && path.is_absolute()).then_some(path)
}

/// `agent`'s ACP command, found the way the agents connector finds programs (an app opened from
/// the Finder has a bare PATH, so through the login shell).
fn command(agent: Agent) -> Command {
    let direct = if agent == Agent::Agy { direct_agy() } else { None };
    let mut c = match direct {
        Some(bin) => {
            let mut c = Command::new(bin);
            c.arg("acp");
            c
        }
        None => {
            let shell = std::env::var("SHELL").ok().filter(|s| !s.is_empty()).unwrap_or_else(|| "/bin/zsh".into());
            let mut c = Command::new(shell);
            c.args(["-lc", agent.launch()]);
            c
        }
    };
    c.stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .kill_on_drop(true);
    c
}
