//! Claude Code Projects (beta) connector.
//!
//! Reads the user's Claude Code Projects from Anthropic's `/v1/code/channels` endpoints using the
//! existing Claude Code CLI OAuth login (`Claude Code-credentials` in the macOS Keychain or
//! `~/.claude/.credentials.json`, plus `oauthAccount.organizationUuid` in `~/.claude.json`).
//!
//! No browser cookies or `claude.ai` scraping are required: `https://api.anthropic.com/v1/code/*`
//! accepts the Claude Code OAuth bearer token directly.
//!
//! Sending a message posts to `POST /v1/code/channels/{id}/messages` and, if that endpoint refuses
//! with a permission/method error while a coordinator session id is known, falls back to the
//! official `claude --cloud <session> -p` CLI route.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use shhh_core::Channel;
use shhh_core::connector::{
    Backfill, Connector, ConnectorError, ConnectorInit, EventSink, Outgoing, SendReceipt,
};
use shhh_core::event::{Event, MessageUpsert, ThreadUpsert};
use shhh_core::login::{Login, LoginInput, LoginStep, NewAccount};
use shhh_core::model::{AccountState, MessageStatus, Part, Participant, ThreadKind};
use tokio::sync::{Mutex, Notify};
use tracing::{debug, warn};

/// Default API host for Claude Code cloud & Projects endpoints.
pub const DEFAULT_API_BASE: &str = "https://api.anthropic.com";
/// OAuth token refresh host used by the Claude Code CLI.
pub const DEFAULT_OAUTH_TOKEN_URL: &str = "https://platform.claude.com/v1/oauth/token";
/// Default OAuth client id used by the Claude Code CLI.
pub const DEFAULT_OAUTH_CLIENT_ID: &str = "9d1c250a-e61b-44d9-88ed-5944d1962f5e";
/// Account `who` key (`ai:claude-projects`).
pub const ACCOUNT_WHO: &str = "claude-projects";

const ANTHROPIC_VERSION: &str = "2023-06-01";
const POLL_IDLE: Duration = Duration::from_secs(20);
const POLL_ACTIVE: Duration = Duration::from_secs(3);
const ACTIVE_WINDOW: Duration = Duration::from_secs(60);
const INITIAL_TIMELINE_PROJECTS: usize = 15;
const INITIAL_TIMELINE_LIMIT: u32 = 25;
const MAX_PROJECT_PAGES: usize = 5;

/// Secret persisted in Shhh's keychain for a `claude-projects` account.
///
/// The live OAuth token is read fresh from Claude Code's own credential store (macOS Keychain /
/// `~/.claude/.credentials.json`) so Shhh stays in sync whenever `claude` rotates it.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct ClaudeProjectsSecret {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub organization_id: Option<String>,
    /// claude.ai's own session (`sessionKey` and friends), from the person's browser. When set,
    /// Shhh reads Projects as claude.ai does, and Claude Code's sign-in isn't used at all.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub web_cookies: Option<std::collections::BTreeMap<String, String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub api_base: Option<String>,
}

/// Live OAuth credentials loaded from Claude Code's local store.
#[derive(Clone, Debug)]
pub struct ClaudeCodeCreds {
    pub access_token: String,
    pub refresh_token: Option<String>,
    /// Epoch milliseconds when `access_token` expires.
    pub expires_at_ms: Option<u64>,
    pub client_id: String,
    pub organization_id: Option<String>,
    pub trusted_device_token: Option<String>,
    /// A claude.ai session cookie header, used instead of the bearer token.
    pub cookie: Option<String>,
}

impl ClaudeCodeCreds {
    fn is_expiring(&self, now_ms: u64) -> bool {
        self.expires_at_ms.is_some_and(|exp| exp <= now_ms.saturating_add(60_000))
    }
}


/// claude.ai, where the person's own browser session works.
pub const WEB_BASE: &str = "https://claude.ai";
const WEB_UA: &str = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/18.0 Safari/605.1.15";

/// claude.ai's session, picked up from the person's browser.
pub struct WebCreds {
    pub cookies: std::collections::BTreeMap<String, String>,
    pub organization_id: Option<String>,
}

impl WebCreds {
    fn header(&self) -> String {
        self.cookies.iter().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>().join("; ")
    }

    /// The organization to read: claude.ai's `lastActiveOrg` cookie, else the first one
    /// `/api/organizations` lists.
    pub async fn find_org(&self, http: &reqwest::Client) -> Result<String, ConnectorError> {
        if let Some(o) = self.organization_id.clone().or_else(|| self.cookies.get("lastActiveOrg").cloned()) {
            return Ok(o);
        }
        let resp = http
            .get(format!("{WEB_BASE}/api/organizations"))
            .header("Cookie", self.header())
            .header("User-Agent", WEB_UA)
            .send()
            .await
            .map_err(ConnectorError::network)?;
        let status = resp.status();
        let text = resp.text().await.map_err(ConnectorError::network)?;
        if status == reqwest::StatusCode::UNAUTHORIZED || status == reqwest::StatusCode::FORBIDDEN {
            return Err(ConnectorError::NeedsSignIn(format!(
                "claude.ai didn't accept your browser's session (HTTP {}). Sign in at claude.ai in your browser, then try again.",
                status.as_u16()
            )));
        }
        let v: Value = serde_json::from_str(&text).map_err(|_| {
            ConnectorError::fatal(format!("claude.ai answered HTTP {} with something other than JSON (likely its bot check)", status.as_u16()))
        })?;
        v.as_array()
            .and_then(|a| a.first())
            .and_then(|o| o["uuid"].as_str())
            .map(str::to_owned)
            .ok_or_else(|| ConnectorError::fatal("claude.ai listed no organizations"))
    }
}

#[async_trait]
impl CredsProvider for WebCreds {
    async fn load(&self) -> Result<ClaudeCodeCreds, ConnectorError> {
        Ok(ClaudeCodeCreds {
            access_token: String::new(),
            refresh_token: None,
            expires_at_ms: None,
            client_id: String::new(),
            organization_id: self.organization_id.clone().or_else(|| self.cookies.get("lastActiveOrg").cloned()),
            trusted_device_token: None,
            cookie: Some(self.header()),
        })
    }
}

