//! Google Gemini (Google AI Ultra / Pro / consumer subscription) connector.
//!
//! Connects directly to `gemini.google.com` using the user's Google session cookies captured via
//! Shhh's built-in sign-in window ([`LoginStep::WebSignIn`]), so conversations use the user's
//! Google AI Ultra subscription without API-key billing and stay synced with `gemini.google.com`
//! and the Gemini mobile app.
//!
//! Endpoints used (from `gemini.google.com`'s own web client):
//! - `GET /app` — extracts session tokens `SNlM0e` (`at`), `cfb2h` (`bl`), and `FdrFJe` (`f.sid`).
//! - `POST /_/BardChatUi/data/batchexecute?rpcids=MaZiqc` — lists conversations.
//! - `POST /_/BardChatUi/data/batchexecute?rpcids=hNvQHb` — reads a conversation's turns.
//! - `POST /_/BardChatUi/data/assistant.lamda.BardFrontendService/StreamGenerate` — sends a prompt
//!   and receives Gemini's reply under the signed-in account's subscription (Ultra/Pro/Free).

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use shhh_core::Channel;
use shhh_core::connector::{
    Backfill, Connector, ConnectorError, ConnectorInit, EventSink, Outgoing, SendReceipt,
};
use shhh_core::event::{Event, MessageUpsert, ThreadUpsert};
use shhh_core::login::{CookieWanted, Login, LoginInput, LoginStep, NewAccount};
use shhh_core::model::{AccountState, MessageStatus, Part, Participant, ThreadKind};
use tokio::sync::{Mutex, Notify};
use tracing::debug;

pub const DEFAULT_GEMINI_BASE: &str = "https://gemini.google.com";
/// Account `who` key (`ai:gemini-ultra`).
pub const ACCOUNT_WHO: &str = "gemini-ultra";

const POLL_IDLE: Duration = Duration::from_secs(30);
const SESSION_TTL: Duration = Duration::from_secs(10 * 60);
const INITIAL_DETAIL_CONVOS: usize = 15;
const LIST_PAGE_SIZE: u32 = 30;
const DETAIL_TURNS_LIMIT: u32 = 25;

/// Persisted in Shhh's keychain for a `gemini-ultra` account.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct GeminiWebSecret {
    #[serde(default)]
    pub psid: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub psidts: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub psidcc: Option<String>,
    /// Full session cookies captured from `.google.com` and `gemini.google.com`
    /// (`SID`, `HSID`, `SSID`, `APISID`, `SAPISID`, `OSID`, etc.).
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub cookies: std::collections::BTreeMap<String, String>,
    /// True when the signed-in session lives inside `shhh-web`'s WKWebView store
    /// (used whenever macOS blocks reading Chrome's cookies).
    #[serde(default)]
    pub web_window: bool,
    /// Isolated `shhh-web` profile name for multi-account cookie separation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_url: Option<String>,
}

impl GeminiWebSecret {
    pub fn cookie_header(&self) -> String {
        let mut all = self.cookies.clone();
        if !self.psid.is_empty() {
            all.entry("__Secure-1PSID".into()).or_insert_with(|| self.psid.clone());
        }
        if let Some(ts) = self.psidts.as_deref().filter(|s| !s.is_empty()) {
            all.entry("__Secure-1PSIDTS".into()).or_insert_with(|| ts.to_owned());
        }
        if let Some(cc) = self.psidcc.as_deref().filter(|s| !s.is_empty()) {
            all.entry("__Secure-1PSIDCC".into()).or_insert_with(|| cc.to_owned());
        }
        all.into_iter()
            .filter(|(_, v)| !v.is_empty())
            .map(|(k, v)| format!("{k}={v}"))
            .collect::<Vec<_>>()
            .join("; ")
    }
}

