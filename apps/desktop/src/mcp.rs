//! `shhh-cli mcp`: the backend as an MCP server over stdio, so an agent (Claude Code, Claude
//! Desktop) can sign in, sync, read, send, search and debug Shhh with no window. The engine keeps
//! running for as long as the server does, so accounts stay connected between calls.
//!
//! Register it with Claude Code:
//! `claude mcp add shhh -- /path/to/shhh-cli mcp`
//!
//! The running app also serves the same tools on a Unix socket in its data folder
//! (`mcp.sock`). When that socket answers, `shhh-cli mcp` just pipes stdio to it, so the agent
//! drives the app's own engine (no second set of connections, no double sends). When the app
//! isn't running, `shhh-cli mcp` starts its own engine as before.

use std::collections::{BTreeMap, HashMap};
use std::time::Duration;

use serde_json::{Value, json};
use shhh_core::LoginInput;
use shhh_sync::LoginFlow;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::sync::Mutex;

use crate::ops::{self, OpResult, Ops};

const PROTOCOL: &str = "2025-06-18";

/// The question tool, by its name in [`crate::harness::asks`].
const ASK_USER: &str = crate::harness::asks::TOOL;

struct Server {
    ops: Ops,
    /// Who's serving: "app" (inside the running window) or "cli" (shhh-cli's own engine).
    host: &'static str,
    flows: Mutex<HashMap<String, LoginFlow>>,
    /// The delegated run this connection serves, if any ([`RUN_NOTE`]): its sends may be held.
    run: std::sync::OnceLock<Box<str>>,
    /// Who's asking, when it asks the person something ([`crate::harness::asks`]).
    worker: u64,
    /// Turns true when whoever is on the other end leaves: nobody is waiting for answers now.
    left: tokio::sync::watch::Sender<bool>,
}

/// The note `shhh-cli mcp` sends first when it serves a delegated run
/// ([`crate::harness::RUN_ENV`]), so a hold on that run's sends covers this connection alone.
const RUN_NOTE: &str = "notifications/shhh/run";

fn tool(name: &str, description: &str, props: Value, required: &[&str]) -> Value {
    json!({
        "name": name,
        "description": description,
        "inputSchema": {"type": "object", "properties": props, "required": required},
    })
}

