//! The plugin host: plugins register tools, and the AI calls them.
//!
//! Every `mcp` and `script` plugin that is on (the official ones that aren't planned, plus any
//! folder with a `plugin.json` under `<data folder>/plugins` or `$SHHH_PLUGINS_DIR`) adds its
//! tools: the ones its manifest declares, and for MCP plugins every tool its server lists. They
//! reach the AI three ways, all through [`tools`] and [`call`]: the app's MCP server
//! ([`crate::mcp`], which coding agents get through `shhh-cli mcp`), the model workers
//! ([`crate::harness`]), and the voice model. A tool's name is `<plugin>__<tool>`.
//!
//! Plugins sleep until used. An MCP plugin starts on its first call (or once, the first time
//! its tools aren't known yet, so they can be listed), and stops after [`IDLE`] unused. What
//! its server listed is kept in `plugin-tools.json`, so the AI sees its tools while it sleeps.
//! Built-in plugins (Discord, Google Messages, Gmail, Google Home) are the app's own tools, and
//! ACP plugins are workers, so neither is here.

mod mcp;
mod script;

use std::collections::{BTreeMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock, RwLock};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use shhh_plugin::contribute::Tool;
use shhh_plugin::{Manifest, Runtime, Stage};
use tokio::sync::Mutex;

/// An MCP plugin unused this long is stopped.
const IDLE: Duration = Duration::from_secs(10 * 60);
/// A plugin that failed to start isn't tried again for this long.
const RETRY: Duration = Duration::from_secs(60);
/// How long [`warm`] waits for new plugins to list their tools.
const WARM_LIMIT: Duration = Duration::from_secs(30);
/// The longest tool name models take.
const NAME_CAP: usize = 64;
/// Joins a plugin's id and its tool's name.
const SEP: &str = "__";

// ── An MCP plugin's connection ─────────────────────────────────────────────────────────────

/// Where an MCP plugin's server is.
enum Conn {
    /// Not running.
    Asleep,
    /// Running; last used at `used`.
    Up { client: Arc<mcp::Client>, used: Instant },
    /// Didn't start, at `at`; not tried again until [`RETRY`] has passed.
    Failed { reason: Box<str>, at: Instant },
}

enum ConnEvent {
    /// A call needs the server, at `now`.
    Want { now: Instant },
    /// The server started.
    Started { client: Arc<mcp::Client>, now: Instant },
    /// It didn't start.
    StartFailed { reason: Box<str>, now: Instant },
    /// A call went through, at `now`.
    Used { now: Instant },
    /// The server stopped answering.
    Died,
    /// The idle timer came due at `now`.
    IdleDue { now: Instant },
}

enum ConnEffect {
    /// Start the server, then feed back `Started` or `StartFailed`.
    Start,
    /// Use this running server.
    Use(Arc<mcp::Client>),
    /// Say why it can't be used.
    Refuse(Box<str>),
    /// Feed back `IdleDue` after this long.
    ArmIdle(Duration),
}

fn step(conn: &mut Conn, event: ConnEvent) -> Vec<ConnEffect> {
    let (next, fx) = match (std::mem::replace(conn, Conn::Asleep), event) {
        (Conn::Up { client, .. }, ConnEvent::Want { now }) if client.alive() => {
            (Conn::Up { client: client.clone(), used: now }, vec![ConnEffect::Use(client)])
        }
        (Conn::Failed { reason, at }, ConnEvent::Want { now }) if now.duration_since(at) < RETRY => {
            (Conn::Failed { reason: reason.clone(), at }, vec![ConnEffect::Refuse(reason)])
        }
        (_, ConnEvent::Want { .. }) => (Conn::Asleep, vec![ConnEffect::Start]),
        (_, ConnEvent::Started { client, now }) => {
            (Conn::Up { client: client.clone(), used: now }, vec![ConnEffect::Use(client), ConnEffect::ArmIdle(IDLE)])
        }
        (_, ConnEvent::StartFailed { reason, now }) => {
            (Conn::Failed { reason: reason.clone(), at: now }, vec![ConnEffect::Refuse(reason)])
        }
        (Conn::Up { client, .. }, ConnEvent::Used { now }) => (Conn::Up { client, used: now }, vec![]),
        (Conn::Up { .. }, ConnEvent::Died) => (Conn::Asleep, vec![]),
        (Conn::Up { client, used }, ConnEvent::IdleDue { now }) => {
            let idle = now.duration_since(used);
            if idle >= IDLE {
                // Dropping the client stops the process.
                (Conn::Asleep, vec![])
            } else {
                (Conn::Up { client, used }, vec![ConnEffect::ArmIdle(IDLE - idle)])
            }
        }
        (same, _) => (same, vec![]),
    };
    *conn = next;
    fx
}