/// The browser cookies a claude.ai sign-in needs.
pub fn web_cookies_wanted() -> Vec<shhh_core::login::CookieWanted> {
    [("sessionKey*", true), ("lastActiveOrg", false), ("cf_clearance", false), ("__cf_bm", false), ("anthropic-device-id", false)]
        .into_iter()
        .map(|(n, r)| shhh_core::login::CookieWanted { name: n.into(), domain: ".claude.ai".into(), required: r })
        .collect()
}

/// How credentials are obtained (abstracted so tests can inject static credentials).
#[async_trait]
pub trait CredsProvider: Send + Sync {
    async fn load(&self) -> Result<ClaudeCodeCreds, ConnectorError>;
}

/// Reads Claude Code's own OAuth login from macOS Keychain / `~/.claude/.credentials.json` and
/// `~/.claude.json`.
#[derive(Clone, Debug, Default)]
pub struct SystemCredsProvider {
    pub fallback_org_id: Option<String>,
}

#[async_trait]
impl CredsProvider for SystemCredsProvider {
    async fn load(&self) -> Result<ClaudeCodeCreds, ConnectorError> {
        load_system_credentials(self.fallback_org_id.as_deref()).await
    }
}

fn claude_config_dir() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os("CLAUDE_CONFIG_DIR").filter(|v| !v.is_empty()) {
        return Some(PathBuf::from(dir));
    }
    home_dir().map(|h| h.join(".claude"))
}

fn claude_account_file() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os("CLAUDE_CONFIG_DIR").filter(|v| !v.is_empty()) {
        return Some(PathBuf::from(dir).join(".claude.json"));
    }
    home_dir().map(|h| h.join(".claude.json"))
}

fn home_dir() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
}

/// Claude Code's saved sign-in. It may exist more than once (one keychain item per config
/// folder or account, plus `.credentials.json`), and old copies stay behind, so every copy is
/// read and the one that lasts longest wins.
async fn read_raw_credentials_json() -> Option<String> {
    let mut found: Vec<String> = Vec::new();
    #[cfg(target_os = "macos")]
    {
        for (service, account) in claude_keychain_items().await {
            let mut args = vec!["find-generic-password".to_owned(), "-s".into(), service];
            if let Some(a) = account {
                args.push("-a".into());
                args.push(a);
            }
            args.push("-w".into());
            let run = tokio::process::Command::new("/usr/bin/security").args(&args).output();
            if let Ok(Ok(out)) = tokio::time::timeout(std::time::Duration::from_secs(60), run).await
                && out.status.success()
            {
                let s = String::from_utf8_lossy(&out.stdout).trim().to_owned();
                if !s.is_empty() {
                    found.push(s);
                }
            }
        }
    }
    if let Some(s) = claude_config_dir().and_then(|d| std::fs::read_to_string(d.join(".credentials.json")).ok()) {
        found.push(s);
    }
    let expiry = |s: &String| {
        serde_json::from_str::<Value>(s).ok().and_then(|v| v["claudeAiOauth"]["expiresAt"].as_u64()).unwrap_or(0)
    };
    found.into_iter().max_by_key(expiry)
}

/// Every keychain item named `Claude Code-credentials…` (names only; no secrets are read here).
#[cfg(target_os = "macos")]
async fn claude_keychain_items() -> Vec<(String, Option<String>)> {
    let mut items = vec![("Claude Code-credentials".to_owned(), None)];
    let run = tokio::process::Command::new("/usr/bin/security").arg("dump-keychain").output();
    let Ok(Ok(out)) = tokio::time::timeout(std::time::Duration::from_secs(20), run).await else { return items };
    let text = String::from_utf8_lossy(&out.stdout);
    let value = |line: &str| line.split_once("=\"").map(|(_, v)| v.trim_end().trim_end_matches('"').to_owned());
    let (mut svce, mut acct): (Option<String>, Option<String>) = (None, None);
    let mut flush = |svce: &mut Option<String>, acct: &mut Option<String>| {
        if let Some(s) = svce.take().filter(|s| s.starts_with("Claude Code-credentials")) {
            let pair = (s, acct.clone());
            if !items.contains(&pair) {
                items.push(pair);
            }
        }
        *acct = None;
    };
    for line in text.lines() {
        let t = line.trim_start();
        if t.starts_with("keychain:") {
            flush(&mut svce, &mut acct);
        } else if t.starts_with("\"svce\"") {
            svce = value(t);
        } else if t.starts_with("\"acct\"") {
            acct = value(t);
        }
    }
    flush(&mut svce, &mut acct);
    items
}

/// Parses Claude Code's `.credentials.json` + `.claude.json` blobs into [`ClaudeCodeCreds`].
pub fn parse_claude_code_credentials(
    credentials_json: Option<&str>,
    account_json: Option<&str>,
    fallback_org_id: Option<&str>,
) -> Result<ClaudeCodeCreds, ConnectorError> {
    let creds_val: Value = credentials_json
        .and_then(|s| serde_json::from_str(s).ok())
        .unwrap_or(Value::Null);
    let acct_val: Value = account_json
        .and_then(|s| serde_json::from_str(s).ok())
        .unwrap_or(Value::Null);

    let oauth = &creds_val["claudeAiOauth"];
    let env_token = std::env::var("CLAUDE_CODE_OAUTH_TOKEN")
        .ok()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty());

    let access_token = env_token
        .or_else(|| oauth["accessToken"].as_str().map(str::to_owned))
        .filter(|s| !s.is_empty())
        .ok_or_else(|| {
            ConnectorError::NeedsSignIn(
                "Claude Code isn't signed in on this computer. Run `claude` and `/login`, then try again."
                    .into(),
            )
        })?;

    let refresh_token = oauth["refreshToken"]
        .as_str()
        .map(str::to_owned)
        .filter(|s| !s.is_empty());
    let expires_at_ms = oauth["expiresAt"].as_u64();
    let client_id = std::env::var("CLAUDE_CODE_OAUTH_CLIENT_ID")
        .ok()
        .filter(|s| !s.is_empty())
        .or_else(|| oauth["clientId"].as_str().map(str::to_owned).filter(|s| !s.is_empty()))
        .unwrap_or_else(|| DEFAULT_OAUTH_CLIENT_ID.to_owned());

    let organization_id = acct_val["oauthAccount"]["organizationUuid"]
        .as_str()
        .or_else(|| creds_val["organizationUuid"].as_str())
        .or(fallback_org_id)
        .map(str::to_owned)
        .filter(|s| !s.is_empty());

    let trusted_device_token = std::env::var("CLAUDE_TRUSTED_DEVICE_TOKEN")
        .ok()
        .filter(|s| !s.is_empty())
        .or_else(|| creds_val["trustedDeviceToken"].as_str().map(str::to_owned).filter(|s| !s.is_empty()));

    Ok(ClaudeCodeCreds {
        access_token,
        refresh_token,
        expires_at_ms,
        client_id,
        organization_id,
        trusted_device_token,
        cookie: None,
    })
}

