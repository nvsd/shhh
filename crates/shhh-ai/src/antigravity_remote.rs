//! Antigravity Remote Control connector (`ai:antigravity-remote:<email>`).
//!
//! Talks to the user's live Antigravity desktop instance(s) through the official
//! `antigravity.google.com` Remote Control HTTPS RPC proxy
//! (`devtools_jetski_boq_api_proto.ApiService/ListInstances` and `ProxyCommand`),
//! running inside an isolated per-account hidden `shhh-web` window so Google
//! cookies stay fresh and multiple Google accounts coexist cleanly.

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use shhh_core::connector::{
    Connector, ConnectorError, ConnectorInit, EventSink, Outgoing, SendReceipt,
};
use shhh_core::event::{Event, MessageUpsert, ThreadUpsert};
use shhh_core::login::{Login, LoginInput, LoginStep, NewAccount};
use shhh_core::model::{AccountState, MessageStatus, Participant, Part, ThreadKind};
use shhh_core::Channel;
use shhh_sync::web_window::WebWindow;
use tokio::sync::Mutex;

pub const ACCOUNT_WHO: &str = "antigravity-remote";
const REMOTE_URL: &str = "https://antigravity.google.com/remote";
/// Overrides the web API key that the page scripts otherwise read from `antigravity.google.com`.
const API_KEY_ENV: &str = "SHHH_ANTIGRAVITY_API_KEY";
const API_KEY_MISSING: &str = "Antigravity Remote couldn't find the Antigravity web API key on \
     antigravity.google.com. Set SHHH_ANTIGRAVITY_API_KEY to the key the page uses, then reconnect.";
const SESSION_EXPIRED: &str = "Antigravity Remote session expired — sign in again";
const POLL_INTERVAL: Duration = Duration::from_secs(6);
const MAX_THREADS: usize = 40;
const INITIAL_STEP_WINDOW: usize = 120;

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct AntigravityRemoteSecret {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub email: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instance_id: Option<String>,
}

/// Sign-in flow: opens `antigravity.google.com/remote` in an isolated `shhh-web` profile,
/// waits for Google sign-in to complete, and discovers the user's email and active instance.
#[derive(Default)]
pub struct AntigravityRemoteLogin {
    started: bool,
}

#[async_trait]
impl Login for AntigravityRemoteLogin {
    async fn next(&mut self, input: Option<LoginInput>) -> LoginStep {
        match input {
            None if !self.started => {
                self.started = true;
                LoginStep::WebSignIn {
                    url: REMOTE_URL.into(),
                    cookies: Vec::new(),
                    extract_js: Some(sign_in_js()),
                    local_storage: Vec::new(),
                    visible: true,
                }
            }
            Some(LoginInput::Cookies(map)) if flag(&map, "api_key_missing") => LoginStep::Failed {
                reason: API_KEY_MISSING.into(),
            },
            Some(LoginInput::Cookies(map)) => {
                let profile = map
                    .get("__shhh_profile")
                    .cloned()
                    .filter(|s| !s.trim().is_empty());
                let email = map
                    .get("email")
                    .cloned()
                    .filter(|s| !s.trim().is_empty());
                let instance_id = map
                    .get("instance_id")
                    .cloned()
                    .filter(|s| !s.trim().is_empty());
                let instance_name = map
                    .get("instance_name")
                    .cloned()
                    .filter(|s| !s.trim().is_empty());

                let who = match email.as_deref() {
                    Some(e) => format!("{ACCOUNT_WHO}:{e}"),
                    None => ACCOUNT_WHO.to_owned(),
                };
                let handle = email
                    .clone()
                    .or(instance_name)
                    .unwrap_or_else(|| "antigravity.google.com".into());

                let secret = AntigravityRemoteSecret {
                    profile,
                    email,
                    instance_id,
                };
                LoginStep::Done(NewAccount {
                    channel: Channel::Ai,
                    who,
                    label: "Antigravity Remote".into(),
                    handle,
                    secret: serde_json::to_vec(&crate::AiSecret::antigravity_remote(secret))
                        .unwrap_or_default(),
                })
            }
            Some(LoginInput::Cancel) => LoginStep::Failed {
                reason: "Cancelled".into(),
            },
            _ => LoginStep::Failed {
                reason: "Waiting for Antigravity Remote sign-in".into(),
            },
        }
    }
}