// ── The host ───────────────────────────────────────────────────────────────────────────────

struct Plugin {
    manifest: Manifest,
    /// The plugin's folder; official plugins have none.
    dir: Option<PathBuf>,
    conn: Mutex<Conn>,
}

/// One tool the AI can call.
#[derive(Clone)]
struct Exposed {
    name: Box<str>,
    plugin: usize,
    tool: Tool,
}

struct Host {
    plugins: Vec<Arc<Plugin>>,
    /// Every plugin's tools: declared, then what its server listed (live or remembered).
    tools: RwLock<Vec<Exposed>>,
}

fn host() -> &'static Host {
    static HOST: OnceLock<Host> = OnceLock::new();
    HOST.get_or_init(|| {
        let plugins: Vec<Arc<Plugin>> = discover()
            .into_iter()
            .map(|(manifest, dir)| Arc::new(Plugin { manifest, dir, conn: Mutex::new(Conn::Asleep) }))
            .collect();
        let remembered = read_cache();
        let host = Host { plugins, tools: RwLock::new(Vec::new()) };
        host.rebuild(&remembered);
        host
    })
}

impl Host {
    /// Rebuilds the tool list from the manifests and `listed` (what servers listed, by plugin).
    fn rebuild(&self, listed: &BTreeMap<String, Vec<Tool>>) {
        let mut all = Vec::new();
        for (i, p) in self.plugins.iter().enumerate() {
            let declared = p.manifest.contributes.tools.iter();
            let extra = listed
                .get(p.manifest.id.as_str())
                .into_iter()
                .flatten()
                .filter(|t| !p.manifest.contributes.tools.iter().any(|d| d.name == t.name));
            for tool in declared.chain(extra) {
                all.push(Exposed { name: exposed_name(p.manifest.id.as_str(), &tool.name), plugin: i, tool: tool.clone() });
            }
        }
        let mut tools = self.tools.write().unwrap_or_else(|e| e.into_inner());
        *tools = all;
    }

    fn find(&self, name: &str) -> Option<Exposed> {
        let tools = self.tools.read().unwrap_or_else(|e| e.into_inner());
        tools.iter().find(|t| &*t.name == name).cloned()
    }

    /// Starts `plugin`'s server if it must, and returns it.
    async fn server(&self, plugin: &Arc<Plugin>) -> Result<Arc<mcp::Client>, String> {
        let Runtime::Mcp { command, args } = &plugin.manifest.runtime else {
            return Err("not an MCP plugin".into());
        };
        let mut conn = plugin.conn.lock().await;
        let mut queue: VecDeque<ConnEffect> = step(&mut conn, ConnEvent::Want { now: Instant::now() }).into();
        let mut result = Err("the plugin isn't running".to_owned());
        while let Some(effect) = queue.pop_front() {
            match effect {
                ConnEffect::Use(client) => result = Ok(client),
                ConnEffect::Refuse(reason) => result = Err(reason.into()),
                ConnEffect::ArmIdle(after) => {
                    tokio::spawn(idle_timer(plugin.clone(), after));
                }
                ConnEffect::Start => {
                    tracing::info!(plugin = %plugin.manifest.id, "starting a plugin");
                    let started = Box::pin(mcp::Client::start(command, args)).await;
                    let now = Instant::now();
                    let event = match started {
                        Ok((client, listed)) => {
                            self.remember(plugin.manifest.id.as_str(), listed);
                            ConnEvent::Started { client: Arc::new(client), now }
                        }
                        Err(reason) => {
                            crate::problems::report(format!("The {} plugin didn't start: {reason}", plugin.manifest.name));
                            ConnEvent::StartFailed { reason: reason.into(), now }
                        }
                    };
                    queue.extend(step(&mut conn, event));
                }
            }
        }
        result
    }