fn tools() -> Vec<Value> {
    let thread = json!({"type": "string", "description": "Thread id, as inbox returns it"});
    let limit = json!({"type": "integer", "minimum": 1});
    let provider = json!({"type": "string", "enum": ["claude", "openai", "gemini"], "description": "Defaults to the first AI added"});
    vec![
        tool(ASK_USER, crate::harness::asks::DESCRIPTION, crate::harness::asks::parameters(), &["question"]),
        tool("browser_open", "Shows Shhh Browser (the browser that drops from the notch), goes to `url` when given (an address or words to search) and answers with the page's address and title once it has loaded. Only while the Shhh app runs.", json!({
            "url": {"type": "string"}, "size": {"type": "string", "enum": ["half", "most", "full"], "description": "Half, 80% or all of the screen; as it was when left out"},
        }), &[]),
        tool("browser_cdp", "Sends one Chrome DevTools Protocol command to the page in Shhh Browser and returns its result: Page.navigate, Runtime.evaluate (returnByValue), DOM.*, Input.dispatchMouseEvent / dispatchKeyEvent, Page.captureScreenshot (returned as an image) and so on. Waits for the browser's page to exist; open it with browser_open first. The page is the person's own, signed in: ask with ask_user before posting, buying or submitting anything for them.", json!({
            "method": {"type": "string"}, "params": {"type": "object"}, "timeout_seconds": {"type": "integer", "minimum": 1, "maximum": 120},
        }), &["method"]),
        tool("browser_events", "The page's DevTools events since the last call (oldest first, at most 500 kept): turn a domain on first with browser_cdp (Runtime.enable for console, Network.enable, Log.enable).", json!({
            "method_prefix": {"type": "string", "description": "Only events whose method starts with this, e.g. Runtime.consoleAPICalled or Network."}, "limit": limit,
        }), &[]),
        tool("browser_close", "Folds Shhh Browser back into the notch.", json!({}), &[]),
        tool("status", "Accounts with their connection state and counts, plus everything waiting in the outbox. Start here.", json!({}), &[]),
        tool("doctor", "Checks what connections depend on: keychain, Google sign-in client, the Google Messages helper, and whether each service is reachable.", json!({}), &[]),
        tool("logs", "The last lines of Shhh's log file (connector errors, reconnects, account state changes). Never holds message text or secrets.", json!({"lines": limit}), &[]),
        tool("inbox", "Threads from every account, newest first.", json!({
            "unread": {"type": "boolean"}, "channel": {"type": "string", "enum": ["email", "discord", "gmessages", "fi", "ai", "other"]},
            "text": {"type": "string", "description": "Filter by title, people or text"}, "limit": limit}), &[]),
        tool("read_thread", "Messages in a thread, oldest first, with participants.", json!({"thread": thread, "limit": limit, "mark_read": {"type": "boolean", "description": "Also mark it read on the network (default false)"}}), &["thread"]),
        tool("send_message", "Sends a message in a thread through its own network and waits for the result.", json!({
            "thread": thread, "text": {"type": "string"}, "reply_to": {"type": "string", "description": "Remote id of the message to reply to"},
            "wait_seconds": {"type": "integer", "description": "How long to wait for the send (default 30)"}}), &["thread", "text"]),
        tool("retry_send", "Puts a failed message back in the outbox.", json!({"local_id": {"type": "string"}}), &["local_id"]),
        tool("search", "Hybrid FTS5 + SIMD vector search over every message.", json!({"text": {"type": "string"}, "limit": limit}), &["text"]),
        tool("palette", "Mini Mode fuzzy `/` command and `@` person/thread palette.", json!({"query": {"type": "string"}, "limit": limit}), &["query"]),
        tool("salient", "Top threads ranked by lazy exponential-decay salience.", json!({"limit": limit}), &[]),
        tool("people", "Stitches cross-channel participants into unified people with active bitemporal facts.", json!({}), &[]),
        tool("load_older", "Fetches older messages for a thread from its network.", json!({"thread": thread, "limit": limit}), &["thread"]),
        tool("mark_read", "Marks a thread read here and on its network.", json!({"thread": thread}), &["thread"]),
        tool("pin_thread", "Pins or unpins a thread.", json!({"thread": thread, "pinned": {"type": "boolean"}}), &["thread", "pinned"]),
        tool("wait_for_events", "Waits and reports what changed: account states, updated threads, new messages with text, typing. Use after sending or to watch a sync.", json!({
            "seconds": {"type": "integer", "description": "How long to listen (default 10, max 120)"}, "max_batches": limit}), &[]),
        tool("sign_in_start", "Starts adding an account. Returns the first step and a flow id for sign_in_next. Networks: gmail, discord, messages, claude, claude-projects, gemini-ultra, openai, gemini, claude-code, codex, chatgpt-history, sandbox (offline test network).", json!({"network": {"type": "string"}}), &["network"]),
        tool("sign_in_next", "Continues a sign-in. With no input it waits for the step in progress (browser, QR scan, emoji tap). Give `secret` for ask_secret, `cookies` for web_sign_in, or `cancel`.", json!({
            "flow": {"type": "string"}, "secret": {"type": "string"}, "cookies": {"type": "object", "additionalProperties": {"type": "string"}}, "cancel": {"type": "boolean"}}), &["flow"]),
        tool("remove_account", "Removes an account and its keychain entry; delete_data also drops its messages.", json!({"account": {"type": "string"}, "delete_data": {"type": "boolean"}}), &["account"]),
        tool("ai_ask", "Answers a question from the messages stored locally, citing them.", json!({"question": {"type": "string"}, "provider": provider}), &["question"]),
        tool("ai_draft", "Drafts a reply in the person's voice and saves it as the thread's draft (doesn't send).", json!({"thread": thread, "instruction": {"type": "string"}, "provider": provider}), &["thread"]),
        tool("ai_summarise", "Summarises a thread.", json!({"thread": thread, "provider": provider}), &["thread"]),
        tool("ai_chat", "Starts a new chat with an AI account and returns its reply.", json!({"provider": provider, "text": {"type": "string"}}), &["provider", "text"]),
        tool("google_home_sign_in", "Opens Google's sign-in on the Mac to connect Google Home (lights, plugs, thermostats, speakers, routines). Free; uses the private API home.google.com uses.", json!({}), &[]),
        tool("sandbox_say", "On the offline sandbox network, makes the other person in a thread send a message, as if it arrived from the network.", json!({"thread": thread, "text": {"type": "string"}, "from": {"type": "string"}}), &["thread", "text"]),
    ]
    .into_iter()
    .chain(builtin_tools().iter().cloned())
    .chain(shhh_google_home::plugin::tools().map(|(name, description, input)| json!({"name": name, "description": description, "inputSchema": input})))
    .chain(crate::plugins::tools().into_iter().map(|(name, description, input)| json!({"name": name, "description": description, "inputSchema": input})))
    .collect()
}