async fn load_system_credentials(fallback_org_id: Option<&str>) -> Result<ClaudeCodeCreds, ConnectorError> {
    let creds_raw = read_raw_credentials_json().await;
    let acct_raw = match claude_account_file() {
        Some(p) => std::fs::read_to_string(p).ok(),
        None => None,
    };
    parse_claude_code_credentials(creds_raw.as_deref(), acct_raw.as_deref(), fallback_org_id)
}

// ── Wire types ──────────────────────────────────────────────────────────────────────────────

#[derive(Clone, Debug, Deserialize)]
pub struct ChannelProject {
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default, deserialize_with = "lenient_str")]
    pub topic: Option<String>,
    #[serde(default, deserialize_with = "lenient_str")]
    pub channel_session_id: Option<String>,
    #[serde(default, deserialize_with = "lenient_str")]
    pub overview_session_id: Option<String>,
    #[serde(default)]
    pub membership: Option<ChannelMembership>,
    #[serde(default, deserialize_with = "lenient_str")]
    pub last_activity_at: Option<String>,
    #[serde(default, deserialize_with = "lenient_str")]
    pub last_message_at: Option<String>,
    #[serde(default, deserialize_with = "lenient_bool")]
    pub has_unread: Option<bool>,
    #[serde(default, deserialize_with = "lenient_bool")]
    pub has_working_session: Option<bool>,
    #[serde(default, deserialize_with = "lenient_u32")]
    pub needs_attention_thread_count: Option<u32>,
    #[serde(default, deserialize_with = "lenient_str")]
    pub archived_at: Option<String>,
    #[serde(default, deserialize_with = "lenient_str")]
    pub disabled_at: Option<String>,
}

impl ChannelProject {
    pub fn coordinator_session_id(&self) -> Option<&str> {
        self.channel_session_id
            .as_deref()
            .filter(|s| !s.is_empty())
            .or_else(|| self.overview_session_id.as_deref().filter(|s| !s.is_empty()))
    }

    pub fn is_archived(&self) -> bool {
        self.archived_at.as_deref().is_some_and(|s| !s.is_empty())
            || self.disabled_at.as_deref().is_some_and(|s| !s.is_empty())
    }

    pub fn last_activity_unix(&self) -> Option<u64> {
        self.last_activity_at
            .as_deref()
            .or(self.last_message_at.as_deref())
            .and_then(parse_rfc3339_unix)
    }

    pub fn subtitle(&self) -> String {
        let mut status_parts: Vec<String> = Vec::new();
        if self.has_working_session == Some(true) {
            status_parts.push("working".into());
        }
        if let Some(n) = self.needs_attention_thread_count.filter(|&n| n > 0) {
            status_parts.push(format!("{n} waiting"));
        }
        if let Some(topic) = self.topic.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            if status_parts.is_empty() {
                return format!("Claude Project · {topic}");
            }
            return format!("Claude Project · {} · {topic}", status_parts.join(", "));
        }
        if status_parts.is_empty() {
            "Claude Project".into()
        } else {
            format!("Claude Project · {}", status_parts.join(", "))
        }
    }
}

#[derive(Clone, Debug, Deserialize)]
pub struct ChannelMembership {
    #[serde(default, deserialize_with = "lenient_str")]
    pub account_id: Option<String>,
}

/// A number the API may send as a number or as text (`3` or `"3"`); anything else is none.
fn lenient_u32<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<u32>, D::Error> {
    Ok(match Value::deserialize(d)? {
        Value::Number(n) => n.as_u64().and_then(|n| u32::try_from(n).ok()),
        Value::String(s) => s.trim().parse().ok(),
        _ => None,
    })
}

/// Text the API may send as something else (`true` where a reason would go): only text is kept.
fn lenient_str<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    Ok(match Value::deserialize(d)? {
        Value::String(s) => Some(s),
        _ => None,
    })
}

/// A flag the API may send as a boolean, a number or text; anything else is none.
fn lenient_bool<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<bool>, D::Error> {
    Ok(match Value::deserialize(d)? {
        Value::Bool(b) => Some(b),
        Value::Number(n) => n.as_u64().map(|n| n != 0),
        Value::String(s) => match s.trim() {
            "true" | "1" => Some(true),
            "false" | "0" => Some(false),
            _ => None,
        },
        _ => None,
    })
}

/// A list where one item the API shaped differently is skipped instead of failing them all.
fn lenient_list<'de, D, T>(d: D) -> Result<Vec<T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: serde::de::DeserializeOwned,
{
    let items = Option::<Vec<Value>>::deserialize(d)?.unwrap_or_default();
    Ok(items
        .into_iter()
        .filter_map(|v| {
            serde_json::from_value(v)
                .map_err(|e| warn!("claude-projects: skipped an item the API shaped differently: {e}"))
                .ok()
        })
        .collect())
}