#[derive(Clone, Debug)]
struct SessionTokens {
    at: String,
    bl: Option<String>,
    fsid: Option<String>,
    fetched_at: Instant,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GeminiConversation {
    /// Canonical conversation id without `c_` prefix (hex string).
    pub id: String,
    pub title: String,
    pub updated_at: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GeminiTurn {
    pub prompt_id: String,
    pub prompt: String,
    pub reply_id: Option<String>,
    pub reply: Option<String>,
    pub sent_at: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GeneratedReply {
    pub conversation_id: String,
    pub response_id: Option<String>,
    pub candidate_id: Option<String>,
    pub text: String,
}

// ── HTTP client ─────────────────────────────────────────────────────────────────────────────

pub struct GeminiWebClient {
    http: reqwest::Client,
    base_url: String,
    secret: GeminiWebSecret,
    session: Mutex<Option<SessionTokens>>,
    web: Mutex<Option<shhh_sync::web_window::WebWindow>>,
    req_id: AtomicU64,
}

impl GeminiWebClient {
    pub fn new(http: reqwest::Client, secret: GeminiWebSecret) -> Self {
        let base_url = secret
            .base_url
            .clone()
            .or_else(|| std::env::var("SHHH_GEMINI_WEB_BASE").ok().filter(|s| !s.is_empty()))
            .unwrap_or_else(|| DEFAULT_GEMINI_BASE.to_owned())
            .trim_end_matches('/')
            .to_owned();
        Self {
            http,
            base_url,
            secret,
            session: Mutex::new(None),
            web: Mutex::new(None),
            req_id: AtomicU64::new(100_000),
        }
    }

    async fn web_fetch(&self, js: &str) -> Result<String, ConnectorError> {
        for attempt in 0..2 {
            let answer = {
                let mut guard = self.web.lock().await;
                let fresh = guard.is_none();
                if fresh {
                    let w = match self.secret.profile.as_deref() {
                        Some(p) => shhh_sync::web_window::WebWindow::open_profile(p),
                        None => shhh_sync::web_window::WebWindow::open(),
                    }
                    .map_err(ConnectorError::Fatal)?;
                    *guard = Some(w);
                }
                let w = guard.as_mut().expect("opened");
                let url = if fresh { format!("{}/app", self.base_url) } else { String::new() };
                match w.ask("Gemini", &url, &[], Some(js), false).await {
                    Ok(a) => a,
                    Err(e) => {
                        *guard = None;
                        if attempt == 0 {
                            tracing::info!(error = %e, "gemini shhh-web hiccup; reloading session");
                            continue;
                        }
                        return Err(ConnectorError::Transient(format!("Gemini: {e}")));
                    }
                }
            };
            let signed_out = answer.get("signed_out").map(String::as_str) == Some("1");
            let status = answer.get("status").and_then(|s| s.parse::<u16>().ok());
            if signed_out || matches!(status, Some(401 | 403)) {
                *self.web.lock().await = None;
                if attempt == 0 {
                    tracing::info!(signed_out, ?status, "gemini web session stale; reloading /app");
                    continue;
                }
                return Err(ConnectorError::NeedsSignIn(
                    "Gemini session expired. Sign in to Google again.".into(),
                ));
            }
            if let Some(code) = status
                && !(200..300).contains(&code)
            {
                return Err(ConnectorError::transient(format!(
                    "gemini.google.com returned HTTP {code}"
                )));
            }
            return answer
                .get("body")
                .cloned()
                .ok_or_else(|| ConnectorError::transient("Gemini returned an empty response"));
        }
        Err(ConnectorError::Transient("Gemini session reload failed".into()))
    }

    fn next_req_id(&self) -> u64 {
        self.req_id.fetch_add(100_000, Ordering::Relaxed)
    }

    fn with_common_headers(&self, req: reqwest::RequestBuilder) -> reqwest::RequestBuilder {
        req.header("User-Agent", Self::BROWSER_UA)
            .header("Cookie", self.secret.cookie_header())
            .header("Origin", &self.base_url)
            .header("Referer", format!("{}/", self.base_url))
            .header("X-Same-Domain", "1")
    }

    const BROWSER_UA: &str = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/18.5 Safari/605.1.15";

    /// Fetches `/app` and extracts `SNlM0e` (`at`), `cfb2h` (`bl`), and `FdrFJe` (`f.sid`).
    async fn session_tokens(&self, force: bool) -> Result<SessionTokens, ConnectorError> {
        let mut guard = self.session.lock().await;
        if !force
            && let Some(tok) = guard.as_ref()
            && tok.fetched_at.elapsed() < SESSION_TTL
        {
            return Ok(tok.clone());
        }

        let url = format!("{}/app", self.base_url);
        let resp = self
            .http
            .get(&url)
            .header("User-Agent", Self::BROWSER_UA)
            .header("Referer", format!("{}/", self.base_url))
            .header("Accept", "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8")
            .header("Accept-Language", "en-US,en;q=0.9")
            .header("Cookie", self.secret.cookie_header())
            .send()
            .await
            .map_err(ConnectorError::transient)?;
        let status = resp.status();
        let final_host = resp.url().host_str().map(str::to_owned);
        let body = resp.text().await.map_err(ConnectorError::transient)?;

        if status == reqwest::StatusCode::UNAUTHORIZED || status == reqwest::StatusCode::FORBIDDEN {
            tracing::warn!(status = status.as_u16(), ?final_host, cookie_count = self.secret.cookies.len(), has_psidts = self.secret.psidts.is_some(), "gemini /app auth rejected");
            return Err(ConnectorError::NeedsSignIn(
                "Gemini session expired. Sign in to Google again.".into(),
            ));
        }
        if !status.is_success() {
            tracing::warn!(status = status.as_u16(), ?final_host, "gemini /app non-success");
            return Err(ConnectorError::transient(format!(
                "gemini.google.com returned HTTP {}",
                status.as_u16()
            )));
        }
        if let Some(host) = final_host.as_deref()
            && host.contains("accounts.google.")
        {
            tracing::warn!(?final_host, cookie_count = self.secret.cookies.len(), has_psidts = self.secret.psidts.is_some(), "gemini /app redirected to accounts.google");
            return Err(ConnectorError::NeedsSignIn(
                "Gemini redirected to Google sign-in. Sign in again.".into(),
            ));
        }

        let at = extract_wiz_value(&body, "SNlM0e").ok_or_else(|| {
            tracing::warn!(
                ?final_host,
                body_len = body.len(),
                has_psidts = self.secret.psidts.is_some(),
                has_psidcc = self.secret.psidcc.is_some(),
                "gemini /app response had no SNlM0e token"
            );
            ConnectorError::NeedsSignIn(
                "Couldn't find an active Gemini session. Sign in to Google again.".into(),
            )
        })?;
        let bl = extract_wiz_value(&body, "cfb2h");
        let fsid = extract_wiz_value(&body, "FdrFJe");
        let tok = SessionTokens {
            at,
            bl,
            fsid,
            fetched_at: Instant::now(),
        };
        *guard = Some(tok.clone());
        Ok(tok)
    }

    /// Verifies cookies work by fetching fresh `SNlM0e` tokens from `/app`.
    pub async fn probe(&self) -> Result<(), ConnectorError> {
        let _ = self.session_tokens(true).await?;
        Ok(())
    }

    async fn batch_execute(&self, rpc_id: &str, payload: &Value) -> Result<Value, ConnectorError> {
        if self.secret.web_window {
            let reqid = self.next_req_id();
            let inner_payload = serde_json::to_string(payload).map_err(ConnectorError::fatal)?;
            let f_req = serde_json::to_string(&json!([[[rpc_id, inner_payload, Value::Null, "generic"]]]))
                .map_err(ConnectorError::fatal)?;
            let js = format!(
                r#"(async () => {{
                    const at = window.WIZ_global_data?.SNlM0e;
                    if (!at) return {{ signed_out: "1" }};
                    const bl = window.WIZ_global_data?.cfb2h;
                    const fsid = window.WIZ_global_data?.FdrFJe;
                    const qs = new URLSearchParams({{ rpcids: {rpc}, "source-path": "/app", hl: "en", _reqid: "{reqid}", rt: "c" }});
                    if (bl) qs.set("bl", bl);
                    if (fsid) qs.set("f.sid", fsid);
                    const r = await fetch("/_/BardChatUi/data/batchexecute?" + qs, {{
                        method: "POST",
                        headers: {{ "Content-Type": "application/x-www-form-urlencoded;charset=UTF-8", "X-Same-Domain": "1" }},
                        body: new URLSearchParams({{ "f.req": {freq}, at }}),
                        credentials: "include",
                    }});
                    return {{ status: String(r.status), body: await r.text() }};
                }})()"#,
                rpc = serde_json::to_string(rpc_id).unwrap_or_default(),
                freq = serde_json::to_string(&f_req).unwrap_or_default(),
            );
            let body = self.web_fetch(&js).await?;
            return parse_batchexecute(&body, rpc_id);
        }
        for attempt in 0..2 {
            let tok = self.session_tokens(attempt > 0).await?;
            let reqid = self.next_req_id();
            let mut qs = format!(
                "rpcids={rpc_id}&source-path=%2Fapp&hl=en&_reqid={reqid}&rt=c"
            );
            if let Some(bl) = tok.bl.as_deref() {
                qs.push_str("&bl=");
                qs.push_str(&url::form_urlencoded::byte_serialize(bl.as_bytes()).collect::<String>());
            }
            if let Some(fsid) = tok.fsid.as_deref() {
                qs.push_str("&f.sid=");
                qs.push_str(&url::form_urlencoded::byte_serialize(fsid.as_bytes()).collect::<String>());
            }
            let url = format!("{}/_/BardChatUi/data/batchexecute?{qs}", self.base_url);
            let inner_payload = serde_json::to_string(payload).map_err(ConnectorError::fatal)?;
            let f_req = serde_json::to_string(&json!([[[rpc_id, inner_payload, Value::Null, "generic"]]]))
                .map_err(ConnectorError::fatal)?;

            let form = form_encode(&[("f.req", &f_req), ("at", &tok.at)]);
            let resp = self
                .with_common_headers(
                    self.http
                        .post(&url)
                        .header("Content-Type", "application/x-www-form-urlencoded;charset=UTF-8")
                        .body(form),
                )
                .send()
                .await
                .map_err(ConnectorError::transient)?;

            let status = resp.status();
            let body = resp.text().await.map_err(ConnectorError::transient)?;
            if (status == reqwest::StatusCode::BAD_REQUEST || status == reqwest::StatusCode::UNAUTHORIZED)
                && attempt == 0
            {
                *self.session.lock().await = None;
                continue;
            }
            if status == reqwest::StatusCode::UNAUTHORIZED || status == reqwest::StatusCode::FORBIDDEN {
                return Err(ConnectorError::NeedsSignIn(
                    "Gemini session expired. Sign in to Google again.".into(),
                ));
            }
            if !status.is_success() {
                return Err(ConnectorError::transient(format!(
                    "Gemini {rpc_id} failed with HTTP {}",
                    status.as_u16()
                )));
            }
            return parse_batchexecute(&body, rpc_id);
        }
        Err(ConnectorError::NeedsSignIn(
            "Gemini session expired. Sign in to Google again.".into(),
        ))
    }

