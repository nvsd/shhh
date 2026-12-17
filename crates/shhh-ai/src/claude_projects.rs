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
}

impl ClaudeCodeCreds {
    fn is_expiring(&self, now_ms: u64) -> bool {
        self.expires_at_ms
            .is_some_and(|exp| exp <= now_ms.saturating_add(60_000))
    }
}

/// Tokens this process already refreshed, keyed by the refresh token Claude Code has stored.
/// Shared by every [`ClaudeProjectsClient`] so one stored token is refreshed only once.
static REFRESHED: std::sync::LazyLock<Mutex<HashMap<String, ClaudeCodeCreds>>> =
    std::sync::LazyLock::new(|| Mutex::new(HashMap::new()));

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

async fn read_raw_credentials_json() -> Option<String> {
    #[cfg(target_os = "macos")]
    {
        if let Ok(out) = tokio::process::Command::new("security")
            .args([
                "find-generic-password",
                "-s",
                "Claude Code-credentials",
                "-w",
            ])
            .output()
            .await
            && out.status.success()
        {
            let s = String::from_utf8_lossy(&out.stdout).trim().to_owned();
            if !s.is_empty() {
                return Some(s);
            }
        }
    }
    let path = claude_config_dir()?.join(".credentials.json");
    std::fs::read_to_string(path).ok()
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
        .or_else(|| {
            oauth["clientId"]
                .as_str()
                .map(str::to_owned)
                .filter(|s| !s.is_empty())
        })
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
        .or_else(|| {
            creds_val["trustedDeviceToken"]
                .as_str()
                .map(str::to_owned)
                .filter(|s| !s.is_empty())
        });

    Ok(ClaudeCodeCreds {
        access_token,
        refresh_token,
        expires_at_ms,
        client_id,
        organization_id,
        trusted_device_token,
    })
}

async fn load_system_credentials(
    fallback_org_id: Option<&str>,
) -> Result<ClaudeCodeCreds, ConnectorError> {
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
    #[serde(default)]
    pub topic: Option<String>,
    #[serde(default)]
    pub channel_session_id: Option<String>,
    #[serde(default)]
    pub overview_session_id: Option<String>,
    #[serde(default)]
    pub membership: Option<ChannelMembership>,
    #[serde(default)]
    pub last_activity_at: Option<String>,
    #[serde(default)]
    pub last_message_at: Option<String>,
    #[serde(default)]
    pub has_unread: Option<bool>,
    #[serde(default)]
    pub has_working_session: Option<bool>,
    #[serde(default)]
    pub needs_attention_thread_count: Option<u32>,
    #[serde(default)]
    pub archived_at: Option<String>,
    #[serde(default)]
    pub disabled_at: Option<String>,
}