/// The built-in messaging plugins' own tools (Discord, Google Messages, Gmail), named
/// `<plugin>__<tool>` like every other plugin's, from their `plugin.json`.
fn builtin_tools() -> &'static [Value] {
    static TOOLS: std::sync::OnceLock<Box<[Value]>> = std::sync::OnceLock::new();
    TOOLS.get_or_init(|| {
        [shhh_discord::plugin::manifest(), shhh_gm::plugin::manifest(), shhh_gmail::plugin::manifest()]
            .iter()
            .flat_map(|m| {
                let prefix = m.id.as_str().replace('-', "_");
                m.contributes.tools.iter().map(move |t| {
                    json!({
                        "name": format!("{prefix}__{}", t.name),
                        "description": format!("[{}] {}", m.name, t.description),
                        "inputSchema": t.input.clone().unwrap_or_else(|| json!({"type": "object", "properties": {}})),
                    })
                })
            })
            .collect()
    })
}

/// Runs a built-in messaging plugin's tool. `None` when `name` isn't one.
async fn builtin_call(engine: &shhh_sync::EngineHandle, name: &str, a: &Value) -> Option<OpResult> {
    let (plugin, tool) = name.split_once("__")?;
    let raw = match plugin {
        "discord" => shhh_discord::plugin::call(engine, tool, a).await.map(|v| *v).map_err(|e| e.to_string()),
        "google_messages" => shhh_gm::plugin::call(engine, tool, a).await.map_err(|e| e.to_string()).and_then(|r| parse_raw(&r)),
        "gmail" => shhh_gmail::plugin::call(engine, tool, a).await.map_err(|e| e.to_string()).and_then(|r| parse_raw(&r)),
        _ => return None,
    };
    Some(raw)
}

fn parse_raw(raw: &serde_json::value::RawValue) -> OpResult {
    serde_json::from_str(raw.get()).map_err(|e| e.to_string())
}

/// Whether a call reaches other people or changes what they see (a send, a reaction, an
/// edit or delete), opens a lock, or deletes an account's messages: held for a voice task the
/// person hasn't given the go-ahead for ([`crate::harness::held`]).
pub(crate) fn reaches_out(name: &str, a: &Value) -> bool {
    let tool = name.rsplit_once("__").map_or(name, |(_, t)| t);
    matches!(
        tool,
        "send_message" | "send_text" | "send_email" | "reply" | "forward" | "retry_send" | "react" | "edit_message" | "delete_message"
    ) || (name == "home_control" && a["action"] == "unlock")
        || (name == "remove_account" && a["delete_data"] == true)
}

/// The tools a voice conversation's workers may call: every tool Shhh has, and every plugin's
/// ([`crate::plugins`]). Each is `(name, description, parameters)`.
pub fn voice_tools() -> impl Iterator<Item = (String, String, Value)> {
    tools().into_iter().filter_map(|mut t| {
        let name = t["name"].as_str()?.to_owned();
        let description = t["description"].as_str().unwrap_or_default().to_owned();
        Some((name, description, t["inputSchema"].take()))
    })
}

/// Runs one of [`voice_tools`] on the app's own engine.
pub async fn call_tool(ops: Ops, name: &str, args: &Value) -> OpResult {
    Server::new(ops, "app").call(name, args).await
}

fn s<'a>(a: &'a Value, k: &str) -> Option<&'a str> {
    a.get(k).and_then(Value::as_str)
}