pub struct AntigravityRemoteConnector {
    secret: Mutex<AntigravityRemoteSecret>,
    sink: EventSink,
    web: Mutex<Option<WebWindow>>,
    /// Tracks `(step_count, last_modified_time)` per `cascade_id` so we only fetch steps that changed.
    synced: Mutex<HashMap<String, (usize, String)>>,
    /// Active instance id resolved from `ListInstances`.
    active_instance: Mutex<Option<String>>,
}

impl AntigravityRemoteConnector {
    pub fn from_init(init: ConnectorInit, secret: AntigravityRemoteSecret) -> Self {
        let initial_inst = secret.instance_id.clone();
        Self {
            secret: Mutex::new(secret),
            sink: init.sink,
            web: Mutex::new(None),
            synced: Mutex::new(HashMap::new()),
            active_instance: Mutex::new(initial_inst),
        }
    }

    async fn run_js(&self, js: &str, reload: bool) -> Result<BTreeMap<String, String>, ConnectorError> {
        let profile = self.secret.lock().await.profile.clone();
        let mut guard = self.web.lock().await;
        if guard.is_none() {
            let opened = match profile.as_deref() {
                Some(p) => WebWindow::open_profile(p),
                None => WebWindow::open(),
            };
            let w = opened.map_err(|e| ConnectorError::Transient(format!("antigravity-remote web: {e}")))?;
            *guard = Some(w);
        }
        let w = guard.as_mut().unwrap();
        let url = if reload { REMOTE_URL } else { "" };
        match w.ask("Antigravity Remote", url, &[], Some(js), false).await {
            Ok(v) => Ok(v),
            Err(e) => {
                // Drop dead helper so the next attempt respawns cleanly.
                *guard = None;
                Err(ConnectorError::Transient(format!("antigravity-remote web: {e}")))
            }
        }
    }

    async fn resolve_instance(&self, reload: bool) -> Result<String, ConnectorError> {
        let map = self.run_js(&list_instances_js(), reload).await?;
        page_status(&map)?;
        if let Some(err) = map.get("error").filter(|s| !s.is_empty()) {
            return Err(ConnectorError::Transient(err.clone()));
        }
        if let Some(id) = map.get("instance_id").filter(|s| !s.is_empty()) {
            *self.active_instance.lock().await = Some(id.clone());
            return Ok(id.clone());
        }
        if let Some(id) = self.active_instance.lock().await.clone() {
            return Ok(id);
        }
        Err(ConnectorError::Transient(
            "No online Antigravity instance found — enable Remote Control in Antigravity".into(),
        ))
    }