    /// Keeps what `plugin`'s server listed, in memory and on disk.
    fn remember(&self, plugin: &str, listed: Box<[Tool]>) {
        let mut cache = read_cache();
        cache.insert(plugin.to_owned(), listed.into_vec());
        write_cache(&cache);
        self.rebuild(&cache);
    }
}

async fn idle_timer(plugin: Arc<Plugin>, mut after: Duration) {
    loop {
        tokio::time::sleep(after).await;
        let mut conn = plugin.conn.lock().await;
        let fx = step(&mut conn, ConnEvent::IdleDue { now: Instant::now() });
        drop(conn);
        match fx.into_iter().find_map(|e| if let ConnEffect::ArmIdle(d) = e { Some(d) } else { None }) {
            Some(d) => after = d,
            None => {
                tracing::info!(plugin = %plugin.manifest.id, "stopped an idle plugin");
                return;
            }
        }
    }
}

// ── What the rest of the app uses ──────────────────────────────────────────────────────────

/// Every plugin tool as `(name, description, input schema)`.
pub fn tools() -> Vec<(String, String, Value)> {
    let h = host();
    let tools = h.tools.read().unwrap_or_else(|e| e.into_inner());
    tools
        .iter()
        .map(|t| {
            let plugin = &h.plugins[t.plugin].manifest.name;
            let input = t.tool.input.clone().unwrap_or_else(|| json!({ "type": "object", "properties": {} }));
            (t.name.to_string(), format!("[{plugin}] {}", t.tool.description), input)
        })
        .collect()
}

/// Calls plugin tool `name`. `None` when no plugin has a tool by that name.
pub async fn call(name: &str, args: &Value) -> Option<Result<Value, String>> {
    let h = host();
    let exposed = h.find(name)?;
    let plugin = h.plugins[exposed.plugin].clone();
    tracing::info!(plugin = %plugin.manifest.id, tool = %exposed.tool.name, "plugin tool call");
    Some(match &plugin.manifest.runtime {
        Runtime::Mcp { .. } => match h.server(&plugin).await {
            Ok(client) => {
                let answer = client.call(&exposed.tool.name, args).await;
                let mut conn = plugin.conn.lock().await;
                let event = if client.alive() { ConnEvent::Used { now: Instant::now() } } else { ConnEvent::Died };
                step(&mut conn, event);
                answer
            }
            Err(e) => Err(e),
        },
        Runtime::Script { .. } => match &plugin.dir {
            Some(dir) => script::call(dir.clone(), plugin.manifest.clone(), &exposed.tool.name, args.clone()).await,
            None => Err("this plugin has no folder".into()),
        },
        Runtime::Builtin { .. } | Runtime::Acp { .. } => Err("this plugin has no tools here".into()),
    })
}

/// Starts each MCP plugin whose tools aren't known yet, so they can be listed, and waits for
/// them up to [`WARM_LIMIT`] (they keep starting after that). Call it before the AI is given
/// its tools; plugins already known stay asleep.
pub async fn warm() {
    let h = host();
    let known = read_cache();
    let mut starting = tokio::task::JoinSet::new();
    for plugin in &h.plugins {
        let unknown = matches!(plugin.manifest.runtime, Runtime::Mcp { .. }) && !known.contains_key(plugin.manifest.id.as_str());
        if unknown {
            let plugin = plugin.clone();
            starting.spawn(async move {
                let _ = host().server(&plugin).await;
            });
        }
    }
    let all = async { while starting.join_next().await.is_some() {} };
    if tokio::time::timeout(WARM_LIMIT, all).await.is_err() {
        starting.detach_all();
    }
}

