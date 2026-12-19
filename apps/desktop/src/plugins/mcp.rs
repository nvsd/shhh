//! A Model Context Protocol client for `mcp` plugins: the plugin's command runs as a child
//! process speaking JSON-RPC on stdin/stdout. One reader task routes answers to their callers by
//! request id, so calls run concurrently.

use std::collections::HashMap;
use std::process::Stdio;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, Command};
use tokio::sync::{Mutex, oneshot};

use shhh_plugin::contribute::Tool;

const PROTOCOL: &str = "2025-06-18";
/// How long the server has to finish its handshake (npx may download the package first).
const START_LIMIT: Duration = Duration::from_secs(90);
/// The most of one line from the server that is read; a longer answer is an error.
const LINE_CAP: usize = 8 * 1024 * 1024;

type Waiting = Arc<std::sync::Mutex<HashMap<u64, oneshot::Sender<Result<Value, String>>>>>;

/// A running MCP server. Dropping it kills the process.
pub struct Client {
    stdin: Mutex<ChildStdin>,
    waiting: Waiting,
    next: AtomicU64,
    _child: Child,
}

impl Client {
    /// Starts `command args` through the login shell (so `npx` and the user's PATH resolve),
    /// does the handshake and returns the client with the tools the server lists.
    pub async fn start(command: &str, args: &[Box<str>]) -> Result<(Client, Box<[Tool]>), String> {
        let mut line = shell_word(command);
        for a in args {
            line.push(' ');
            line.push_str(&shell_word(a));
        }
        let shell = std::env::var("SHELL").unwrap_or_else(|_| "/bin/sh".into());
        let mut child = Command::new(shell)
            .arg("-lc")
            .arg(format!("exec {line}"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .map_err(|e| format!("couldn't start {command}: {e}"))?;
        let stdin = child.stdin.take().ok_or("no stdin")?;
        let stdout = child.stdout.take().ok_or("no stdout")?;
        let waiting: Waiting = Arc::default();
        tokio::spawn(read(stdout, waiting.clone()));
        let client = Client { stdin: Mutex::new(stdin), waiting, next: AtomicU64::new(1), _child: child };
        let hello = json!({
            "protocolVersion": PROTOCOL,
            "capabilities": {},
            "clientInfo": { "name": "shhh", "version": env!("CARGO_PKG_VERSION") },
        });
        client.request("initialize", hello, Some(START_LIMIT)).await?;
        client.notify("notifications/initialized").await?;
        let tools = client.list().await?;
        Ok((client, tools))
    }

    /// Every tool the server lists, page by page.
    async fn list(&self) -> Result<Box<[Tool]>, String> {
        let mut tools = Vec::new();
        let mut cursor: Option<String> = None;
        // Bounded: a server that pages forever stops at 50 pages.
        for _ in 0..50 {
            let params = match &cursor {
                Some(c) => json!({ "cursor": c }),
                None => json!({}),
            };
            let page = self.request("tools/list", params, Some(START_LIMIT)).await?;
            for t in page["tools"].as_array().into_iter().flatten() {
                let Some(name) = t["name"].as_str() else { continue };
                tools.push(Tool {
                    name: name.into(),
                    description: t["description"].as_str().unwrap_or_default().into(),
                    input: t.get("inputSchema").cloned(),
                });
            }
            cursor = page["nextCursor"].as_str().map(str::to_owned);
            if cursor.is_none() {
                break;
            }
        }
        Ok(tools.into())
    }

    /// Calls tool `name`. A tool's own failure (`isError`) comes back as `Err` with its text.
    pub async fn call(&self, name: &str, args: &Value) -> Result<Value, String> {
        let result = self.request("tools/call", json!({ "name": name, "arguments": args }), None).await?;
        let text: Vec<&str> = result["content"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|c| c["text"].as_str())
            .collect();
        let answer = match (result.get("structuredContent"), text.as_slice()) {
            (Some(s), _) => s.clone(),
            (None, [one]) => serde_json::from_str(one).unwrap_or_else(|_| json!({ "result": one })),
            (None, many) => json!({ "result": many.join("\n") }),
        };
        if result["isError"].as_bool() == Some(true) {
            return Err(answer["result"].as_str().map_or_else(|| answer.to_string(), str::to_owned));
        }
        Ok(answer)
    }

    /// Sends one request and waits for its answer: up to `limit`, or (a tool call) for as long
    /// as it takes. Dropping the future (the run was stopped) forgets the request.
    async fn request(&self, method: &str, params: Value, limit: Option<Duration>) -> Result<Value, String> {
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = oneshot::channel();
        {
            let mut waiting = self.waiting.lock().unwrap_or_else(|e| e.into_inner());
            waiting.insert(id, tx);
        }
        let _forget = Forget { client: self, id };
        self.send(&json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params })).await?;
        let answer = match limit {
            Some(limit) => tokio::time::timeout(limit, rx).await,
            None => Ok(rx.await),
        };
        match answer {
            Ok(Ok(result)) => result,
            Ok(Err(_)) => Err("the plugin stopped".into()),
            Err(_) => Err(format!("the plugin didn't answer {method} in {} s", limit.unwrap_or_default().as_secs())),
        }
    }