    async fn poll_once(&self, reload: bool) -> Result<(), ConnectorError> {
        let instance_id = match self.active_instance.lock().await.clone() {
            Some(id) if !reload => id,
            _ => self.resolve_instance(reload).await?,
        };

        let synced_snapshot: HashMap<String, (usize, String)> = self.synced.lock().await.clone();
        let js = build_poll_js(&instance_id, &synced_snapshot);
        let map = self.run_js(&js, false).await?;
        page_status(&map)?;
        if let Some(err) = map.get("error").filter(|s| !s.is_empty()) {
            // If instance went offline or changed, re-resolve on next pass.
            if err.contains("404") || err.contains("NOT_FOUND") || err.contains("UNAVAILABLE") {
                *self.active_instance.lock().await = None;
            }
            return Err(ConnectorError::Transient(err.clone()));
        }

        let payload_str = map.get("payload").map(String::as_str).unwrap_or("{}");
        let parsed: PollPayload = serde_json::from_str(payload_str)
            .map_err(|e| ConnectorError::Transient(format!("bad poll payload: {e}")))?;

        let mut synced = self.synced.lock().await;
        for t in parsed.threads {
            let activity = if t.status.contains("RUNNING") {
                "working"
            } else {
                "waiting on you"
            };
            let subtitle = match t.project.as_deref().filter(|p| !p.trim().is_empty()) {
                Some(p) => format!("{} · {activity}", p.trim()),
                None => activity.to_owned(),
            };
            let last_activity = parse_rfc3339_secs(&t.last_modified_time);
            let title = if !t.summary.trim().is_empty() {
                Some(t.summary.trim().to_owned())
            } else {
                t.messages
                    .iter()
                    .find(|m| m.from_me && !m.text.trim().is_empty())
                    .map(|m| truncate_title(&m.text))
            };
            self.sink
                .emit(Event::Thread(ThreadUpsert {
                    remote_id: t.id.clone(),
                    kind: ThreadKind::AiChat,
                    title,
                    subtitle: Some(subtitle),
                    participants: vec![Participant {
                        remote_id: "antigravity".into(),
                        name: "Antigravity".into(),
                        handle: None,
                        is_me: false,
                    }],
                    last_activity,
                    ..Default::default()
                }))
                .await?;

            for m in &t.messages {
                if m.text.trim().is_empty() {
                    continue;
                }
                let sent_at = parse_rfc3339_secs(&m.created_at)
                    .or(last_activity)
                    .unwrap_or_else(now_secs);
                self.sink
                    .emit(Event::Message(MessageUpsert {
                        remote_id: format!("agr:{}:{}", t.id, m.step_index),
                        thread: t.id.clone(),
                        sender: (!m.from_me).then(|| "antigravity".into()),
                        sender_name: if m.from_me { String::new() } else { "Antigravity".into() },
                        from_me: m.from_me,
                        sent_at,
                        parts: vec![Part::text(&m.text)],
                        status: MessageStatus::Sent,
                        ai: !m.from_me,
                        historical: t.historical,
                        ..Default::default()
                    }))
                    .await?;
            }

            synced.insert(t.id, (t.step_count, t.last_modified_time));
        }

        Ok(())
    }
}

#[async_trait]
impl Connector for AntigravityRemoteConnector {
    fn channel(&self) -> Channel {
        Channel::Ai
    }

    async fn run(self: Arc<Self>, _cursor: Option<String>) -> Result<(), ConnectorError> {
        let mut first = true;
        let mut retried_auth = false;
        loop {
            match self.poll_once(first).await {
                Ok(()) => {
                    if first {
                        self.sink
                            .emit(Event::Account {
                                state: AccountState::Live,
                            })
                            .await?;
                        first = false;
                    }
                    retried_auth = false;
                    tokio::time::sleep(POLL_INTERVAL).await;
                }
                Err(ConnectorError::NeedsSignIn(msg)) => {
                    if !retried_auth {
                        retried_auth = true;
                        tracing::info!("antigravity-remote auth hiccup; reloading page once to refresh Google cookies");
                        first = true;
                        tokio::time::sleep(Duration::from_secs(2)).await;
                        continue;
                    }
                    return Err(ConnectorError::NeedsSignIn(msg));
                }
                Err(e) => return Err(e),
            }
        }
    }

    async fn send(&self, out: Outgoing) -> Result<SendReceipt, ConnectorError> {
        let text = out.body.trim().to_owned();
        if text.is_empty() {
            return Err(ConnectorError::Fatal("Nothing to send".into()));
        }
        let instance_id = match self.active_instance.lock().await.clone() {
            Some(id) => id,
            None => self.resolve_instance(true).await?,
        };
        let is_new = shhh_core::is_new_thread(&out.thread);
        let cascade_id = if is_new {
            String::new()
        } else {
            out.thread.clone()
        };

        let js = build_send_js(&instance_id, &cascade_id, &text);
        let map = self.run_js(&js, false).await?;
        page_status(&map)?;
        if let Some(err) = map.get("error").filter(|s| !s.is_empty()) {
            return Err(ConnectorError::Transient(format!("Antigravity Remote send failed: {err}")));
        }
        let real_id = map
            .get("cascade_id")
            .cloned()
            .filter(|s| !s.is_empty())
            .unwrap_or(cascade_id);

        // Mark this thread as dirty so the next poll picks up the response immediately.
        self.synced.lock().await.remove(&real_id);

        let now = now_secs();
        Ok(SendReceipt {
            remote_id: Some(format!("agr-sent:{real_id}:{now}")),
            thread: is_new.then_some(real_id),
            sent_at: now,
        })
    }
}