/// The plugins that are on, and what each runs, for `shhh-cli plugins`.
pub fn list() -> Value {
    let h = host();
    let tools = tools();
    let plugins: Vec<Value> = h
        .plugins
        .iter()
        .map(|p| {
            let prefix = format!("{}{SEP}", p.manifest.id.as_str().replace('-', "_"));
            json!({
                "id": p.manifest.id.as_str(),
                "name": &*p.manifest.name,
                "runtime": match p.manifest.runtime { Runtime::Mcp { .. } => "mcp", Runtime::Script { .. } => "script", _ => "other" },
                "folder": p.dir.as_ref().map(|d| d.display().to_string()),
                "tools": tools.iter().filter(|(n, ..)| n.starts_with(&prefix)).map(|(n, ..)| n.as_str()).collect::<Vec<_>>(),
            })
        })
        .collect();
    json!({ "plugins": plugins })
}

// ── Finding plugins ────────────────────────────────────────────────────────────────────────

/// The `mcp` and `script` plugins that are on: official ones not still planned, then local
/// ones (a local plugin with an official plugin's id replaces it).
fn discover() -> Vec<(Manifest, Option<PathBuf>)> {
    let mut found: Vec<(Manifest, Option<PathBuf>)> = shhh_plugin::catalog::official()
        .into_iter()
        .filter(|m| m.stage != Stage::Planned && matches!(m.runtime, Runtime::Mcp { .. } | Runtime::Script { .. }))
        .map(|m| (m, None))
        .collect();
    let mut dirs = vec![crate::backend::data_dir().join("plugins")];
    if let Some(extra) = std::env::var_os("SHHH_PLUGINS_DIR") {
        dirs.push(PathBuf::from(extra));
    }
    for dir in dirs {
        for (manifest, folder) in local(&dir) {
            found.retain(|(m, _)| m.id != manifest.id);
            found.push((manifest, Some(folder)));
        }
    }
    found
}

/// Each `<dir>/<plugin>/plugin.json` with tools to offer.
fn local(dir: &Path) -> Vec<(Manifest, PathBuf)> {
    let Ok(entries) = std::fs::read_dir(dir) else { return Vec::new() };
    let mut out = Vec::new();
    for entry in entries.flatten() {
        let folder = entry.path();
        let Ok(text) = std::fs::read_to_string(folder.join("plugin.json")) else { continue };
        match Manifest::from_json(&text) {
            Ok(m) if matches!(m.runtime, Runtime::Mcp { .. } | Runtime::Script { .. }) => out.push((m, folder)),
            Ok(_) => {}
            Err(e) => crate::problems::report(format!("The plugin in {} has a bad plugin.json: {e}", folder.display())),
        }
    }
    out
}

/// `<plugin>__<tool>`, in the letters tool names allow, at most [`NAME_CAP`] long.
fn exposed_name(plugin: &str, tool: &str) -> Box<str> {
    let mut name = String::with_capacity(plugin.len() + SEP.len() + tool.len());
    let clean = |c: char| if c.is_ascii_alphanumeric() || c == '_' { c } else { '_' };
    name.extend(plugin.chars().map(clean));
    name.push_str(SEP);
    name.extend(tool.chars().map(clean));
    name.truncate(NAME_CAP);
    name.into()
}

fn cache_path() -> PathBuf {
    crate::backend::data_dir().join("plugin-tools.json")
}

fn read_cache() -> BTreeMap<String, Vec<Tool>> {
    std::fs::read(cache_path()).ok().and_then(|raw| serde_json::from_slice(&raw).ok()).unwrap_or_default()
}

fn write_cache(cache: &BTreeMap<String, Vec<Tool>>) {
    let written = serde_json::to_vec_pretty(cache)
        .map_err(|e| e.to_string())
        .and_then(|raw| std::fs::write(cache_path(), raw).map_err(|e| e.to_string()));
    if let Err(e) = written {
        tracing::warn!(%e, "couldn't keep the plugins' tool lists");
    }
}