#[derive(Clone, Debug, Deserialize)]
struct ChannelsPage {
    #[serde(default, deserialize_with = "lenient_list")]
    data: Vec<ChannelProject>,
    #[serde(default)]
    next_cursor: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct BoundSession {
    pub id: String,
    #[serde(default, deserialize_with = "lenient_str")]
    pub title: Option<String>,
    #[serde(default, deserialize_with = "lenient_str")]
    pub status: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct ChannelMessage {
    pub id: String,
    #[serde(default, deserialize_with = "lenient_str")]
    pub body: Option<String>,
    #[serde(default, deserialize_with = "lenient_str")]
    pub display_name: Option<String>,
    #[serde(default, deserialize_with = "lenient_str")]
    pub author_account_id: Option<String>,
    #[serde(default, deserialize_with = "lenient_str")]
    pub author_session_id: Option<String>,
    #[serde(default, deserialize_with = "lenient_str")]
    pub author_agent_id: Option<String>,
    #[serde(default, deserialize_with = "lenient_str")]
    pub created_at: Option<String>,
    #[serde(default, deserialize_with = "lenient_str")]
    pub edited_at: Option<String>,
    #[serde(default, deserialize_with = "lenient_str")]
    pub thread_root_id: Option<String>,
    #[serde(default, deserialize_with = "lenient_str")]
    pub thread_status: Option<String>,
    #[serde(default, deserialize_with = "lenient_str")]
    pub server_notice: Option<String>,
    #[serde(default, deserialize_with = "lenient_list")]
    pub bound_sessions: Vec<BoundSession>,
}

#[derive(Clone, Debug, Deserialize)]
struct TimelinePage {
    #[serde(default, deserialize_with = "lenient_list")]
    data: Vec<ChannelMessage>,
    #[serde(default)]
    next_cursor: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct SendMessageResponse {
    pub message_id: String,
    #[serde(default)]
    pub created_at: Option<String>,
    #[serde(default)]
    pub delivery_blocked_reason: Option<String>,
}

// ── HTTP client ─────────────────────────────────────────────────────────────────────────────

/// What to do when Claude Code's sign-in has run out.
pub const CLAUDE_CODE_EXPIRED: &str = "Claude Code's sign-in on this computer has expired. Open Terminal and run `claude` once; then choose Sign in again here.";

pub struct ClaudeProjectsClient {
    http: reqwest::Client,
    api_base: String,
    oauth_token_url: String,
    creds_provider: Arc<dyn CredsProvider>,
    cached: Mutex<Option<ClaudeCodeCreds>>,
}

impl ClaudeProjectsClient {
    pub fn new(
        http: reqwest::Client,
        api_base: impl Into<String>,
        creds_provider: Arc<dyn CredsProvider>,
    ) -> Self {
        let base = api_base.into().trim_end_matches('/').to_owned();
        Self {
            http,
            api_base: base,
            oauth_token_url: DEFAULT_OAUTH_TOKEN_URL.to_owned(),
            creds_provider,
            cached: Mutex::new(None),
        }
    }

    pub fn with_oauth_token_url(mut self, url: impl Into<String>) -> Self {
        self.oauth_token_url = url.into();
        self
    }

    async fn credentials(&self, force_reload: bool) -> Result<ClaudeCodeCreds, ConnectorError> {
        let now_ms = now_unix_ms();
        let mut guard = self.cached.lock().await;
        if !force_reload
            && let Some(c) = guard.as_ref()
            && !c.is_expiring(now_ms)
        {
            return Ok(c.clone());
        }

        // Always Claude Code's own current token. Shhh never refreshes it: refreshing rotates the
        // refresh token, which signs Claude Code itself out on this computer.
        let creds = self.creds_provider.load().await?;
        if creds.is_expiring(now_ms) {
            return Err(ConnectorError::NeedsSignIn(CLAUDE_CODE_EXPIRED.into()));
        }
        *guard = Some(creds.clone());
        Ok(creds)
    }

    fn apply_headers(
        req: reqwest::RequestBuilder,
        creds: &ClaudeCodeCreds,
    ) -> reqwest::RequestBuilder {
        let mut r = match &creds.cookie {
            Some(c) => req
                .header("Cookie", c)
                .header("anthropic-client-platform", "web_claude_ai")
                .header("Origin", WEB_BASE)
                .header("Referer", format!("{WEB_BASE}/code"))
                .header("User-Agent", WEB_UA),
            None => req.bearer_auth(&creds.access_token),
        }
        .header("anthropic-version", ANTHROPIC_VERSION);
        if let Some(org) = creds.organization_id.as_deref().filter(|s| !s.is_empty()) {
            r = r.header("x-organization-uuid", org);
        }
        if let Some(dev) = creds.trusted_device_token.as_deref().filter(|s| !s.is_empty()) {
            r = r.header("X-Trusted-Device-Token", dev);
        }
        r
    }

    async fn send_json<T: serde::de::DeserializeOwned>(
        &self,
        method: reqwest::Method,
        path: &str,
        body: Option<&Value>,
    ) -> Result<T, ConnectorError> {
        let url = format!("{}{path}", self.api_base);
        for attempt in 0..2 {
            let creds = self.credentials(attempt > 0).await?;
            let mut req = Self::apply_headers(self.http.request(method.clone(), &url), &creds);
            if let Some(b) = body {
                req = req.json(b);
            }
            let resp = req.send().await.map_err(ConnectorError::network)?;
            let status = resp.status();
            let text = resp.text().await.map_err(ConnectorError::network)?;
            if status == reqwest::StatusCode::UNAUTHORIZED && attempt == 0 {
                continue;
            }
            if !status.is_success() {
                return Err(api_error(status, &text));
            }
            return serde_json::from_str(&text).map_err(|e| {
                ConnectorError::fatal(format!("Unexpected Claude Projects response: {e}"))
            });
        }
        Err(ConnectorError::NeedsSignIn(
            CLAUDE_CODE_EXPIRED.into(),
        ))
    }

    /// Lists joined Claude Code Projects (up to `MAX_PROJECT_PAGES` pages).
    pub async fn list_projects(&self) -> Result<Vec<ChannelProject>, ConnectorError> {
        let mut all = Vec::new();
        let mut cursor: Option<String> = None;
        for _ in 0..MAX_PROJECT_PAGES {
            let mut path = "/v1/code/channels?scope=joined&include_archived=true&include_needs_attention_thread_count=true&limit=200".to_owned();
            if let Some(c) = cursor.as_deref() {
                path.push_str("&cursor=");
                path.push_str(&url::form_urlencoded::byte_serialize(c.as_bytes()).collect::<String>());
            }
            let page: ChannelsPage = self.send_json(reqwest::Method::GET, &path, None).await?;
            all.extend(page.data);
            match page.next_cursor {
                Some(next) if !next.is_empty() && cursor.as_deref() != Some(next.as_str()) => {
                    cursor = Some(next);
                }
                _ => break,
            }
        }
        Ok(all)
    }

    /// Lightweight connectivity & auth probe (`limit=1`).
    pub async fn probe(&self) -> Result<Option<String>, ConnectorError> {
        let _page: ChannelsPage = self
            .send_json(
                reqwest::Method::GET,
                "/v1/code/channels?scope=joined&limit=1",
                None,
            )
            .await?;
        let creds = self.credentials(false).await?;
        Ok(creds.organization_id)
    }

    /// Fetches messages from a project's main timeline.
    pub async fn list_timeline(
        &self,
        channel_id: &str,
        cursor: Option<&str>,
        limit: u32,
    ) -> Result<(Vec<ChannelMessage>, Option<String>), ConnectorError> {
        validate_channel_id(channel_id)?;
        let limit = limit.clamp(1, 200);
        let mut path = format!("/v1/code/channels/{channel_id}/timeline?limit={limit}");
        if let Some(c) = cursor.filter(|s| !s.is_empty()) {
            path.push_str("&cursor=");
            path.push_str(&url::form_urlencoded::byte_serialize(c.as_bytes()).collect::<String>());
        }
        let page: TimelinePage = self.send_json(reqwest::Method::GET, &path, None).await?;
        Ok((page.data, page.next_cursor.filter(|s| !s.is_empty())))
    }

    /// Sends a message to a project's coordinator conversation (or replies into a thread).
    pub async fn send_message(
        &self,
        channel_id: &str,
        body: &str,
        client_message_id: &str,
        reply_to: Option<&str>,
    ) -> Result<SendMessageResponse, ConnectorError> {
        validate_channel_id(channel_id)?;
        let mut payload = json!({
            "body": body,
            "client_message_id": client_message_id,
        });
        if let Some(reply) = reply_to.filter(|s| is_valid_message_id(s)) {
            payload["reply_to_message_id"] = Value::String(reply.to_owned());
        }
        let path = format!("/v1/code/channels/{channel_id}/messages");
        self.send_json(reqwest::Method::POST, &path, Some(&payload)).await
    }

    /// Marks a project read up to `last_read_message_id` (best-effort).
    pub async fn mark_read(
        &self,
        channel_id: &str,
        last_read_message_id: &str,
    ) -> Result<(), ConnectorError> {
        validate_channel_id(channel_id)?;
        if !is_valid_message_id(last_read_message_id) {
            return Ok(());
        }
        let path = format!("/v1/code/channels/{channel_id}/mark_read");
        let payload = json!({ "last_read_message_id": last_read_message_id });
        let _: Value = self.send_json(reqwest::Method::POST, &path, Some(&payload)).await?;
        Ok(())
    }
}

fn validate_channel_id(id: &str) -> Result<(), ConnectorError> {
    if id.starts_with("chan_")
        && id.len() <= 128
        && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    {
        Ok(())
    } else {
        Err(ConnectorError::fatal(format!("Invalid Claude Project id: {id}")))
    }
}

fn is_valid_message_id(id: &str) -> bool {
    id.starts_with("cmsg_")
        && id.len() <= 160
        && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

fn api_error(status: reqwest::StatusCode, body: &str) -> ConnectorError {
    let v: Value = serde_json::from_str(body).unwrap_or_default();
    let msg = v["error"]["message"]
        .as_str()
        .or_else(|| v["error"].as_str())
        .unwrap_or(body)
        .chars()
        .take(300)
        .collect::<String>();
    let resource = v["error"]["resource"].as_str().unwrap_or("");
    match status.as_u16() {
        401 => ConnectorError::NeedsSignIn(format!(
            "{CLAUDE_CODE_EXPIRED} ({msg})"
        )),
        403 if resource == "untrusted_device" => ConnectorError::NeedsSignIn(
            "Your organization requires Trusted Devices for Claude Projects. Open `claude` once to enroll this machine."
                .into(),
        ),
        403 => ConnectorError::NeedsSignIn(format!("Claude Projects refused access: {msg}")),
        408 | 409 | 429 | 500..=599 => ConnectorError::Transient(msg),
        _ => ConnectorError::Fatal(msg),
    }
}

// ── Connector ───────────────────────────────────────────────────────────────────────────────

#[derive(Clone, Debug, Default)]
struct ProjectMeta {
    last_activity: Option<u64>,
    coordinator_session_id: Option<String>,
    viewer_account_id: Option<String>,
    timeline_loaded: bool,
}

pub struct ClaudeProjectsConnector {
    client: Arc<ClaudeProjectsClient>,
    sink: EventSink,
    projects: Mutex<HashMap<String, ProjectMeta>>,
    wake: Notify,
    active_until: Mutex<Option<Instant>>,
}

impl ClaudeProjectsConnector {
    pub fn from_init(init: ConnectorInit, secret: ClaudeProjectsSecret) -> Self {
        let api_base = secret
            .api_base
            .or_else(|| std::env::var("SHHH_CLAUDE_PROJECTS_API_BASE").ok().filter(|s| !s.is_empty()))
            .unwrap_or_else(|| DEFAULT_API_BASE.to_owned());
        if let Some(cookies) = secret.web_cookies {
            let creds = Arc::new(WebCreds { cookies, organization_id: secret.organization_id });
            let client = Arc::new(ClaudeProjectsClient::new(crate::providers::http(), WEB_BASE, creds));
            return Self::new(client, init.sink);
        }
        let creds = Arc::new(SystemCredsProvider {
            fallback_org_id: secret.organization_id,
        });
        let client = Arc::new(ClaudeProjectsClient::new(crate::providers::http(), api_base, creds));
        Self::new(client, init.sink)
    }

    pub fn new(client: Arc<ClaudeProjectsClient>, sink: EventSink) -> Self {
        Self {
            client,
            sink,
            projects: Mutex::new(HashMap::new()),
            wake: Notify::new(),
            active_until: Mutex::new(None),
        }
    }

    async fn sync_once(&self, initial: bool) -> Result<(), ConnectorError> {
        let mut projects = self.client.list_projects().await?;
        // Most recently active projects first.
        projects.sort_by_key(|p| std::cmp::Reverse(p.last_activity_unix()));

        let mut to_fetch_timeline: Vec<(String, Option<String>)> = Vec::new();
        for (idx, p) in projects.into_iter().enumerate() {
            if p.is_archived() {
                continue;
            }
            let last_activity = p.last_activity_unix();
            let viewer_account_id = p.membership.as_ref().and_then(|m| m.account_id.clone());
            let coord_id = p.coordinator_session_id().map(str::to_owned);
            let title = if p.name.trim().is_empty() {
                "Untitled project".to_owned()
            } else {
                p.name.clone()
            };
            let unread = p
                .needs_attention_thread_count
                .unwrap_or(0)
                .max(u32::from(p.has_unread.unwrap_or(false)));

            self.sink
                .emit(Event::Thread(ThreadUpsert {
                    remote_id: p.id.clone(),
                    kind: ThreadKind::AiChat,
                    title: Some(title),
                    subtitle: Some(p.subtitle()),
                    participants: vec![Participant {
                        remote_id: "claude".into(),
                        name: "Claude".into(),
                        handle: Some("claude.ai/code".into()),
                        is_me: false,
                    }],
                    unread: Some(unread),
                    last_activity,
                    ..Default::default()
                }))
                .await?;

            let should_fetch = {
                let mut map = self.projects.lock().await;
                let entry = map.entry(p.id.clone()).or_default();
                let changed = !entry.timeline_loaded || entry.last_activity != last_activity;
                entry.last_activity = last_activity;
                entry.coordinator_session_id = coord_id;
                if viewer_account_id.is_some() {
                    entry.viewer_account_id = viewer_account_id.clone();
                }
                if initial {
                    idx < INITIAL_TIMELINE_PROJECTS
                } else {
                    changed
                }
            };

            if should_fetch {
                to_fetch_timeline.push((p.id, viewer_account_id));
            }
        }

        for (project_id, viewer_id) in to_fetch_timeline {
            match self
                .client
                .list_timeline(&project_id, None, INITIAL_TIMELINE_LIMIT)
                .await
            {
                Ok((messages, _)) => {
                    for msg in messages.into_iter().rev() {
                        if let Some(upsert) =
                            to_message_upsert(&project_id, &msg, viewer_id.as_deref(), initial)
                        {
                            self.sink.emit(Event::Message(upsert)).await?;
                        }
                    }
                    let mut map = self.projects.lock().await;
                    if let Some(entry) = map.get_mut(&project_id) {
                        entry.timeline_loaded = true;
                    }
                }
                Err(e) => {
                    debug!("claude-projects timeline fetch failed for {project_id}: {e}");
                }
            }
        }

        Ok(())
    }

    async fn poll_interval(&self) -> Duration {
        let active = self.active_until.lock().await;
        if active.is_some_and(|t| Instant::now() < t) {
            POLL_ACTIVE
        } else {
            POLL_IDLE
        }
    }
}

fn to_message_upsert(
    project_id: &str,
    msg: &ChannelMessage,
    viewer_account_id: Option<&str>,
    historical: bool,
) -> Option<MessageUpsert> {
    let mut text = msg.body.as_deref().unwrap_or("").trim().to_owned();
    if text.is_empty()
        && let Some(notice) = msg.server_notice.as_deref().map(str::trim).filter(|s| !s.is_empty())
    {
        text = notice.to_owned();
    }
    if !msg.bound_sessions.is_empty() {
        let labels: Vec<String> = msg
            .bound_sessions
            .iter()
            .map(|s| {
                let title = s.title.as_deref().unwrap_or(&s.id);
                match s.status.as_deref() {
                    Some(st) if !st.is_empty() => format!("[Thread: {title} ({st})]"),
                    _ => format!("[Thread: {title}]"),
                }
            })
            .collect();
        if text.is_empty() {
            text = labels.join("\n");
        } else {
            text.push_str("\n\n");
            text.push_str(&labels.join("\n"));
        }
    }
    if text.is_empty() {
        return None;
    }

    let is_ai = msg.author_session_id.is_some() || msg.author_agent_id.is_some();
    let from_me = !is_ai
        && match (viewer_account_id, msg.author_account_id.as_deref()) {
            (Some(viewer), Some(author)) => viewer == author,
            _ => msg.author_account_id.is_some(),
        };
    let sender_name = if from_me {
        "You".to_owned()
    } else if is_ai {
        "Claude".to_owned()
    } else {
        msg.display_name
            .as_deref()
            .filter(|s| !s.is_empty())
            .unwrap_or("Teammate")
            .to_owned()
    };
    let sent_at = msg
        .created_at
        .as_deref()
        .and_then(parse_rfc3339_unix)
        .unwrap_or_else(shhh_core::now_unix)
        .max(1);
    let edited_at = msg.edited_at.as_deref().and_then(parse_rfc3339_unix);
    let reply_to = msg
        .thread_root_id
        .as_deref()
        .filter(|r| *r != msg.id)
        .map(str::to_owned);

    Some(MessageUpsert {
        remote_id: msg.id.clone(),
        thread: project_id.to_owned(),
        sender: if from_me {
            None
        } else if is_ai {
            Some("claude".into())
        } else {
            msg.author_account_id.clone()
        },
        sender_name,
        from_me,
        sent_at,
        parts: vec![Part::text(text)],
        status: MessageStatus::Sent,
        edited_at,
        reply_to,
        reactions: None,
        ai: is_ai,
        local_id: None,
        historical,
    })
}

/// Official CLI fallback: `claude -p <body> --cloud <session_id> --output-format json`.
async fn send_via_claude_cli(session_id: &str, body: &str) -> Result<SendReceipt, ConnectorError> {
    let out = tokio::process::Command::new("claude")
        .args(["-p", body, "--cloud", session_id, "--output-format", "json"])
        .output()
        .await
        .map_err(|e| ConnectorError::fatal(format!("Couldn't run `claude --cloud`: {e}")))?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_owned();
        return Err(ConnectorError::transient(if stderr.is_empty() {
            format!("`claude --cloud` exited with {}", out.status)
        } else {
            stderr
        }));
    }
    Ok(SendReceipt { thread: None,
        remote_id: None,
        sent_at: shhh_core::now_unix(),
    })
}

/// How soon a failed poll is tried again before it is shown.
const RETRY_SOON: Duration = Duration::from_secs(5);

/// Whether polling is getting through, as the account shows it.
enum Link {
    Live,
    /// One poll failed; not shown yet, since one miss is usually the network waking up.
    Missed,
    /// Failed twice in a row: the account shows why until a poll gets through.
    Degraded,
}

enum Poll {
    Ok,
    Failed(String),
}

impl Link {
    /// The account state to report, if it changes.
    fn step(&mut self, poll: Poll) -> Option<AccountState> {
        let (next, report) = match (std::mem::replace(self, Link::Live), poll) {
            (Link::Live | Link::Missed, Poll::Ok) => (Link::Live, None),
            (Link::Degraded, Poll::Ok) => (Link::Live, Some(AccountState::Live)),
            (Link::Live, Poll::Failed(_)) => (Link::Missed, None),
            (Link::Missed | Link::Degraded, Poll::Failed(why)) => {
                (Link::Degraded, Some(AccountState::Degraded(why)))
            }
        };
        *self = next;
        report
    }
}

#[async_trait]
impl Connector for ClaudeProjectsConnector {
    fn channel(&self) -> Channel {
        Channel::Ai
    }

    async fn run(self: Arc<Self>, _cursor: Option<String>) -> Result<(), ConnectorError> {
        // The engine reports Connecting before calling run.
        self.sync_once(true).await?;
        self.sink.emit(Event::Account { state: AccountState::Live }).await?;

        let mut link = Link::Live;
        loop {
            let interval = match link {
                // Right after waking from sleep the network isn't back yet: try again soon.
                Link::Missed => RETRY_SOON,
                _ => self.poll_interval().await,
            };
            let _ = tokio::time::timeout(interval, self.wake.notified()).await;
            let polled = match self.sync_once(false).await {
                Err(e @ ConnectorError::NeedsSignIn(_)) => return Err(e),
                Err(e) => {
                    warn!("claude-projects poll failed: {e}");
                    Poll::Failed(e.to_string())
                }
                Ok(()) => Poll::Ok,
            };
            if let Some(state) = link.step(polled) {
                self.sink.emit(Event::Account { state }).await?;
            }
        }
    }

    async fn send(&self, out: Outgoing) -> Result<SendReceipt, ConnectorError> {
        let res = self
            .client
            .send_message(&out.thread, &out.body, &out.local_id, out.reply_to.as_deref())
            .await;

        let receipt = match res {
            Ok(sent) => {
                if let Some(reason) = sent.delivery_blocked_reason.filter(|s| !s.is_empty()) {
                    return Err(ConnectorError::fatal(format!(
                        "Claude Projects blocked delivery: {reason}"
                    )));
                }
                SendReceipt { thread: None,
                    remote_id: Some(sent.message_id),
                    sent_at: sent
                        .created_at
                        .as_deref()
                        .and_then(parse_rfc3339_unix)
                        .unwrap_or_else(shhh_core::now_unix),
                }
            }
            Err(e) => {
                // If the direct channel POST was refused, try the official `claude --cloud` route
                // when we know the project's coordinator session id.
                let coord_id = self
                    .projects
                    .lock()
                    .await
                    .get(&out.thread)
                    .and_then(|m| m.coordinator_session_id.clone());
                if let Some(sid) = coord_id {
                    debug!("claude-projects POST failed ({e}); falling back to `claude --cloud {sid}`");
                    send_via_claude_cli(&sid, &out.body).await?
                } else {
                    return Err(e);
                }
            }
        };

        *self.active_until.lock().await = Some(Instant::now() + ACTIVE_WINDOW);
        self.wake.notify_one();
        Ok(receipt)
    }

    async fn mark_read(&self, thread: &str, up_to: &str) -> Result<(), ConnectorError> {
        let _ = self.client.mark_read(thread, up_to).await;
        Ok(())
    }

    async fn backfill(
        &self,
        thread: &str,
        before: Option<&str>,
        limit: u32,
    ) -> Result<Backfill, ConnectorError> {
        let viewer_id = self
            .projects
            .lock()
            .await
            .get(thread)
            .and_then(|m| m.viewer_account_id.clone());
        let (raw, next_cursor) = self.client.list_timeline(thread, before, limit).await?;
        let messages = raw
            .iter()
            .rev()
            .filter_map(|m| to_message_upsert(thread, m, viewer_id.as_deref(), true))
            .collect();
        Ok(Backfill {
            messages,
            more: next_cursor.is_some(),
        })
    }
}

// ── Login ───────────────────────────────────────────────────────────────────────────────────

pub struct ClaudeProjectsLogin {
    api_base: String,
    creds_provider: Arc<dyn CredsProvider>,
    injected: bool,
}

impl Default for ClaudeProjectsLogin {
    fn default() -> Self {
        let api_base = std::env::var("SHHH_CLAUDE_PROJECTS_API_BASE")
            .ok()
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| DEFAULT_API_BASE.to_owned());
        Self {
            api_base,
            creds_provider: Arc::new(SystemCredsProvider::default()),
            injected: false,
        }
    }
}

impl ClaudeProjectsLogin {
    /// Signs in with these credentials instead of claude.ai's browser session (tests, or
    /// Claude Code's own sign-in).
    pub fn with_provider(api_base: impl Into<String>, creds_provider: Arc<dyn CredsProvider>) -> Self {
        Self {
            api_base: api_base.into(),
            creds_provider,
            injected: true,
        }
    }

    async fn probe_provider(&self) -> LoginStep {
        let client = ClaudeProjectsClient::new(crate::providers::http(), self.api_base.clone(), self.creds_provider.clone());
        match client.probe().await {
            Ok(org_id) => LoginStep::Done(NewAccount {
                channel: Channel::Ai,
                who: match org_id.as_deref().filter(|s| !s.is_empty()) {
                    Some(id) => format!("{ACCOUNT_WHO}:{id}"),
                    None => ACCOUNT_WHO.into(),
                },
                label: "Claude Projects".into(),
                handle: "claude.ai/code".into(),
                secret: serde_json::to_vec(&crate::AiSecret::claude_projects(ClaudeProjectsSecret {
                    organization_id: org_id,
                    api_base: (self.api_base != DEFAULT_API_BASE).then(|| self.api_base.clone()),
                    web_cookies: None,
                }))
                .unwrap_or_default(),
            }),
            Err(e) => LoginStep::Failed { reason: e.to_string() },
        }
    }
}

#[async_trait]
impl Login for ClaudeProjectsLogin {
    async fn next(&mut self, input: Option<LoginInput>) -> LoginStep {
        if self.injected {
            return self.probe_provider().await;
        }
        let cookies = match input {
            Some(LoginInput::Cancel) => return LoginStep::Failed { reason: "Cancelled".into() },
            Some(LoginInput::Cookies(c)) => c,
            // claude.ai's own session from the person's browser (opens claude.ai there if needed).
            _ => {
                return LoginStep::WebSignIn {
                    url: format!("{WEB_BASE}/code"),
                    cookies: web_cookies_wanted(),
                    extract_js: None,
                    local_storage: Vec::new(),
                    visible: true,
                };
            }
        };
        let http = crate::providers::http();
        let mut web = WebCreds { cookies, organization_id: None };
        let org = match web.find_org(&http).await {
            Ok(o) => o,
            Err(e) => {
                warn!("claude-projects sign-in: {e}");
                return LoginStep::Failed { reason: e.to_string() };
            }
        };
        web.organization_id = Some(org.clone());
        let cookies = web.cookies.clone();
        let client = ClaudeProjectsClient::new(http, WEB_BASE, Arc::new(web));
        let probe = tokio::time::timeout(std::time::Duration::from_secs(60), client.probe())
            .await
            .unwrap_or_else(|_| Err(ConnectorError::transient("claude.ai didn't answer in time")));
        match probe {
            Ok(_) => LoginStep::Done(NewAccount {
                channel: Channel::Ai,
                who: ACCOUNT_WHO.into(),
                label: "Claude Projects".into(),
                handle: "claude.ai".into(),
                secret: serde_json::to_vec(&crate::AiSecret::claude_projects(ClaudeProjectsSecret {
                    organization_id: Some(org),
                    api_base: None,
                    web_cookies: Some(cookies),
                }))
                .unwrap_or_default(),
            }),
            Err(e) => {
                warn!("claude-projects sign-in probe failed: {e}");
                LoginStep::Failed { reason: format!("claude.ai signed you in, but Projects didn't load: {e}") }
            }
        }
    }
}

// ── Time helpers ────────────────────────────────────────────────────────────────────────────

fn now_unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

/// Parses an RFC 3339 timestamp (`YYYY-MM-DDTHH:MM:SS[.frac](Z|±HH:MM)`) into Unix seconds.
pub fn parse_rfc3339_unix(s: &str) -> Option<u64> {
    let s = s.trim();
    if s.len() < 20 {
        return None;
    }
    let year: i64 = s.get(0..4)?.parse().ok()?;
    if s.as_bytes().get(4) != Some(&b'-') {
        return None;
    }
    let month: u32 = s.get(5..7)?.parse().ok()?;
    if s.as_bytes().get(7) != Some(&b'-') {
        return None;
    }
    let day: u32 = s.get(8..10)?.parse().ok()?;
    let sep = *s.as_bytes().get(10)?;
    if sep != b'T' && sep != b't' && sep != b' ' {
        return None;
    }
    let hour: i64 = s.get(11..13)?.parse().ok()?;
    if s.as_bytes().get(13) != Some(&b':') {
        return None;
    }
    let minute: i64 = s.get(14..16)?.parse().ok()?;
    if s.as_bytes().get(16) != Some(&b':') {
        return None;
    }
    let second: i64 = s.get(17..19)?.parse().ok()?;
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) || hour > 23 || minute > 59 || second > 60 {
        return None;
    }

    let mut rest = &s[19..];
    if let Some(r) = rest.strip_prefix('.') {
        let digits = r.bytes().take_while(|b| b.is_ascii_digit()).count();
        rest = &r[digits..];
    }

    let tz_offset_secs: i64 = if rest.eq_ignore_ascii_case("Z") {
        0
    } else if rest.len() == 6 && (rest.starts_with('+') || rest.starts_with('-')) {
        let sign = if rest.starts_with('+') { 1 } else { -1 };
        let th: i64 = rest.get(1..3)?.parse().ok()?;
        if rest.as_bytes().get(3) != Some(&b':') {
            return None;
        }
        let tm: i64 = rest.get(4..6)?.parse().ok()?;
        sign * (th * 3600 + tm * 60)
    } else {
        return None;
    };

    // Howard Hinnant's civil-from-days inverse algorithm (days since 1970-01-01).
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let m = month as i64;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + day as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;

    let secs = days * 86_400 + hour * 3600 + minute * 60 + second - tz_offset_secs;
    u64::try_from(secs).ok()
}

#[cfg(test)]
mod unit_tests {
    use super::*;