    /// Lists recent conversations via `MaZiqc`.
    pub async fn list_conversations(&self, limit: u32) -> Result<Vec<GeminiConversation>, ConnectorError> {
        let payload = json!([limit.clamp(1, 100), Value::Null, [0, Value::Null, 1]]);
        let inner = self.batch_execute("MaZiqc", &payload).await?;
        let list = parse_conversation_list(&inner);
        if list.is_empty() {
            // Shape only, never content: enough to see if Gemini moved the list.
            let shape: Vec<&str> = inner
                .as_array()
                .map(|a| a.iter().map(|v| match v {
                    Value::Null => "null",
                    Value::Array(_) => "array",
                    Value::String(_) => "string",
                    Value::Number(_) => "number",
                    _ => "other",
                }).collect())
                .unwrap_or_default();
            tracing::warn!(?shape, "Gemini's chat list came back empty");
        }
        Ok(list)
    }

    /// Reads turns for one conversation via `hNvQHb`.
    pub async fn list_turns(
        &self,
        conversation_id: &str,
        limit: u32,
    ) -> Result<Vec<GeminiTurn>, ConnectorError> {
        let cid = canonical_id(conversation_id)
            .ok_or_else(|| ConnectorError::fatal(format!("Invalid Gemini conversation id: {conversation_id}")))?;
        let payload = json!([format!("c_{cid}"), limit.clamp(1, 100), Value::Null, 1, [0], [4], Value::Null, 1]);
        let inner = self.batch_execute("hNvQHb", &payload).await?;
        Ok(parse_turns(&inner))
    }