#[derive(Deserialize)]
struct PollPayload {
    #[serde(default)]
    threads: Vec<PollThread>,
}

#[derive(Deserialize)]
struct PollThread {
    id: String,
    #[serde(default)]
    summary: String,
    #[serde(default)]
    status: String,
    #[serde(default)]
    step_count: usize,
    #[serde(default)]
    last_modified_time: String,
    #[serde(default)]
    project: Option<String>,
    #[serde(default)]
    historical: bool,
    #[serde(default)]
    messages: Vec<PollMessage>,
}

#[derive(Deserialize)]
struct PollMessage {
    step_index: usize,
    from_me: bool,
    text: String,
    #[serde(default)]
    created_at: String,
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn truncate_title(text: &str) -> String {
    let clean: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut out: String = clean.chars().take(60).collect();
    if clean.chars().count() > 60 {
        out.push('…');
    }
    out
}

/// Parses an RFC3339 UTC timestamp like `"2026-12-17T21:04:02.664848Z"` into Unix seconds.
fn parse_rfc3339_secs(s: &str) -> Option<u64> {
    let s = s.trim();
    if s.len() < 19 {
        return None;
    }
    let b = s.as_bytes();
    if b[4] != b'-' || b[7] != b'-' || (b[10] != b'T' && b[10] != b' ') || b[13] != b':' || b[16] != b':' {
        return None;
    }
    let y: i64 = s[0..4].parse().ok()?;
    let m: i64 = s[5..7].parse().ok()?;
    let d: i64 = s[8..10].parse().ok()?;
    let hh: i64 = s[11..13].parse().ok()?;
    let mm: i64 = s[14..16].parse().ok()?;
    let ss: i64 = s[17..19].parse().ok()?;
    // Howard Hinnant's civil-from-days algorithm.
    let y_adj = if m <= 2 { y - 1 } else { y };
    let era = y_adj.div_euclid(400);
    let yoe = y_adj.rem_euclid(400);
    let m_adj = if m > 2 { m - 3 } else { m + 9 };
    let doy = (153 * m_adj + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    let secs = days * 86_400 + hh * 3600 + mm * 60 + ss;
    u64::try_from(secs).ok()
}

fn flag(map: &BTreeMap<String, String>, key: &str) -> bool {
    map.get(key).map(String::as_str) == Some("1")
}

/// Maps the page scripts' `api_key_missing` and `needs_sign_in` signals to errors.
fn page_status(map: &BTreeMap<String, String>) -> Result<(), ConnectorError> {
    if flag(map, "api_key_missing") {
        return Err(ConnectorError::Fatal(API_KEY_MISSING.into()));
    }
    if flag(map, "needs_sign_in") {
        return Err(ConnectorError::NeedsSignIn(SESSION_EXPIRED.into()));
    }
    Ok(())
}

/// The `SHHH_ANTIGRAVITY_API_KEY` override, if set.
#[allow(clippy::disallowed_methods)] // the connector's only process-env read
fn api_key_override() -> Option<String> {
    std::env::var(API_KEY_ENV)
        .ok()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
}

/// JS prelude shared by every script that runs inside `antigravity.google.com`.
///
/// It sets `API_KEY`, the one value every RPC sends as `X-Goog-Api-Key`: the
/// `SHHH_ANTIGRAVITY_API_KEY` override, else the key the page itself loaded. When
/// neither is found the script returns `{ api_key_missing: "1" }`.
fn rpc_prelude() -> String {
    let override_json =
        serde_json::to_string(&api_key_override()).unwrap_or_else(|_| "null".into());
    format!("const API_KEY_OVERRIDE = {override_json};\n{API_KEY_JS}{RPC_JS}")
}

/// Resolves `API_KEY` at runtime. The page's `boq-jetski` bundle assigns the
/// key to an object in its `default_*` module namespace; failing that, look in
/// `WIZ_global_data`, then refetch the page's own `boq-` bundles (gstatic allows
/// this origin) and read the key out of the source. The result is cached on `window`.
const API_KEY_JS: &str = r#"
async function resolveApiKey() {
  if (API_KEY_OVERRIDE) return API_KEY_OVERRIDE;
  if (window.__shhhAgyApiKey) return window.__shhhAgyApiKey;
  const isKey = v => typeof v === "string" && /^AIza[0-9A-Za-z_-]{35}$/.test(v);
  let key = "";
  for (const name of Object.keys(window)) {
    if (key) break;
    if (!name.startsWith("default_")) continue;
    let ns = null;
    try { ns = window[name]; } catch {}
    if (!ns || typeof ns !== "object") continue;
    for (const v of Object.values(ns)) {
      try {
        if (v && isKey(v.API_KEY)) { key = v.API_KEY; break; }
      } catch {}
    }
  }
  if (!key) {
    const wiz = window.WIZ_global_data || {};
    for (const v of Object.values(wiz)) {
      if (isKey(v)) { key = v; break; }
    }
  }
  if (!key) {
    const srcs = Array.from(document.scripts, s => s.src).filter(s => /\/_\/mss\/boq-/.test(s));
    for (const src of srcs) {
      try {
        const res = await fetch(src, { credentials: "omit" });
        if (!res.ok) continue;
        const m = (await res.text()).match(/(?:API_KEY\s*=|apiKey\s*:)\s*["'](AIza[0-9A-Za-z_-]{35})["']/);
        if (m) { key = m[1]; break; }
      } catch {}
    }
  }
  if (key) window.__shhhAgyApiKey = key;
  return key;
}
const API_KEY = await resolveApiKey();
if (!API_KEY) return { api_key_missing: "1" };
"#;

/// RPC helpers shared by every script that runs inside `antigravity.google.com`.
const RPC_JS: &str = r#"
async function sapisidAuth() {
  const m = document.cookie.match(/(?:^|;\s*)(?:__Secure-3PAPISID|SAPISID)=([^;]+)/);
  if (!m) return null;
  const ts = Math.floor(Date.now() / 1000);
  const origin = "https://antigravity.google.com";
  const buf = await crypto.subtle.digest("SHA-1", new TextEncoder().encode(`${ts} ${m[1]} ${origin}`));
  const hex = Array.from(new Uint8Array(buf)).map(b => b.toString(16).padStart(2, "0")).join("");
  return `SAPISIDHASH ${ts}_${hex}`;
}
async function boqRpc(method, body) {
  const auth = await sapisidAuth();
  if (!auth) return { status: 401, text: "no SAPISID" };
  const res = await fetch(`https://antigravity.google.com/$rpc/devtools_jetski_boq_api_proto.ApiService/${method}`, {
    method: "POST",
    credentials: "include",
    headers: {
      "Content-Type": "application/json+protobuf",
      "X-Goog-Api-Key": API_KEY,
      "X-Goog-AuthUser": "0",
      "Authorization": auth
    },
    body: JSON.stringify(body)
  });
  return { status: res.status, text: await res.text() };
}
async function proxyCmd(instanceId, cmd, payloadObj) {
  const raw = JSON.stringify(payloadObj || {});
  const bytes = new TextEncoder().encode(raw);
  let bin = "";
  for (let i = 0; i < bytes.length; i++) bin += String.fromCharCode(bytes[i]);
  const b64 = btoa(bin);
  const r = await boqRpc(`ProxyCommand?$unique=${encodeURIComponent(cmd)}`, [
    instanceId,
    `/exa.language_server_pb.LanguageServerService/${cmd}`,
    b64
  ]);
  if (r.status !== 200) return { status: r.status, error: r.text.slice(0, 300) };
  try {
    const arr = JSON.parse(r.text);
    if (!arr || !arr[0]) return { status: 200, data: {} };
    const decBin = atob(arr[0]);
    const decBytes = new Uint8Array(decBin.length);
    for (let i = 0; i < decBin.length; i++) decBytes[i] = decBin.charCodeAt(i);
    const jsonStr = new TextDecoder().decode(decBytes);
    return { status: 200, data: jsonStr ? JSON.parse(jsonStr) : {} };
  } catch (e) {
    return { status: 500, error: String(e) };
  }
}
function pickInstance(listText) {
  try {
    const arr = JSON.parse(listText);
    const items = (arr && arr[0]) || [];
    // Prefer status === 1 (ONLINE), most recently updated.
    const online = items.filter(it => it && it[2] === 1);
    const chosen = online[0] || items[0];
    if (!chosen) return null;
    return { id: String(chosen[0] || ""), name: String((chosen[1] && chosen[1][0]) || "") };
  } catch {
    return null;
  }
}
"#;

fn sign_in_js() -> String {
    let prelude = rpc_prelude();
    format!(
        r#"(async () => {{
  if (location.hostname !== "antigravity.google.com") {{
    return await new Promise(() => {{}});
  }}
  await new Promise(r => setTimeout(r, 1500));
  const wiz = window.WIZ_global_data || {{}};
  const email = String(wiz.oPEP7c || wiz.S06Grb || "");
  if (!email) {{
    return await new Promise(() => {{}});
  }}
  {prelude}
  let instance_id = "";
  let instance_name = "";
  try {{
    const r = await boqRpc("ListInstances", []);
    const chosen = r.status === 200 ? pickInstance(r.text) : null;
    if (chosen) {{
      instance_id = chosen.id;
      instance_name = chosen.name;
    }}
  }} catch {{}}
  return {{ email, instance_id, instance_name }};
}})()"#
    )
}

fn list_instances_js() -> String {
    let prelude = rpc_prelude();
    format!(
        r#"(async () => {{
  if (location.hostname !== "antigravity.google.com") {{
    return {{ needs_sign_in: "1" }};
  }}
  {prelude}
  const res = await boqRpc("ListInstances", []);
  if (res.status === 401 || res.status === 403) return {{ needs_sign_in: "1" }};
  if (res.status !== 200) return {{ error: `ListInstances HTTP ${{res.status}}: ${{res.text.slice(0, 200)}}` }};
  try {{
    const arr = JSON.parse(res.text);
    const items = (arr && arr[0]) || [];
    const online = items.filter(it => it && it[2] === 1);
    const chosen = online[0] || items[0];
    if (!chosen) return {{ error: "no Antigravity instances" }};
    return {{ instance_id: String(chosen[0] || ""), instance_name: String((chosen[1] && chosen[1][0]) || "") }};
  }} catch (e) {{
    return {{ error: String(e) }};
  }}
}})()"#
    )
}