fn n(a: &Value, k: &str, default: u64) -> u64 {
    a.get(k).and_then(Value::as_u64).unwrap_or(default)
}

fn need<'a>(a: &'a Value, k: &str) -> Result<&'a str, String> {
    s(a, k).filter(|v| !v.is_empty()).ok_or_else(|| format!("missing `{k}`"))
}

impl Server {
    fn new(ops: Ops, host: &'static str) -> Server {
        Server {
            ops,
            host,
            flows: Mutex::default(),
            run: std::sync::OnceLock::new(),
            worker: crate::harness::asks::worker(),
            left: tokio::sync::watch::Sender::new(false),
        }
    }

    /// Runs a tool, keeping private conversations out of what it's asked and what it answers.
    async fn call(&self, name: &str, a: &Value) -> OpResult {
        let private = crate::privacy::Private::load(&self.ops.engine).await?;
        private.refuse(a)?;
        let mut answer = self.run_tool(name, a).await?;
        private.strip(&mut answer);
        Ok(answer)
    }

    async fn run_tool(&self, name: &str, a: &Value) -> OpResult {
        let o = &self.ops;
        let wait = Duration::from_secs(n(a, "wait_seconds", 30).min(300));
        match name {
            "status" => o.status().await,
            "doctor" => o.doctor().await,
            "logs" => Ok(json!(crate::logs::tail(n(a, "lines", 80) as usize))),
            "inbox" => {
                o.inbox(a["unread"].as_bool().unwrap_or(false), s(a, "channel"), s(a, "text").unwrap_or(""), n(a, "limit", 30) as u32)
                    .await
            }
            "read_thread" => o.read(need(a, "thread")?, n(a, "limit", 40) as u32, a["mark_read"].as_bool().unwrap_or(false)).await,
            // A voice task the user hasn't confirmed a send for may be what is calling.
            n if reaches_out(n, a) && crate::harness::held(self.run.get().map(|r| &**r)) => {
                Err("Not done: the user hasn't confirmed. Answer with what you would send or do, and to whom, instead.".into())
            }
            "send_message" => o.send(need(a, "thread")?, need(a, "text")?, s(a, "reply_to"), wait).await,
            "retry_send" => o.retry(need(a, "local_id")?).await,
            "search" => o.search(need(a, "text")?, n(a, "limit", 20) as u32).await,
            "palette" => o.palette(s(a, "query").unwrap_or(""), n(a, "limit", 12) as usize).await,
            "salient" => o.salient(n(a, "limit", 10) as usize).await,
            "people" => o.people().await,
            "load_older" => o.backfill(need(a, "thread")?, n(a, "limit", 50) as u32).await,
            "mark_read" => o.mark_read(need(a, "thread")?).await,
            "pin_thread" => o.pin(need(a, "thread")?, a["pinned"].as_bool().unwrap_or(true)).await,
            "wait_for_events" => o.events(n(a, "seconds", 10).min(600), n(a, "max_batches", 1000) as usize).await,
            "remove_account" => o.remove(need(a, "account")?, a["delete_data"].as_bool().unwrap_or(false)).await,
            "ai_ask" => o.ask(need(a, "question")?, s(a, "provider")).await,
            "ai_draft" => o.draft(need(a, "thread")?, s(a, "instruction"), s(a, "provider")).await,
            "ai_summarise" => o.summarise(need(a, "thread")?, s(a, "provider")).await,
            "ai_chat" => o.chat(need(a, "provider")?, need(a, "text")?, Duration::from_secs(120)).await,
            "google_home_sign_in" => {
                let devices = shhh_google_home::sign_in(&o.engine).await?;
                Ok(json!({"signed_in": true, "devices": devices}))
            }
            n if n.starts_with("home_") => shhh_google_home::plugin::call(&o.engine, n, a).await,
            "browser_open" | "browser_cdp" | "browser_events" | "browser_close" if self.host != "app" => {
                Err("Shhh Browser runs inside the Shhh app: start Shhh, then try again.".into())
            }
            ASK_USER if self.host != "app" => Err("Questions show inside the Shhh app: start Shhh, then try again.".into()),
            ASK_USER => {
                let mut left = self.left.subscribe();
                tokio::select! {
                    answer = crate::harness::asks::call(a, self.worker) => answer,
                    _ = left.wait_for(|left| *left) => Err("nobody is waiting for the answer".into()),
                }
            }
            "browser_open" => crate::browser_agent::open(s(a, "url").filter(|u| !u.is_empty()), s(a, "size")).await,
            "browser_cdp" => {
                let params = a.get("params").filter(|p| p.is_object()).cloned().unwrap_or_else(|| json!({}));
                crate::browser_agent::cdp(need(a, "method")?, params, Duration::from_secs(n(a, "timeout_seconds", 30).clamp(1, 120))).await
            }
            "browser_events" => Ok(json!(crate::browser::events(s(a, "method_prefix").unwrap_or(""), n(a, "limit", 100).min(500) as usize))),
            "browser_close" => {
                crate::browser::ask(crate::browser::Ask::Close);
                Ok(json!({"closing": true}))
            }
            "sandbox_say" => o.sandbox_say(need(a, "thread")?, need(a, "text")?, s(a, "from")).await,
            "sign_in_start" => {
                let (channel, variant) = ops::network(need(a, "network")?)?;
                crate::backend::note_added(channel, variant);
                let mut flow = o.engine.login(channel, variant).map_err(|e| e.to_string())?;
                let step = flow.next(None).await;
                let id = format!("flow{}", shhh_core::local_id());
                let out = ops::step_json(&step);
                if !is_final(&out) {
                    if let Some(url) = out["url"].as_str().filter(|_| out["step"] == "open_browser") {
                        // Opens on the machine running Shhh, where the loopback redirect lands.
                        shhh_sync::oauth::open_in_browser(url);
                    }
                    self.flows.lock().await.insert(id.clone(), flow);
                }
                Ok(json!({"flow": id, "step": out}))
            }
            "sign_in_next" => {
                let id = need(a, "flow")?.to_owned();
                let input = if a["cancel"].as_bool().unwrap_or(false) {
                    Some(LoginInput::Cancel)
                } else if let Some(secret) = s(a, "secret") {
                    Some(LoginInput::Secret(secret.to_owned()))
                } else { a.get("cookies").and_then(Value::as_object).map(|c| LoginInput::Cookies(
                        c.iter().filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_owned()))).collect::<BTreeMap<_, _>>(),
                    )) };
                let mut flow = self.flows.lock().await.remove(&id).ok_or("no sign-in with that id (finished or never started)")?;
                // Waiting steps (browser, QR, emoji) can take minutes; give up after ten.
                let step = match tokio::time::timeout(Duration::from_secs(600), flow.next(input)).await {
                    Ok(step) => step,
                    Err(_) => return Err("still waiting after 10 minutes; start again".into()),
                };
                let out = ops::step_json(&step);
                if !is_final(&out) {
                    self.flows.lock().await.insert(id.clone(), flow);
                }
                Ok(json!({"flow": id, "step": out}))
            }
            n if n.contains("__") && let Some(answer) = builtin_call(&o.engine, n, a).await => answer,
            _ => match crate::plugins::call(name, a).await {
                Some(answer) => answer,
                None => Err(format!("no tool called {name}")),
            },
        }
    }

    async fn handle(&self, req: Value) -> Option<Value> {
        let id = req.get("id").cloned();
        let method = req["method"].as_str().unwrap_or_default();
        let result: Result<Value, (i64, String)> = match method {
            "initialize" => Ok(json!({
                "protocolVersion": req["params"]["protocolVersion"].as_str().unwrap_or(PROTOCOL),
                "capabilities": {"tools": {}},
                "serverInfo": {"name": "shhh", "version": env!("CARGO_PKG_VERSION")},
                "instructions": format!(
                    "Shhh's backend: every account (Gmail, Discord, Google Messages/Fi, AI) in one local store. \
                     Call status first. Use sign_in_start with network=sandbox to try everything offline. \
                     Served by {}, data folder {}.",
                    if self.host == "app" { "the running Shhh app (changes show in its window)" } else { "shhh-cli's own engine (the app isn't running)" },
                    crate::backend::data_dir().display()
                ),
            })),
            "ping" => Ok(json!({})),
            "tools/list" => Ok(json!({"tools": tools()})),
            "tools/call" => {
                let name = req["params"]["name"].as_str().unwrap_or_default();
                let args = req["params"].get("arguments").cloned().unwrap_or_else(|| json!({}));
                tracing::info!(tool = name, "mcp call");
                let (text, is_error) = match self.call(name, &args).await {
                    // A screenshot: an image, not a wall of base64.
                    Ok(v) if v.get(crate::browser_agent::IMAGE).is_some() => {
                        let img = &v[crate::browser_agent::IMAGE];
                        return id.map(|id| json!({"jsonrpc": "2.0", "id": id, "result": {"content": [{"type": "image", "data": img["data"], "mimeType": img["mimeType"]}], "isError": false}}));
                    }
                    Ok(v) => (serde_json::to_string_pretty(&v).unwrap_or_default(), false),
                    Err(e) => (e, true),
                };
                Ok(json!({"content": [{"type": "text", "text": text}], "isError": is_error}))
            }
            m if m.starts_with("notifications/") => return None,
            _ => Err((-32601, format!("method not found: {method}"))),
        };
        let id = id?;
        Some(match result {
            Ok(r) => json!({"jsonrpc": "2.0", "id": id, "result": r}),
            Err((code, message)) => json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}}),
        })
    }
}