    /// Sends a prompt using the signed-in account's subscription (Ultra/Pro/Free) via `StreamGenerate`.
    pub async fn generate(
        &self,
        prompt: &str,
        cid: Option<&str>,
        rid: Option<&str>,
        rcid: Option<&str>,
    ) -> Result<GeneratedReply, ConnectorError> {
        if self.secret.web_window {
            let reqid = self.next_req_id();
            let meta_cid = cid
                .and_then(canonical_id)
                .map(|c| format!("c_{c}"))
                .unwrap_or_default();
            let meta_rid = rid.unwrap_or_default();
            let meta_rcid = rcid.unwrap_or_default();
            let inner_req = json!([
                [prompt, 0, Value::Null, Value::Null, Value::Null, Value::Null, 0],
                ["en"],
                [meta_cid, meta_rid, meta_rcid, Value::Null, Value::Null, Value::Null, Value::Null, Value::Null, Value::Null, ""]
            ]);
            let inner_str = serde_json::to_string(&inner_req).map_err(ConnectorError::fatal)?;
            let f_req = serde_json::to_string(&json!([Value::Null, inner_str]))
                .map_err(ConnectorError::fatal)?;
            let js = format!(
                r#"(async () => {{
                    const at = window.WIZ_global_data?.SNlM0e;
                    if (!at) return {{ signed_out: "1" }};
                    const bl = window.WIZ_global_data?.cfb2h;
                    const fsid = window.WIZ_global_data?.FdrFJe;
                    const qs = new URLSearchParams({{ hl: "en", _reqid: "{reqid}", rt: "c" }});
                    if (bl) qs.set("bl", bl);
                    if (fsid) qs.set("f.sid", fsid);
                    const r = await fetch("/_/BardChatUi/data/assistant.lamda.BardFrontendService/StreamGenerate?" + qs, {{
                        method: "POST",
                        headers: {{ "Content-Type": "application/x-www-form-urlencoded;charset=UTF-8", "X-Same-Domain": "1" }},
                        body: new URLSearchParams({{ at, "f.req": {freq} }}),
                        credentials: "include",
                    }});
                    return {{ status: String(r.status), body: await r.text() }};
                }})()"#,
                freq = serde_json::to_string(&f_req).unwrap_or_default(),
            );
            let body = self.web_fetch(&js).await?;
            return parse_stream_generate(&body);
        }
        for attempt in 0..2 {
            let tok = self.session_tokens(attempt > 0).await?;
            let reqid = self.next_req_id();
            let mut qs = format!("hl=en&_reqid={reqid}&rt=c");
            if let Some(bl) = tok.bl.as_deref() {
                qs.push_str("&bl=");
                qs.push_str(&url::form_urlencoded::byte_serialize(bl.as_bytes()).collect::<String>());
            }
            if let Some(fsid) = tok.fsid.as_deref() {
                qs.push_str("&f.sid=");
                qs.push_str(&url::form_urlencoded::byte_serialize(fsid.as_bytes()).collect::<String>());
            }
            let url = format!(
                "{}/_/BardChatUi/data/assistant.lamda.BardFrontendService/StreamGenerate?{qs}",
                self.base_url
            );

            let meta_cid = cid
                .and_then(canonical_id)
                .map(|c| format!("c_{c}"))
                .unwrap_or_default();
            let meta_rid = rid.unwrap_or_default();
            let meta_rcid = rcid.unwrap_or_default();
            let inner_req = json!([
                [prompt, 0, Value::Null, Value::Null, Value::Null, Value::Null, 0],
                ["en"],
                [meta_cid, meta_rid, meta_rcid, Value::Null, Value::Null, Value::Null, Value::Null, Value::Null, Value::Null, ""]
            ]);
            let inner_str = serde_json::to_string(&inner_req).map_err(ConnectorError::fatal)?;
            let f_req = serde_json::to_string(&json!([Value::Null, inner_str]))
                .map_err(ConnectorError::fatal)?;

            let form = form_encode(&[("at", &tok.at), ("f.req", &f_req)]);
            let resp = self
                .with_common_headers(
                    self.http
                        .post(&url)
                        .header("Content-Type", "application/x-www-form-urlencoded;charset=UTF-8")
                        .body(form),
                )
                .send()
                .await
                .map_err(ConnectorError::transient)?;

            let status = resp.status();
            let body = resp.text().await.map_err(ConnectorError::transient)?;
            if (status == reqwest::StatusCode::BAD_REQUEST || status == reqwest::StatusCode::UNAUTHORIZED)
                && attempt == 0
            {
                *self.session.lock().await = None;
                continue;
            }
            if status == reqwest::StatusCode::UNAUTHORIZED || status == reqwest::StatusCode::FORBIDDEN {
                return Err(ConnectorError::NeedsSignIn(
                    "Gemini session expired. Sign in to Google again.".into(),
                ));
            }
            if !status.is_success() {
                return Err(ConnectorError::transient(format!(
                    "Gemini StreamGenerate failed with HTTP {}",
                    status.as_u16()
                )));
            }
            return parse_stream_generate(&body);
        }
        Err(ConnectorError::NeedsSignIn(
            "Gemini session expired. Sign in to Google again.".into(),
        ))
    }
}

// ── Parsers ─────────────────────────────────────────────────────────────────────────────────

fn form_encode(pairs: &[(&str, &str)]) -> String {
    let mut ser = url::form_urlencoded::Serializer::new(String::new());
    for (k, v) in pairs {
        ser.append_pair(k, v);
    }
    ser.finish()
}

/// Extracts `"KEY":"VALUE"` from `gemini.google.com/app`'s `WIZ_global_data` script block.
pub fn extract_wiz_value(html: &str, key: &str) -> Option<String> {
    let needle = format!("\"{key}\":\"");
    let start = html.find(&needle)? + needle.len();
    let rest = &html[start..];
    let end = rest.find('"')?;
    let val = &rest[..end];
    if val.is_empty() { None } else { Some(val.to_owned()) }
}

/// Normalizes a Gemini conversation id (`c_<hex>` or `<hex>`) into canonical lowercase `<hex>`.
pub fn canonical_id(raw: &str) -> Option<String> {
    let s = raw.trim().to_ascii_lowercase();
    let s = s.strip_prefix("c_").unwrap_or(&s);
    if (8..=64).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_hexdigit()) {
        Some(s.to_owned())
    } else {
        None
    }
}