fn build_poll_js(instance_id: &str, synced: &HashMap<String, (usize, String)>) -> String {
    let inst_json = serde_json::to_string(instance_id).unwrap_or_else(|_| "\"\"".into());
    let synced_map: HashMap<&str, Value> = synced
        .iter()
        .map(|(k, (cnt, ts))| (k.as_str(), serde_json::json!([cnt, ts])))
        .collect();
    let synced_json = serde_json::to_string(&synced_map).unwrap_or_else(|_| "{}".into());

    let prelude = rpc_prelude();
    format!(
        r#"(async () => {{
  if (location.hostname !== "antigravity.google.com") {{
    return {{ needs_sign_in: "1" }};
  }}
  {prelude}
  const INSTANCE_ID = {inst_json};
  const SYNCED = {synced_json};
  const MAX_THREADS = {MAX_THREADS};
  const INITIAL_WINDOW = {INITIAL_STEP_WINDOW};

  const trajs = await proxyCmd(INSTANCE_ID, "GetAllCascadeTrajectories", {{}});
  if (trajs.status === 401 || trajs.status === 403) return {{ needs_sign_in: "1" }};
  if (trajs.error) return {{ error: trajs.error }};

  const summaries = (trajs.data && trajs.data.trajectorySummaries) || {{}};
  const top = Object.entries(summaries)
    .filter(([_, s]) => {{
      const meta = (s && s.trajectoryMetadata) || {{}};
      return !meta.parentConversationId && !meta.subagentSpec;
    }})
    .sort((a, b) => String((b[1] && b[1].lastModifiedTime) || "").localeCompare(String((a[1] && a[1].lastModifiedTime) || "")))
    .slice(0, MAX_THREADS);

  function extractProject(s) {{
    const ws = (s && s.workspaces && s.workspaces[0]) || null;
    if (!ws) return null;
    if (ws.workspaceFolderAbsoluteUri) {{
      const p = String(ws.workspaceFolderAbsoluteUri).replace(/^file:\/\//, "").replace(/\/+$/, "");
      const base = p.split("/").pop();
      if (base) return base;
    }}
    if (ws.repository && ws.repository.computedName) {{
      return String(ws.repository.computedName).split("/").pop() || null;
    }}
    return null;
  }}

  const threads = [];
  for (const [id, s] of top) {{
    const stepCount = Number((s && s.stepCount) || 0);
    const lastMod = String((s && s.lastModifiedTime) || "");
    const status = String((s && s.status) || "");
    const summary = String((s && s.summary) || "");
    const project = extractProject(s);

    const prev = SYNCED[id];
    const unchanged = prev && prev[0] === stepCount && prev[1] === lastMod;
    const messages = [];
    const historical = !prev;

    if (!unchanged && stepCount > 0) {{
      const startOffset = prev ? Math.max(0, prev[0] - 2) : Math.max(0, stepCount - INITIAL_WINDOW);
      const r = await proxyCmd(INSTANCE_ID, "GetCascadeTrajectorySteps", {{
        cascadeId: id,
        stepOffset: startOffset
      }});
      if (r.status === 200 && r.data && Array.isArray(r.data.steps)) {{
        const steps = r.data.steps;
        for (let i = 0; i < steps.length; i++) {{
          const st = steps[i];
          if (!st) continue;
          const idx = startOffset + i;
          const createdAt = String((st.metadata && st.metadata.createdAt) || "");
          if (st.type === "CORTEX_STEP_TYPE_USER_INPUT" && st.userInput) {{
            let txt = String(st.userInput.userResponse || "");
            if (!txt && Array.isArray(st.userInput.items)) {{
              txt = st.userInput.items.map(it => (it && it.text) || "").join("\n");
            }}
            if (txt.trim()) {{
              messages.push({{ step_index: idx, from_me: true, text: txt.trim(), created_at: createdAt }});
            }}
          }} else if (st.type === "CORTEX_STEP_TYPE_PLANNER_RESPONSE" && st.plannerResponse) {{
            const txt = String(st.plannerResponse.modifiedResponse || st.plannerResponse.response || "");
            if (txt.trim()) {{
              messages.push({{ step_index: idx, from_me: false, text: txt.trim(), created_at: createdAt }});
            }}
          }}
        }}
      }}
    }}

    threads.push({{
      id,
      summary,
      status,
      step_count: stepCount,
      last_modified_time: lastMod,
      project,
      historical,
      messages
    }});
  }}

  return {{ payload: JSON.stringify({{ threads }}) }};
}})()"#
    )
}