    #[test]
    fn parses_rfc3339_timestamps() {
        assert_eq!(parse_rfc3339_unix("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(parse_rfc3339_unix("2026-10-16T15:25:49.307782Z"), Some(1_792_164_349));
        assert_eq!(parse_rfc3339_unix("2026-10-16T08:25:49-07:00"), Some(1_792_164_349));
        assert_eq!(parse_rfc3339_unix("not-a-date"), None);
    }

    #[test]
    fn parses_claude_code_credentials_and_org() {
        let creds = r#"{
            "claudeAiOauth": {
                "accessToken": "sk-ant-oat01-testtoken",
                "refreshToken": "sk-ant-ort01-refresh",
                "expiresAt": 1900000000000
            },
            "trustedDeviceToken": "dev_tok_1"
        }"#;
        let acct = r#"{ "oauthAccount": { "organizationUuid": "org-uuid-123" } }"#;
        let parsed = parse_claude_code_credentials(Some(creds), Some(acct), None).unwrap();
        assert_eq!(parsed.access_token, "sk-ant-oat01-testtoken");
        assert_eq!(parsed.refresh_token.as_deref(), Some("sk-ant-ort01-refresh"));
        assert_eq!(parsed.organization_id.as_deref(), Some("org-uuid-123"));
        assert_eq!(parsed.trusted_device_token.as_deref(), Some("dev_tok_1"));
    }

    #[test]
    fn validates_channel_and_message_ids() {
        assert!(validate_channel_id("chan_01AbCdEf99").is_ok());
        assert!(validate_channel_id("../etc/passwd").is_err());
        assert!(is_valid_message_id("cmsg_01XyZ"));
        assert!(!is_valid_message_id("cse_01XyZ"));
    }
}