/// Parses a Google `batchexecute` response (`)]}'` guard + length-prefixed JSON lines) for `rpc_id`.
pub fn parse_batchexecute(text: &str, rpc_id: &str) -> Result<Value, ConnectorError> {
    let body = text.trim_start_matches(")]}'").trim_start();
    for line in body.lines() {
        let trimmed = line.trim();
        if !trimmed.starts_with('[') {
            continue;
        }
        let Ok(Value::Array(outer)) = serde_json::from_str::<Value>(trimmed) else {
            continue;
        };
        for entry in outer {
            let Some(arr) = entry.as_array() else { continue };
            if arr.first().and_then(Value::as_str) != Some("wrb.fr") {
                continue;
            }
            if arr.get(1).and_then(Value::as_str) != Some(rpc_id) {
                continue;
            }
            if let Some(inner_str) = arr.get(2).and_then(Value::as_str) {
                return serde_json::from_str(inner_str)
                    .map_err(|e| ConnectorError::fatal(format!("Malformed {rpc_id} payload: {e}")));
            }
            // No payload: Gemini refused, with a gRPC status code in slot 5 ([16] = signed out).
            let code = arr.get(5).and_then(|c| c.get(0)).and_then(Value::as_i64);
            return Err(match code {
                Some(16) => ConnectorError::NeedsSignIn("Gemini wants you to sign in again.".into()),
                Some(c) => ConnectorError::fatal(format!("Gemini refused {rpc_id} (status {c})")),
                None => ConnectorError::fatal(format!("Empty {rpc_id} response from Gemini")),
            });
        }
    }
    Err(ConnectorError::fatal(format!("No {rpc_id} frame in Gemini response")))
}

fn parse_gemini_time(v: Option<&Value>) -> Option<u64> {
    v.and_then(Value::as_array)
        .and_then(|a| a.first())
        .and_then(|n| n.as_u64().or_else(|| n.as_f64().map(|f| f as u64)))
        .filter(|&s| s > 0)
}

/// Parses `MaZiqc` inner payload into conversations.
pub fn parse_conversation_list(inner: &Value) -> Vec<GeminiConversation> {
    let mut out = Vec::new();
    let Some(items) = inner.get(2).and_then(Value::as_array) else {
        return out;
    };
    for item in items {
        let Some(arr) = item.as_array() else { continue };
        let Some(id) = arr.first().and_then(Value::as_str).and_then(canonical_id) else {
            continue;
        };
        let title = arr
            .get(1)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("Gemini chat")
            .to_owned();
        let updated_at = parse_gemini_time(arr.get(5));
        out.push(GeminiConversation { id, title, updated_at });
    }
    out
}

/// Parses `hNvQHb` inner payload into chronological turns (oldest first).
pub fn parse_turns(inner: &Value) -> Vec<GeminiTurn> {
    let mut out = Vec::new();
    let Some(list) = inner.get(0).and_then(Value::as_array) else {
        return out;
    };
    for turn in list {
        let Some(arr) = turn.as_array() else { continue };
        let Some(prompt_id) = arr
            .first()
            .and_then(|v| v.get(1))
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        let Some(prompt) = arr
            .get(2)
            .and_then(|v| v.get(0))
            .and_then(|v| v.get(0))
            .and_then(Value::as_str)
        else {
            continue;
        };
        let sent_at = parse_gemini_time(arr.get(4));

        let (reply_id, reply) = if let Some(answer) = arr.get(3).and_then(Value::as_array) {
            let cands = answer.first().and_then(Value::as_array);
            let chosen = answer.get(3).and_then(Value::as_str);
            let picked = cands.and_then(|cs| {
                chosen
                    .and_then(|id| cs.iter().find(|c| c.get(0).and_then(Value::as_str) == Some(id)))
                    .or_else(|| cs.first())
            });
            if let Some(c) = picked {
                let id = c.get(0).and_then(Value::as_str).map(str::to_owned);
                let text = c
                    .get(1)
                    .and_then(|v| v.get(0))
                    .and_then(Value::as_str)
                    .map(|s| s.trim().to_owned());
                (id, text)
            } else {
                (None, None)
            }
        } else {
            (None, None)
        };

        out.push(GeminiTurn {
            prompt_id: prompt_id.to_owned(),
            prompt: prompt.to_owned(),
            reply_id,
            reply,
            sent_at,
        });
    }
    // `hNvQHb` returns newest first; sort oldest first.
    out.reverse();
    out
}

/// Parses a `StreamGenerate` response and extracts the final candidate text and metadata.
pub fn parse_stream_generate(text: &str) -> Result<GeneratedReply, ConnectorError> {
    let body = text.trim_start_matches(")]}'").trim_start();
    let mut best: Option<GeneratedReply> = None;
    for line in body.lines() {
        let trimmed = line.trim();
        if !trimmed.starts_with('[') {
            continue;
        }
        let Ok(Value::Array(outer)) = serde_json::from_str::<Value>(trimmed) else {
            continue;
        };
        for entry in outer {
            let Some(arr) = entry.as_array() else { continue };
            if arr.first().and_then(Value::as_str) != Some("wrb.fr") {
                continue;
            }
            let Some(inner_str) = arr.get(2).and_then(Value::as_str) else {
                continue;
            };
            let Ok(inner) = serde_json::from_str::<Value>(inner_str) else {
                continue;
            };
            let cands = inner.get(4).and_then(Value::as_array);
            let Some(first_cand) = cands.and_then(|c| c.first()) else {
                continue;
            };
            let reply_text = first_cand
                .get(1)
                .and_then(|v| v.get(0))
                .and_then(Value::as_str)
                .map(|s| s.trim().to_owned())
                .filter(|s| !s.is_empty());
            let Some(reply_text) = reply_text else {
                continue;
            };
            let cid = inner
                .get(1)
                .and_then(|v| v.get(0))
                .and_then(Value::as_str)
                .and_then(canonical_id)
                .unwrap_or_default();
            let rid = inner
                .get(1)
                .and_then(|v| v.get(1))
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .map(str::to_owned);
            let rcid = first_cand
                .get(0)
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .map(str::to_owned);
            best = Some(GeneratedReply {
                conversation_id: cid,
                response_id: rid,
                candidate_id: rcid,
                text: reply_text,
            });
        }
    }
    if best.is_none() {
        let preview: String = body.chars().take(600).collect();
        tracing::warn!(len = body.len(), %preview, "Gemini StreamGenerate returned no reply text");
    }
    best.ok_or_else(|| ConnectorError::fatal("Gemini returned no reply text"))
}