    async fn notify(&self, method: &str) -> Result<(), String> {
        self.send(&json!({ "jsonrpc": "2.0", "method": method })).await
    }

    async fn send(&self, message: &Value) -> Result<(), String> {
        let mut line = serde_json::to_vec(message).map_err(|e| e.to_string())?;
        line.push(b'\n');
        let mut stdin = self.stdin.lock().await;
        stdin.write_all(&line).await.map_err(|_| "the plugin stopped".to_owned())?;
        stdin.flush().await.map_err(|_| "the plugin stopped".to_owned())
    }

    /// Whether the process is still answering (its reader hasn't ended).
    pub fn alive(&self) -> bool {
        Arc::strong_count(&self.waiting) > 1
    }
}

/// Reads the server's lines and hands each answer to whoever is waiting for it. Ends (dropping
/// every waiter) when the process closes its output.
async fn read(stdout: tokio::process::ChildStdout, waiting: Waiting) {
    let mut lines = BufReader::new(stdout).lines();
    while let Ok(Some(line)) = lines.next_line().await {
        if line.len() > LINE_CAP {
            continue;
        }
        let Ok(msg) = serde_json::from_str::<Value>(&line) else { continue };
        // Requests and notifications from the server (logging, progress) aren't answered.
        let Some(id) = msg.get("id").and_then(Value::as_u64).filter(|_| msg.get("method").is_none()) else { continue };
        let tx = {
            let mut waiting = waiting.lock().unwrap_or_else(|e| e.into_inner());
            waiting.remove(&id)
        };
        if let Some(tx) = tx {
            let result = match msg.get("error") {
                Some(e) => Err(e["message"].as_str().unwrap_or("the plugin failed").to_owned()),
                None => Ok(msg.get("result").cloned().unwrap_or(Value::Null)),
            };
            let _ = tx.send(result);
        }
    }
    let mut waiting = waiting.lock().unwrap_or_else(|e| e.into_inner());
    waiting.clear();
}

/// `word` quoted for `sh`.
fn shell_word(word: &str) -> String {
    if !word.is_empty() && word.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_./@=:+".contains(&b)) {
        return word.to_owned();
    }
    format!("'{}'", word.replace('\'', "'\\''"))
}

/// Takes a request off [`Client::waiting`] when its caller stops waiting for any reason.
struct Forget<'a> {
    client: &'a Client,
    id: u64,
}

impl Drop for Forget<'_> {
    fn drop(&mut self) {
        let mut waiting = self.client.waiting.lock().unwrap_or_else(|e| e.into_inner());
        waiting.remove(&self.id);
        if waiting.is_empty() {
            waiting.shrink_to(8);
        }
    }
}