fn build_send_js(instance_id: &str, cascade_id: &str, text: &str) -> String {
    let inst_json = serde_json::to_string(instance_id).unwrap_or_else(|_| "\"\"".into());
    let cid_json = serde_json::to_string(cascade_id).unwrap_or_else(|_| "\"\"".into());
    let text_json = serde_json::to_string(text).unwrap_or_else(|_| "\"\"".into());

    let prelude = rpc_prelude();
    format!(
        r#"(async () => {{
  if (location.hostname !== "antigravity.google.com") {{
    return {{ needs_sign_in: "1" }};
  }}
  {prelude}
  const INSTANCE_ID = {inst_json};
  let cascadeId = {cid_json};
  const text = {text_json};

  if (!cascadeId) {{
    const started = await proxyCmd(INSTANCE_ID, "StartCascade", {{
      source: "CORTEX_TRAJECTORY_SOURCE_CASCADE_CLIENT"
    }});
    if (started.status === 401 || started.status === 403) return {{ needs_sign_in: "1" }};
    if (started.error) return {{ error: started.error }};
    cascadeId = String((started.data && started.data.cascadeId) || "");
    if (!cascadeId) return {{ error: "StartCascade returned no cascadeId" }};
  }}

  const sent = await proxyCmd(INSTANCE_ID, "SendUserCascadeMessage", {{
    cascadeId,
    items: [{{ text }}]
  }});
  if (sent.status === 401 || sent.status === 403) return {{ needs_sign_in: "1" }};
  if (sent.error) return {{ error: sent.error }};
  return {{ cascade_id: cascadeId }};
}})()"#
    )
}