// ── Connector ───────────────────────────────────────────────────────────────────────────────

#[derive(Clone, Debug, Default)]
struct ConvoCursor {
    updated_at: Option<u64>,
    loaded: bool,
    /// Latest `(cid, rid, rcid)` metadata for continuing the conversation on `gemini.google.com`.
    last_cid: Option<String>,
    last_rid: Option<String>,
    last_rcid: Option<String>,
}

pub struct GeminiWebConnector {
    client: Arc<GeminiWebClient>,
    sink: EventSink,
    convos: Mutex<HashMap<String, ConvoCursor>>,
    wake: Notify,
}

impl GeminiWebConnector {
    pub fn from_init(init: ConnectorInit, secret: GeminiWebSecret) -> Self {
        let client = Arc::new(GeminiWebClient::new(crate::providers::http(), secret));
        Self::new(client, init.sink)
    }

    pub fn new(client: Arc<GeminiWebClient>, sink: EventSink) -> Self {
        Self {
            client,
            sink,
            convos: Mutex::new(HashMap::new()),
            wake: Notify::new(),
        }
    }

    async fn sync_once(&self, initial: bool) -> Result<(), ConnectorError> {
        let convos = self.client.list_conversations(LIST_PAGE_SIZE).await?;
        let mut to_load = Vec::new();

        for (idx, c) in convos.into_iter().enumerate() {
            self.sink
                .emit(Event::Thread(ThreadUpsert {
                    remote_id: c.id.clone(),
                    kind: ThreadKind::AiChat,
                    title: Some(c.title.clone()),
                    subtitle: Some("Gemini Ultra · gemini.google.com".into()),
                    participants: vec![Participant {
                        remote_id: "gemini".into(),
                        name: "Gemini".into(),
                        handle: Some("gemini.google.com".into()),
                        is_me: false,
                    }],
                    last_activity: c.updated_at,
                    ..Default::default()
                }))
                .await?;

            let should_load = {
                let mut map = self.convos.lock().await;
                let entry = map.entry(c.id.clone()).or_default();
                let changed = !entry.loaded || entry.updated_at != c.updated_at;
                entry.updated_at = c.updated_at;
                entry.last_cid = Some(c.id.clone());
                if initial {
                    idx < INITIAL_DETAIL_CONVOS
                } else {
                    changed
                }
            };
            if should_load {
                to_load.push(c.id);
            }
        }

        for cid in to_load {
            match self.client.list_turns(&cid, DETAIL_TURNS_LIMIT).await {
                Ok(turns) => {
                    let mut last_rid = None;
                    let mut last_rcid = None;
                    for t in &turns {
                        last_rid = Some(t.prompt_id.clone());
                        if let Some(rc) = &t.reply_id {
                            last_rcid = Some(rc.clone());
                        }
                        for msg in turn_to_upserts(&cid, t, initial) {
                            self.sink.emit(Event::Message(msg)).await?;
                        }
                    }
                    let mut map = self.convos.lock().await;
                    if let Some(entry) = map.get_mut(&cid) {
                        entry.loaded = true;
                        if last_rid.is_some() {
                            entry.last_rid = last_rid;
                        }
                        if last_rcid.is_some() {
                            entry.last_rcid = last_rcid;
                        }
                    }
                }
                Err(e) => debug!("gemini-ultra turn fetch failed for {cid}: {e}"),
            }
        }

        Ok(())
    }
}

fn turn_to_upserts(cid: &str, t: &GeminiTurn, historical: bool) -> Vec<MessageUpsert> {
    let ts = t.sent_at.unwrap_or_else(shhh_core::now_unix).max(1);
    let mut out = Vec::new();
    if !t.prompt.trim().is_empty() {
        out.push(MessageUpsert {
            remote_id: t.prompt_id.clone(),
            thread: cid.to_owned(),
            sender: None,
            sender_name: "You".into(),
            from_me: true,
            sent_at: ts,
            parts: vec![Part::text(t.prompt.clone())],
            status: MessageStatus::Sent,
            ai: false,
            historical,
            ..Default::default()
        });
    }
    if let (Some(rid), Some(text)) = (t.reply_id.as_ref(), t.reply.as_ref())
        && !text.trim().is_empty()
    {
        out.push(MessageUpsert {
            remote_id: rid.clone(),
            thread: cid.to_owned(),
            sender: Some("gemini".into()),
            sender_name: "Gemini".into(),
            from_me: false,
            sent_at: ts.saturating_add(1),
            parts: vec![Part::text(text.clone())],
            status: MessageStatus::Sent,
            ai: true,
            historical,
            ..Default::default()
        });
    }
    out
}

#[async_trait]
impl Connector for GeminiWebConnector {
    fn channel(&self) -> Channel {
        Channel::Ai
    }