fn is_final(step: &Value) -> bool {
    matches!(step["step"].as_str(), Some("done" | "failed"))
}

/// Serves until stdin closes. Requests run concurrently, so a long wait (sign-in, events)
/// doesn't hold up other calls.
pub async fn serve(ops: Ops) -> Result<(), String> {
    serve_io(ops, "cli", tokio::io::stdin(), tokio::io::stdout()).await
}

/// Serves one MCP connection over any byte stream until the reader closes.
pub async fn serve_io<R, W>(ops: Ops, host: &'static str, reader: R, writer: W) -> Result<(), String>
where
    R: tokio::io::AsyncRead + Unpin,
    W: tokio::io::AsyncWrite + Unpin + Send + 'static,
{
    let server = std::sync::Arc::new(Server::new(ops, host));
    let (tx, mut rx) = tokio::sync::mpsc::channel::<Value>(64);
    let writer = tokio::spawn(async move {
        let mut out = writer;
        while let Some(v) = rx.recv().await {
            let mut line = serde_json::to_vec(&v).unwrap_or_default();
            line.push(b'\n');
            if out.write_all(&line).await.is_err() {
                break;
            }
            let _ = out.flush().await;
        }
    });
    let mut lines = BufReader::new(reader).lines();
    while let Ok(Some(line)) = lines.next_line().await {
        if line.trim().is_empty() {
            continue;
        }
        let req: Value = match serde_json::from_str(&line) {
            Ok(v) => v,
            Err(e) => {
                let _ = tx.send(json!({"jsonrpc": "2.0", "id": null, "error": {"code": -32700, "message": e.to_string()}})).await;
                continue;
            }
        };
        // Read in order, before any call on this connection is answered.
        if req["method"] == RUN_NOTE {
            if let Some(run) = req["params"]["run"].as_str() {
                let _ = server.run.set(run.into());
            }
            continue;
        }
        let (server, tx) = (server.clone(), tx.clone());
        tokio::spawn(async move {
            if let Some(resp) = server.handle(req).await {
                let _ = tx.send(resp).await;
            }
        });
    }
    server.left.send_replace(true);
    drop(tx);
    let _ = writer.await;
    Ok(())
}

/// Where the running app listens for agents: `mcp.sock` in the data folder.
pub fn socket_path() -> std::path::PathBuf {
    crate::backend::data_dir().join("mcp.sock")
}

/// Called by the app once its engine is up: serves MCP on [`socket_path`] for as long as the
/// app runs, so `shhh-cli mcp` can drive this engine instead of starting a second one.
#[cfg(unix)]
pub fn listen(ops: Ops) {
    use std::os::unix::fs::PermissionsExt;
    let path = socket_path();
    tokio::spawn(async move {
        if tokio::net::UnixStream::connect(&path).await.is_ok() {
            tracing::warn!(path = %path.display(), "another Shhh already serves MCP here; not taking over");
            return;
        }
        // Left over from a run that didn't exit cleanly.
        let _ = std::fs::remove_file(&path);
        let listener = match tokio::net::UnixListener::bind(&path) {
            Ok(l) => l,
            Err(e) => {
                tracing::warn!(error = %e, path = %path.display(), "couldn't serve MCP on a socket");
                return;
            }
        };
        let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
        tracing::info!(path = %path.display(), "serving MCP for agents");
        loop {
            match listener.accept().await {
                Ok((stream, _)) => {
                    let ops = ops.clone();
                    tokio::spawn(async move {
                        let (r, w) = stream.into_split();
                        let _ = serve_io(ops, "app", r, w).await;
                    });
                }
                Err(e) => {
                    tracing::warn!(error = %e, "MCP socket accept failed");
                    tokio::time::sleep(Duration::from_secs(1)).await;
                }
            }
        }
    });
}

#[cfg(not(unix))]
pub fn listen(_ops: Ops) {}

/// If the app is running, pipes stdio to its MCP socket and returns `Some` once the agent
/// disconnects. `None` means nothing is listening, so the caller should serve on its own.
#[cfg(unix)]
pub async fn proxy_to_app() -> Option<Result<(), String>> {
    let stream = tokio::net::UnixStream::connect(socket_path()).await.ok()?;
    tracing::info!("mcp: relaying to the running app");
    let (mut r, mut w) = stream.into_split();
    // Serving a delegated run: tell the app which, so a hold on its sends covers it alone.
    if let Ok(run) = std::env::var(crate::harness::RUN_ENV) {
        let note = json!({"jsonrpc": "2.0", "method": RUN_NOTE, "params": {"run": run}});
        if w.write_all(format!("{note}\n").as_bytes()).await.is_err() {
            return Some(Err("the app closed the connection".into()));
        }
    }
    let up = async move {
        let _ = tokio::io::copy(&mut tokio::io::stdin(), &mut w).await;
        let _ = w.shutdown().await;
    };
    let mut down = tokio::spawn(async move {
        let mut out = tokio::io::stdout();
        let _ = tokio::io::copy(&mut r, &mut out).await;
        let _ = out.flush().await;
    });
    // The agent closing stdin lets the app finish answering; the app going away ends it at once.
    tokio::select! {
        _ = &mut down => {}
        _ = up => { let _ = down.await; }
    }
    Some(Ok(()))
}

#[cfg(not(unix))]
pub async fn proxy_to_app() -> Option<Result<(), String>> {
    None
}

/// Calls one tool in the running app (over `mcp.sock`), so a CLI change lands in the app's own
/// engine instead of a second one the app would overwrite. `None`: the app isn't running.
#[cfg(unix)]
pub async fn call_app(tool: &str, args: Value) -> Option<Result<Value, String>> {
    let stream = tokio::net::UnixStream::connect(socket_path()).await.ok()?;
    let (r, mut w) = stream.into_split();
    let mut lines = BufReader::new(r).lines();
    let reqs = [
        json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": PROTOCOL, "capabilities": {}, "clientInfo": {"name": "shhh-cli", "version": env!("CARGO_PKG_VERSION")}}}),
        json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
        json!({"jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": {"name": tool, "arguments": args}}),
    ];
    for r in reqs {
        if w.write_all(format!("{r}\n").as_bytes()).await.is_err() {
            return Some(Err("the app closed the connection".into()));
        }
    }
    let answer = async {
        while let Ok(Some(line)) = lines.next_line().await {
            let Ok(v) = serde_json::from_str::<Value>(&line) else { continue };
            if v["id"] != 2 {
                continue;
            }
            let text = v["result"]["content"][0]["text"].as_str().unwrap_or_default().to_owned();
            return if v["result"]["isError"] == true || v.get("error").is_some() {
                Err(if text.is_empty() { v["error"]["message"].as_str().unwrap_or("the app refused").to_owned() } else { text })
            } else {
                Ok(serde_json::from_str(&text).unwrap_or(Value::String(text)))
            };
        }
        Err("the app didn't answer".to_owned())
    };
    Some(tokio::time::timeout(Duration::from_secs(60), answer).await.unwrap_or_else(|_| Err("the app didn't answer in time".into())))
}

#[cfg(not(unix))]
pub async fn call_app(_tool: &str, _args: Value) -> Option<Result<Value, String>> {
    None
}