impl ChannelProject {
    pub fn coordinator_session_id(&self) -> Option<&str> {
        self.channel_session_id
            .as_deref()
            .filter(|s| !s.is_empty())
            .or_else(|| {
                self.overview_session_id
                    .as_deref()
                    .filter(|s| !s.is_empty())
            })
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
        if let Some(topic) = self
            .topic
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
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
    #[serde(default)]
    pub account_id: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
struct ChannelsPage {
    #[serde(default)]
    data: Vec<ChannelProject>,
    #[serde(default)]
    next_cursor: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct BoundSession {
    pub id: String,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub status: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct ChannelMessage {
    pub id: String,
    #[serde(default)]
    pub body: Option<String>,
    #[serde(default)]
    pub display_name: Option<String>,
    #[serde(default)]
    pub author_account_id: Option<String>,
    #[serde(default)]
    pub author_session_id: Option<String>,
    #[serde(default)]
    pub author_agent_id: Option<String>,
    #[serde(default)]
    pub created_at: Option<String>,
    #[serde(default)]
    pub edited_at: Option<String>,
    #[serde(default)]
    pub thread_root_id: Option<String>,
    #[serde(default)]
    pub thread_status: Option<String>,
    #[serde(default)]
    pub server_notice: Option<String>,
    #[serde(default)]
    pub bound_sessions: Vec<BoundSession>,
}

#[derive(Clone, Debug, Deserialize)]
struct TimelinePage {
    #[serde(default)]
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

        // Re-read from local store first in case `claude` already refreshed it.
        let mut creds = self.creds_provider.load().await?;
        if creds.is_expiring(now_ms)
            && let Some(rt) = creds.refresh_token.clone()
        {
            // One refresh per stored token for the whole process: the sign-in probe and the
            // connector (and any restart) each build their own client, and without this each
            // refreshed the same token again.
            let mut refreshed = REFRESHED.lock().await;
            if let Some(r) = refreshed.get(&rt).filter(|r| !r.is_expiring(now_ms)) {
                creds.access_token = r.access_token.clone();
                creds.refresh_token = r.refresh_token.clone();
                creds.expires_at_ms = r.expires_at_ms;
            } else {
                match self.refresh_token(&rt, &creds.client_id).await {
                    Ok((new_access, new_refresh, expires_in)) => {
                        creds.access_token = new_access;
                        if let Some(r) = new_refresh {
                            creds.refresh_token = Some(r);
                        }
                        creds.expires_at_ms = expires_in.map(|s| now_ms.saturating_add(s * 1000));
                        refreshed.insert(rt, creds.clone());
                    }
                    Err(e) => {
                        warn!("claude-projects token refresh failed: {e}");
                    }
                }
            }
        }
        *guard = Some(creds.clone());
        Ok(creds)
    }

    async fn refresh_token(
        &self,
        refresh_token: &str,
        client_id: &str,
    ) -> Result<(String, Option<String>, Option<u64>), ConnectorError> {
        let resp = self
            .http
            .post(&self.oauth_token_url)
            .header("anthropic-beta", "oauth-2025-04-20")
            .json(&json!({
                "grant_type": "refresh_token",
                "refresh_token": refresh_token,
                "client_id": client_id,
            }))
            .send()
            .await
            .map_err(ConnectorError::transient)?;
        let status = resp.status();
        let body = resp.text().await.map_err(ConnectorError::transient)?;
        if !status.is_success() {
            return Err(ConnectorError::NeedsSignIn(format!(
                "Claude Code sign-in expired (HTTP {}). Run `claude` to refresh.",
                status.as_u16()
            )));
        }
        let v: Value = serde_json::from_str(&body).map_err(ConnectorError::fatal)?;
        let access = v["access_token"]
            .as_str()
            .filter(|s| !s.is_empty())
            .ok_or_else(|| ConnectorError::fatal("OAuth refresh returned no access_token"))?
            .to_owned();
        let refresh = v["refresh_token"]
            .as_str()
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let expires_in = v["expires_in"].as_u64();
        Ok((access, refresh, expires_in))
    }

    fn apply_headers(
        req: reqwest::RequestBuilder,
        creds: &ClaudeCodeCreds,
    ) -> reqwest::RequestBuilder {
        let mut r = req
            .bearer_auth(&creds.access_token)
            .header("anthropic-version", ANTHROPIC_VERSION);
        if let Some(org) = creds.organization_id.as_deref().filter(|s| !s.is_empty()) {
            r = r.header("x-organization-uuid", org);
        }
        if let Some(dev) = creds
            .trusted_device_token
            .as_deref()
            .filter(|s| !s.is_empty())
        {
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
            let resp = req.send().await.map_err(ConnectorError::transient)?;
            let status = resp.status();
            let text = resp.text().await.map_err(ConnectorError::transient)?;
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
            "Claude Code sign-in expired. Run `claude` and `/login`, then try again.".into(),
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
                path.push_str(
                    &url::form_urlencoded::byte_serialize(c.as_bytes()).collect::<String>(),
                );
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
        self.send_json(reqwest::Method::POST, &path, Some(&payload))
            .await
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
        let _: Value = self
            .send_json(reqwest::Method::POST, &path, Some(&payload))
            .await?;
        Ok(())
    }
}

fn validate_channel_id(id: &str) -> Result<(), ConnectorError> {
    if id.starts_with("chan_")
        && id.len() <= 128
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    {
        Ok(())
    } else {
        Err(ConnectorError::fatal(format!(
            "Invalid Claude Project id: {id}"
        )))
    }
}

fn is_valid_message_id(id: &str) -> bool {
    id.starts_with("cmsg_")
        && id.len() <= 160
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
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
            "Claude Code sign-in expired ({msg}). Run `claude` to refresh."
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
            .or_else(|| {
                std::env::var("SHHH_CLAUDE_PROJECTS_API_BASE")
                    .ok()
                    .filter(|s| !s.is_empty())
            })
            .unwrap_or_else(|| DEFAULT_API_BASE.to_owned());
        let creds = Arc::new(SystemCredsProvider {
            fallback_org_id: secret.organization_id,
        });
        let client = Arc::new(ClaudeProjectsClient::new(
            crate::providers::http(),
            api_base,
            creds,
        ));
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
        projects.sort_by(|a, b| b.last_activity_unix().cmp(&a.last_activity_unix()));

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
        && let Some(notice) = msg
            .server_notice
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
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
    Ok(SendReceipt {
        remote_id: None,
        sent_at: shhh_core::now_unix(),
    })
}

#[async_trait]
impl Connector for ClaudeProjectsConnector {
    fn channel(&self) -> Channel {
        Channel::Ai
    }

    async fn run(self: Arc<Self>, _cursor: Option<String>) -> Result<(), ConnectorError> {
        // The engine reports Connecting before calling run.
        self.sync_once(true).await?;
        self.sink
            .emit(Event::Account {
                state: AccountState::Live,
            })
            .await?;

        loop {
            let interval = self.poll_interval().await;
            let _ = tokio::time::timeout(interval, self.wake.notified()).await;
            match self.sync_once(false).await {
                Ok(()) => {}
                Err(e @ ConnectorError::NeedsSignIn(_)) => return Err(e),
                Err(e) => {
                    warn!("claude-projects poll failed: {e}");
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
        let res = self
            .client
            .send_message(
                &out.thread,
                &out.body,
                &out.local_id,
                out.reply_to.as_deref(),
            )
            .await;

        let receipt = match res {
            Ok(sent) => {
                if let Some(reason) = sent.delivery_blocked_reason.filter(|s| !s.is_empty()) {
                    return Err(ConnectorError::fatal(format!(
                        "Claude Projects blocked delivery: {reason}"
                    )));
                }
                SendReceipt {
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
                    debug!(
                        "claude-projects POST failed ({e}); falling back to `claude --cloud {sid}`"
                    );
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
        }
    }
}

impl ClaudeProjectsLogin {
    pub fn with_provider(
        api_base: impl Into<String>,
        creds_provider: Arc<dyn CredsProvider>,
    ) -> Self {
        Self {
            api_base: api_base.into(),
            creds_provider,
        }
    }
}

#[async_trait]
impl Login for ClaudeProjectsLogin {
    async fn next(&mut self, input: Option<LoginInput>) -> LoginStep {
        if matches!(input, Some(LoginInput::Cancel)) {
            return LoginStep::Failed {
                reason: "Cancelled".into(),
            };
        }
        let client = ClaudeProjectsClient::new(
            crate::providers::http(),
            self.api_base.clone(),
            self.creds_provider.clone(),
        );
        match client.probe().await {
            Ok(org_id) => {
                let secret = crate::AiSecret::claude_projects(ClaudeProjectsSecret {
                    organization_id: org_id,
                    api_base: if self.api_base == DEFAULT_API_BASE {
                        None
                    } else {
                        Some(self.api_base.clone())
                    },
                });
                LoginStep::Done(NewAccount {
                    channel: Channel::Ai,
                    who: ACCOUNT_WHO.into(),
                    label: "Claude Projects".into(),
                    handle: "claude.ai/code".into(),
                    secret: serde_json::to_vec(&secret).unwrap_or_default(),
                })
            }
            Err(e) => LoginStep::Failed {
                reason: e.to_string(),
            },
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
    if !(1..=12).contains(&month)
        || !(1..=31).contains(&day)
        || hour > 23
        || minute > 59
        || second > 60
    {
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
        assert_eq!(
            parse_rfc3339_unix("2026-10-16T15:25:49.307782Z"),
            Some(1_792_164_349)
        );
        assert_eq!(
            parse_rfc3339_unix("2026-10-16T08:25:49-07:00"),
            Some(1_792_164_349)
        );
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
        assert_eq!(
            parsed.refresh_token.as_deref(),
            Some("sk-ant-ort01-refresh")
        );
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