    async fn run(self: Arc<Self>, _cursor: Option<String>) -> Result<(), ConnectorError> {
        self.sink.emit(Event::Account { state: AccountState::Connecting }).await?;
        self.sync_once(true).await?;
        self.sink.emit(Event::Account { state: AccountState::Live }).await?;

        loop {
            let _ = tokio::time::timeout(POLL_IDLE, self.wake.notified()).await;
            match self.sync_once(false).await {
                Ok(()) => {}
                Err(e @ ConnectorError::NeedsSignIn(_)) => return Err(e),
                Err(e) => {
                    self.sink
                        .emit(Event::Account {
                            state: AccountState::Degraded(e.to_string()),
                        })
                        .await?;
                }
            }
        }
    }

    async fn send(&self, out: Outgoing) -> Result<SendReceipt, ConnectorError> {
        // Local "New chat" threads use a decimal snowflake id (which would otherwise look like
        // hex to `canonical_id`). Only pass a conversation id for an existing Gemini thread.
        let is_new_chat = out.thread_title.is_empty() || out.thread_title == crate::NEW_CHAT_TITLE;
        let (cid, rid, rcid) = {
            let map = self.convos.lock().await;
            if let Some(c) = map.get(&out.thread) {
                (c.last_cid.clone(), c.last_rid.clone(), c.last_rcid.clone())
            } else if is_new_chat || out.thread.bytes().all(|b| b.is_ascii_digit()) {
                (None, None, None)
            } else {
                (canonical_id(&out.thread), None, None)
            }
        };

        let reply = self
            .client
            .generate(&out.body, cid.as_deref(), rid.as_deref(), rcid.as_deref())
            .await?;

        let now = shhh_core::now_unix();
        let adopted = (!reply.conversation_id.is_empty() && reply.conversation_id != out.thread)
            .then_some(reply.conversation_id.clone());
        let target_thread = adopted.clone().unwrap_or_else(|| out.thread.clone());
        {
            let mut map = self.convos.lock().await;
            let entry = map.entry(target_thread.clone()).or_default();
            if !reply.conversation_id.is_empty() {
                entry.last_cid = Some(reply.conversation_id.clone());
            }
            if reply.response_id.is_some() {
                entry.last_rid = reply.response_id.clone();
            }
            if reply.candidate_id.is_some() {
                entry.last_rcid = reply.candidate_id.clone();
            }
            entry.loaded = true;
            entry.updated_at = Some(now);
        }

        if is_new_chat {
            self.sink
                .emit(Event::Thread(ThreadUpsert {
                    remote_id: target_thread.clone(),
                    kind: ThreadKind::AiChat,
                    title: Some(crate::title_from(&out.body)),
                    subtitle: Some("Gemini Ultra · gemini.google.com".into()),
                    participants: vec![Participant {
                        remote_id: "gemini".into(),
                        name: "Gemini".into(),
                        handle: Some("gemini.google.com".into()),
                        is_me: false,
                    }],
                    last_activity: Some(now.max(1)),
                    ..Default::default()
                }))
                .await?;
        }

        let reply_remote_id = reply
            .candidate_id
            .clone()
            .unwrap_or_else(|| format!("{}-reply", out.local_id));
        self.sink
            .emit(Event::Message(MessageUpsert {
                remote_id: reply_remote_id,
                thread: target_thread,
                sender: Some("gemini".into()),
                sender_name: "Gemini".into(),
                from_me: false,
                sent_at: now.max(1),
                parts: vec![Part::text(reply.text)],
                status: MessageStatus::Sent,
                ai: true,
                ..Default::default()
            }))
            .await?;

        Ok(SendReceipt {
            thread: adopted,
            remote_id: reply.response_id.or(Some(out.local_id)),
            sent_at: now,
        })
    }

    async fn backfill(
        &self,
        thread: &str,
        _before: Option<&str>,
        limit: u32,
    ) -> Result<Backfill, ConnectorError> {
        let Some(cid) = canonical_id(thread) else {
            return Ok(Backfill::default());
        };
        let turns = self.client.list_turns(&cid, limit).await?;
        let mut messages = Vec::new();
        for t in &turns {
            messages.extend(turn_to_upserts(thread, t, true));
        }
        Ok(Backfill { messages, more: false })
    }
}

// ── Login ───────────────────────────────────────────────────────────────────────────────────

/// Waits inside `shhh-web` until the page is signed in on `gemini.google.com` with `SNlM0e`.
const GEMINI_SIGN_IN_JS: &str = r#"new Promise((resolve) => {
    const check = () => {
        if (location.hostname === "gemini.google.com" && window.WIZ_global_data && window.WIZ_global_data.SNlM0e) {
            resolve({ web_session: "1", email: String(window.WIZ_global_data.oPEP7c || "") });
            return;
        }
        setTimeout(check, 400);
    };
    check();
})"#;

pub struct GeminiWebLogin {
    asked: bool,
    base_url: Option<String>,
}

impl Default for GeminiWebLogin {
    fn default() -> Self {
        Self {
            asked: false,
            base_url: std::env::var("SHHH_GEMINI_WEB_BASE").ok().filter(|s| !s.is_empty()),
        }
    }
}

impl GeminiWebLogin {
    pub fn with_base_url(base_url: impl Into<String>) -> Self {
        Self {
            asked: false,
            base_url: Some(base_url.into()),
        }
    }
}

#[async_trait]
impl Login for GeminiWebLogin {
    async fn next(&mut self, input: Option<LoginInput>) -> LoginStep {
        match input {
            Some(LoginInput::Cancel) => LoginStep::Failed { reason: "Cancelled".into() },
            Some(LoginInput::Cookies(map)) if self.asked => {
                if map.get("web_session").map(String::as_str) == Some("1") {
                    let email = map.get("email").map(|s| s.trim()).filter(|s| !s.is_empty()).map(str::to_owned);
                    let who = match &email {
                        Some(e) => format!("{ACCOUNT_WHO}:{e}"),
                        None => ACCOUNT_WHO.into(),
                    };
                    let handle = email.unwrap_or_else(|| "gemini.google.com".into());
                    let profile = map.get("__shhh_profile").cloned().filter(|s| !s.is_empty());
                    let secret = GeminiWebSecret {
                        web_window: true,
                        profile,
                        base_url: self.base_url.clone(),
                        ..Default::default()
                    };
                    return LoginStep::Done(NewAccount {
                        channel: Channel::Ai,
                        who,
                        label: "Gemini Ultra".into(),
                        handle,
                        secret: serde_json::to_vec(&crate::AiSecret::gemini_web(secret))
                            .unwrap_or_default(),
                    });
                }
                let psid = map
                    .get("__Secure-1PSID")
                    .map(|s| s.trim().to_owned())
                    .filter(|s| !s.is_empty());
                let Some(psid) = psid else {
                    return LoginStep::Failed {
                        reason: "Google sign-in didn't return a Gemini session cookie (__Secure-1PSID).".into(),
                    };
                };
                let profile = map.get("__shhh_profile").cloned().filter(|s| !s.is_empty());
                let cookies: std::collections::BTreeMap<String, String> = map
                    .iter()
                    .filter(|(k, v)| k.as_str() != "__shhh_profile" && !v.trim().is_empty())
                    .map(|(k, v)| (k.clone(), v.trim().to_owned()))
                    .collect();
                let secret = GeminiWebSecret {
                    psid,
                    psidts: map.get("__Secure-1PSIDTS").cloned().filter(|s| !s.is_empty()),
                    psidcc: map.get("__Secure-1PSIDCC").cloned().filter(|s| !s.is_empty()),
                    cookies,
                    web_window: false,
                    base_url: self.base_url.clone(),
                    profile,
                };
                let client = GeminiWebClient::new(crate::providers::http(), secret.clone());
                match client.probe().await {
                    Ok(()) => LoginStep::Done(NewAccount {
                        channel: Channel::Ai,
                        who: ACCOUNT_WHO.into(),
                        label: "Gemini Ultra".into(),
                        handle: "gemini.google.com".into(),
                        secret: serde_json::to_vec(&crate::AiSecret::gemini_web(secret))
                            .unwrap_or_default(),
                    }),
                    Err(e) => LoginStep::Failed { reason: e.to_string() },
                }
            }
            _ => {
                self.asked = true;
                LoginStep::WebSignIn {
                    url: format!(
                        "{}/app",
                        self.base_url.as_deref().unwrap_or(DEFAULT_GEMINI_BASE)
                    ),
                    cookies: vec![
                        CookieWanted {
                            name: "__Secure-1PSID".into(),
                            domain: ".google.com".into(),
                            required: true,
                        },
                        CookieWanted {
                            name: "__Secure-1PSIDTS".into(),
                            domain: ".google.com".into(),
                            required: false,
                        },
                        CookieWanted {
                            name: "__Secure-1PSIDCC".into(),
                            domain: ".google.com".into(),
                            required: false,
                        },
                        CookieWanted {
                            name: "*".into(),
                            domain: ".google.com".into(),
                            required: false,
                        },
                        CookieWanted {
                            name: "*".into(),
                            domain: "gemini.google.com".into(),
                            required: false,
                        },
                    ],
                    extract_js: Some(GEMINI_SIGN_IN_JS.into()),
                    local_storage: Vec::new(),
                    visible: true,
                }
            }
        }
    }
}

#[cfg(test)]
mod unit_tests {
    use super::*;

    #[test]
    fn extracts_wiz_tokens_from_html() {
        let html = r#"window.WIZ_global_data = {"SNlM0e":"AJvZy_test_at","cfb2h":"boq_assistant_20261216","FdrFJe":"-123456789"};"#;
        assert_eq!(extract_wiz_value(html, "SNlM0e").as_deref(), Some("AJvZy_test_at"));
        assert_eq!(extract_wiz_value(html, "cfb2h").as_deref(), Some("boq_assistant_20261216"));
        assert_eq!(extract_wiz_value(html, "FdrFJe").as_deref(), Some("-123456789"));
    }

    #[test]
    fn parses_batchexecute_list_and_turns() {
        let inner_list = serde_json::to_string(&json!([
            Value::Null,
            Value::Null,
            [["c_0123456789abcdef", "Ultra plan test", Value::Null, Value::Null, Value::Null, [1792164349, 0]]]
        ]))
        .unwrap();
        let raw_list = format!(")]}}'\n\n123\n{}\n", json!([["wrb.fr", "MaZiqc", inner_list]]));
        let parsed = parse_batchexecute(&raw_list, "MaZiqc").unwrap();
        let convos = parse_conversation_list(&parsed);
        assert_eq!(convos.len(), 1);
        assert_eq!(convos[0].id, "0123456789abcdef");
        assert_eq!(convos[0].title, "Ultra plan test");
        assert_eq!(convos[0].updated_at, Some(1_792_164_349));

        let inner_turns = serde_json::to_string(&json!([
            [
                [
                    ["c_0123456789abcdef", "r_001"],
                    Value::Null,
                    [["Hello Gemini"]],
                    [[["rc_001", ["Hi from Ultra!"]]], Value::Null, Value::Null, "rc_001"],
                    [1792164349, 0]
                ]
            ]
        ]))
        .unwrap();
        let raw_turns = format!(")]}}'\n\n123\n{}\n", json!([["wrb.fr", "hNvQHb", inner_turns]]));
        let parsed_turns = parse_batchexecute(&raw_turns, "hNvQHb").unwrap();
        let turns = parse_turns(&parsed_turns);
        assert_eq!(turns.len(), 1);
        assert_eq!(turns[0].prompt, "Hello Gemini");
        assert_eq!(turns[0].reply.as_deref(), Some("Hi from Ultra!"));
    }
}
