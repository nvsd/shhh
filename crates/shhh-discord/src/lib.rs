//! Discord for Shhh.
//!
//! Discord has no API for a person's own DMs (bots can't see them), so Shhh acts as a Discord
//! client for the signed-in user: QR sign-in with the phone app, the user gateway for live
//! messages, and the same HTTP calls the web client makes. It stays polite to avoid looking
//! like a bot: DMs and group DMs only, a small catch-up after each reconnect, history only when
//! the person scrolls, and sends only when the person presses send (never retried).
//!
//! The token lives in the keychain, never in the database.

#![forbid(unsafe_code)]

pub mod gateway;
pub mod map;
pub mod remote_auth;
pub mod rest;

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use shhh_core::Channel;
use shhh_core::connector::{Backfill, Connector, ConnectorError, ConnectorInit, EventSink, Outgoing, SendReceipt};
use shhh_core::event::Event;
use shhh_core::login::{Login, LoginInput, LoginStep, NewAccount};
use shhh_core::model::AccountState;
use shhh_sync::ConnectorFactory;
use tokio::sync::mpsc;

use crate::map::Users;
use crate::remote_auth::Progress;
use crate::rest::Rest;

/// What the keychain holds for a Discord account.
#[derive(Clone, Serialize, Deserialize)]
pub struct DiscordSecret {
    pub token: String,
    pub user_id: String,
}

impl std::fmt::Debug for DiscordSecret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DiscordSecret").field("user_id", &self.user_id).field("token", &"<redacted>").finish()
    }
}

/// Where Discord lives. Tests point these at local servers.
#[derive(Clone, Debug)]
pub struct Endpoints {
    pub api: String,
    pub gateway: String,
    pub remote_auth: String,
}

impl Default for Endpoints {
    fn default() -> Self {
        Endpoints {
            api: "https://discord.com/api/v9".into(),
            gateway: gateway::GATEWAY.into(),
            remote_auth: remote_auth::GATEWAY.into(),
        }
    }
}

#[derive(Default)]
pub struct DiscordFactory {
    pub endpoints: Endpoints,
}

impl ConnectorFactory for DiscordFactory {
    fn channel(&self) -> Channel {
        Channel::Discord
    }

    fn build(&self, init: ConnectorInit) -> Result<Arc<dyn Connector>, ConnectorError> {
        let secret: DiscordSecret = serde_json::from_slice(&init.secret)
            .map_err(|_| ConnectorError::NeedsSignIn("Sign in to Discord again".into()))?;
        Ok(Arc::new(DiscordConnector::new(secret, init.sink, self.endpoints.clone())))
    }

    fn login(&self, _variant: Option<&str>) -> Box<dyn Login> {
        Box::new(DiscordLogin::new(self.endpoints.clone()))
    }
}

// ---- sign-in -------------------------------------------------------------------------------

/// Reads the token discord.com keeps in local storage. Discord deletes `window.localStorage`
/// on load, but a fresh same-origin iframe still has it, which is where the token lives (a
/// JSON string). If an old dead token sits in the web view's storage, clears it so the login
/// form stays usable; otherwise polls for ~14 minutes while the person signs in, then returns
/// `{token}`.
const TOKEN_JS: &str = r#"(async () => {
  const ls = () => { const f = document.createElement("iframe"); document.documentElement.appendChild(f); return f; };
  const read = () => { try { const f = ls(); const t = f.contentWindow.localStorage.getItem("token"); f.remove(); return t; } catch (e) { return null; } };
  const clear = () => { try { const f = ls(); f.contentWindow.localStorage.removeItem("token"); f.contentWindow.localStorage.removeItem("tokens"); f.remove(); } catch (e) {} };
  for (let i = 0; i < 560; i++) {
    let t = read();
    if (t) {
      try { t = JSON.parse(t); } catch (e) {}
      if (typeof t === "string" && t.length > 0) {
        try {
          const r = await fetch("/api/v9/users/@me", { headers: { Authorization: t } });
          if (r.status === 401) {
            clear();
            if (!location.pathname.startsWith("/login")) location.replace("/login");
            await new Promise(r => setTimeout(r, 1500));
            continue;
          }
        } catch (e) {}
        return { token: t };
      }
    }
    await new Promise(r => setTimeout(r, 1500));
  }
  return { __error: "Didn't see you sign in to Discord in time." };
})()"#;

pub struct DiscordLogin {
    endpoints: Endpoints,
    progress: Option<mpsc::Receiver<Progress>>,
    task: Option<tokio::task::JoinHandle<()>>,
    /// Signing in with the phone QR instead of the browser window.
    qr: bool,
    /// Already shown the sign-in window (web flow).
    asked: bool,
}

impl DiscordLogin {
    pub fn new(endpoints: Endpoints) -> Self {
        // The browser window is the default; the QR flow hits Discord's CAPTCHA.
        Self::with_mode(endpoints, std::env::var("SHHH_DISCORD_QR").is_ok_and(|v| v == "1"))
    }

    /// `qr`: sign in with the phone QR instead of the browser window.
    pub fn with_mode(endpoints: Endpoints, qr: bool) -> Self {
        DiscordLogin { endpoints, progress: None, task: None, qr, asked: false }
    }

    async fn finish(&self, token: String, id: String, username: String) -> LoginStep {
        // Confirm the token works and pick up the display name, using Phoenix's wire client
        // against real Discord so the token isn't flagged on first use.
        let me = if self.endpoints.api.starts_with("https://discord.com") {
            match discord_client_rest::rest::RestClient::connect(token.clone(), None, None, None, None).await {
                Ok(client) => client
                    .get::<Value>("users/@me", None, None)
                    .await
                    .map_err(|e| ConnectorError::Fatal(e.to_string())),
                Err(e) => Err(ConnectorError::Fatal(e.to_string())),
            }
        } else {
            let mut rest = Rest::with_base(&self.endpoints.api, Some(token.clone()));
            rest.refresh_build_number().await;
            rest.get("/users/@me").await
        };
        let (id, username, label) = match me {
            Ok(u) => {
                let username = u["username"].as_str().unwrap_or(&username).to_owned();
                let label = u["global_name"].as_str().filter(|s| !s.is_empty()).unwrap_or(&username).to_owned();
                (u["id"].as_str().unwrap_or(&id).to_owned(), username, label)
            }
            Err(e) => return LoginStep::Failed { reason: format!("Discord didn't accept the sign-in: {e}") },
        };
        let secret = serde_json::to_vec(&DiscordSecret { token, user_id: id.clone() }).unwrap_or_default();
        LoginStep::Done(NewAccount {
            channel: Channel::Discord,
            who: id,
            label,
            handle: format!("@{username}"),
            secret,
        })
    }
}

impl Drop for DiscordLogin {
    fn drop(&mut self) {
        if let Some(t) = self.task.take() {
            t.abort();
        }
    }
}

#[async_trait]
impl Login for DiscordLogin {
    async fn next(&mut self, input: Option<LoginInput>) -> LoginStep {
        if let Some(LoginInput::Cancel) = input {
            if let Some(t) = self.task.take() {
                t.abort();
            }
            return LoginStep::Failed { reason: "Cancelled".into() };
        }
        // Browser window: sign in on discord.com, then read the token it stores there. No QR,
        // so no CAPTCHA on the ticket exchange.
        if !self.qr {
            if let Some(LoginInput::Cookies(found)) = &input {
                let raw = found.get("token").cloned().unwrap_or_default();
                let token = serde_json::from_str::<String>(&raw).unwrap_or(raw).trim().to_owned();
                if token.is_empty() {
                    tracing::warn!("discord web sign-in returned no token");
                    return LoginStep::Failed {
                        reason: "Discord didn't hand over the sign-in. Open discord.com in your browser, sign in, then try again.".into(),
                    };
                }
                tracing::info!(
                    token_len = token.len(),
                    has_dots = token.matches('.').count(),
                    "discord web sign-in: got a token"
                );
                return self.finish(token, String::new(), String::new()).await;
            }
            if !self.asked {
                self.asked = true;
                return LoginStep::WebSignIn {
                    url: "https://discord.com/login".into(),
                    cookies: Vec::new(),
                    // Read from the real browser; the window + script is only the fallback.
                    extract_js: Some(TOKEN_JS.into()),
                    local_storage: vec!["token".into()],
                    visible: true,
                };
            }
            return LoginStep::Failed { reason: "Waiting for the sign-in window".into() };
        }
        if self.progress.is_none() {
            let (tx, rx) = mpsc::channel(8);
            let url = self.endpoints.remote_auth.clone();
            let rest = Rest::with_base(&self.endpoints.api, None);
            self.task = Some(tokio::spawn(async move { remote_auth::run(&url, rest, tx).await }));
            self.progress = Some(rx);
        }
        let next = self.progress.as_mut().expect("started").recv().await;
        match next {
            Some(Progress::Qr(url)) => LoginStep::ShowQr {
                data: url,
                hint: "Open Discord on your phone, go to Settings, tap Scan QR Code, and point it here.".into(),
            },
            Some(Progress::Scanned { username, .. }) => LoginStep::Confirming { who: username },
            Some(Progress::Token { token, id, username }) => self.finish(token, id, username).await,
            Some(Progress::Failed(reason)) => LoginStep::Failed { reason },
            None => LoginStep::Failed { reason: "The sign-in stopped.".into() },
        }
    }
}

// ---- the connector -------------------------------------------------------------------------

/// How much to fetch after a reconnect: a few messages for the busiest DMs, spaced out.
const CATCH_UP_CHANNELS: usize = 15;
const CATCH_UP_MESSAGES: u32 = 25;

pub struct DiscordConnector {
    secret: DiscordSecret,
    sink: EventSink,
    rest: tokio::sync::RwLock<Rest>,
    /// Phoenix wire-emulated REST client (TLS/H2 impersonation + shared ClientSession) for real Discord.
    phoenix: tokio::sync::RwLock<Option<Arc<discord_client_rest::rest::RestClient>>>,
    endpoints: Endpoints,
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    users: Users,
    /// DMs and group DMs we follow.
    channels: HashSet<String>,
    /// Newest message id seen anywhere: the resume cursor.
    newest: u64,
}

impl DiscordConnector {
    pub fn new(secret: DiscordSecret, sink: EventSink, endpoints: Endpoints) -> Self {
        let rest = Rest::with_base(&endpoints.api, Some(secret.token.clone()));
        let mut users = Users::default();
        users.me = secret.user_id.clone();
        DiscordConnector {
            secret,
            sink,
            rest: tokio::sync::RwLock::new(rest),
            phoenix: tokio::sync::RwLock::new(None),
            endpoints,
            state: Mutex::new(State { users, ..Default::default() }),
        }
    }

    async fn rest(&self) -> Rest {
        self.rest.read().await.clone()
    }

    async fn api_get(&self, path: &str) -> Result<Value, ConnectorError> {
        if let Some(client) = self.phoenix.read().await.clone() {
            let trimmed = path.trim_start_matches('/');
            let (base, query) = match trimmed.split_once('?') {
                Some((p, qs)) => {
                    let map: HashMap<String, String> = qs
                        .split('&')
                        .filter_map(|kv| kv.split_once('=').map(|(k, v)| (k.to_owned(), v.to_owned())))
                        .collect();
                    (p, Some(map))
                }
                None => (trimmed, None),
            };
            return client.get::<Value>(base, query, None).await.map_err(map_phoenix_err);
        }
        self.rest().await.get(path).await
    }

    async fn api_post(&self, path: &str, body: &Value) -> Result<Value, ConnectorError> {
        if let Some(client) = self.phoenix.read().await.clone() {
            let trimmed = path.trim_start_matches('/');
            return client
                .post::<Value, Value>(trimmed, Some(body.clone()), None)
                .await
                .map_err(map_phoenix_err);
        }
        self.rest().await.post(path, body).await
    }

    /// One gateway dispatch.
    pub async fn dispatch(self: &Arc<Self>, t: &str, d: &Value) -> Result<(), ConnectorError> {
        match t {
            "READY" => self.on_ready(d).await?,
            "MESSAGE_CREATE" | "MESSAGE_UPDATE" => {
                if d["guild_id"].is_string() || !d["author"].is_object() {
                    return Ok(());
                }
                let channel = d["channel_id"].as_str().unwrap_or_default().to_owned();
                let known = self.state.lock().unwrap().channels.contains(&channel);
                if !known {
                    // A brand-new DM: fetch the channel so the thread has its people.
                    if let Ok(c) = self.api_get(&format!("/channels/{channel}")).await {
                        if map::is_private(&c) {
                            let th = {
                                let mut s = self.state.lock().unwrap();
                                s.channels.insert(channel.clone());
                                map::to_thread(&c, &mut s.users)
                            };
                            self.sink.emit(Event::Thread(th)).await?;
                        } else {
                            return Ok(());
                        }
                    }
                }
                let (m, moved) = {
                    let mut s = self.state.lock().unwrap();
                    let m = map::to_message(d, &mut s.users, false);
                    let id = map::snowflake(&m.remote_id);
                    let moved = t == "MESSAGE_CREATE" && id > s.newest;
                    if moved {
                        s.newest = id;
                    }
                    (m, moved)
                };
                self.sink.emit(Event::Message(m)).await?;
                if moved {
                    let c = self.state.lock().unwrap().newest.to_string();
                    self.sink.emit(Event::Cursor { cursor: c }).await?;
                }
            }
            "MESSAGE_DELETE" => {
                if d["guild_id"].is_null() {
                    self.sink
                        .emit(Event::MessageGone {
                            thread: d["channel_id"].as_str().unwrap_or_default().into(),
                            message: d["id"].as_str().unwrap_or_default().into(),
                        })
                        .await?;
                }
            }
            "CHANNEL_CREATE" | "CHANNEL_UPDATE" if map::is_private(d) => {
                let th = {
                    let mut s = self.state.lock().unwrap();
                    s.channels.insert(d["id"].as_str().unwrap_or_default().into());
                    map::to_thread(d, &mut s.users)
                };
                self.sink.emit(Event::Thread(th)).await?;
            }
            "CHANNEL_DELETE" if map::is_private(d) => {
                let id = d["id"].as_str().unwrap_or_default().to_owned();
                self.state.lock().unwrap().channels.remove(&id);
                self.sink.emit(Event::ThreadGone { thread: id }).await?;
            }
            "MESSAGE_ACK" => {
                let channel = d["channel_id"].as_str().unwrap_or_default().to_owned();
                if self.state.lock().unwrap().channels.contains(&channel) {
                    self.sink
                        .emit(Event::Read {
                            thread: channel,
                            up_to: d["message_id"].as_str().map(str::to_owned),
                            by_me: true,
                        })
                        .await?;
                }
            }
            "TYPING_START" => {
                let who = d["user_id"].as_str().unwrap_or_default();
                if d["guild_id"].is_null() && who != self.secret.user_id {
                    self.sink
                        .emit(Event::Typing {
                            thread: d["channel_id"].as_str().unwrap_or_default().into(),
                            who: who.into(),
                        })
                        .await?;
                }
            }
            "USER_UPDATE" if d["id"].as_str() == Some(self.secret.user_id.as_str()) => {
                self.state.lock().unwrap().users.learn(d);
                self.sink.emit(profile_event(d)).await?;
            }
            _ => {}
        }
        Ok(())
    }

    async fn on_ready(self: &Arc<Self>, d: &Value) -> Result<(), ConnectorError> {
        let (threads, recent, since) = {
            let mut s = self.state.lock().unwrap();
            let since = (s.newest > 0).then_some(s.newest);
            s.users.learn(&d["user"]);
            for u in d["users"].as_array().into_iter().flatten() {
                s.users.learn(u);
            }
            // Read state comes as a list, or as {entries: [...]} with newer capabilities.
            let entries = d["read_state"]["entries"].as_array().or(d["read_state"].as_array()).cloned().unwrap_or_default();
            let read: HashMap<&str, (u64, u64)> = entries
                .iter()
                .filter_map(|e| {
                    Some((
                        e["id"].as_str()?,
                        (map::snowflake(e["last_message_id"].as_str().unwrap_or("0")), e["mention_count"].as_u64().unwrap_or(0)),
                    ))
                })
                .collect();
            let mut threads = Vec::new();
            let mut recent: Vec<(u64, String)> = Vec::new();
            for c in d["private_channels"].as_array().into_iter().flatten() {
                if !map::is_private(c) {
                    continue;
                }
                let id = c["id"].as_str().unwrap_or_default().to_owned();
                let last = map::snowflake(c["last_message_id"].as_str().unwrap_or("0"));
                let mut th = map::to_thread(c, &mut s.users);
                th.unread = Some(match read.get(id.as_str()) {
                    Some((seen, mentions)) if last > *seen => (*mentions).max(1) as u32,
                    Some(_) => 0,
                    None => 0,
                });
                s.channels.insert(id.clone());
                threads.push(th);
                if last > 0 {
                    recent.push((last, id));
                }
            }
            recent.sort_unstable_by(|a, b| b.cmp(a));
            (threads, recent, since)
        };
        tracing::info!(dms = threads.len(), catch_up = recent.len(), "discord ready");
        self.sink.emit(Event::Account { state: AccountState::Live }).await?;
        self.sink.emit(profile_event(&d["user"])).await?;
        for th in threads {
            self.sink.emit(Event::Thread(th)).await?;
        }

        // Catch up off the gateway task, so heartbeats keep going.
        let wanted: Vec<String> = recent
            .into_iter()
            .filter(|(last, _)| since.is_none_or(|s| *last > s))
            .take(CATCH_UP_CHANNELS)
            .map(|(_, id)| id)
            .collect();
        let me = self.clone();
        tokio::spawn(async move {
            for (i, channel) in wanted.iter().enumerate() {
                if i > 0 {
                    tokio::time::sleep(std::time::Duration::from_millis(700)).await;
                }
                let q = match since {
                    Some(s) => format!("/channels/{channel}/messages?limit=50&after={s}"),
                    None => format!("/channels/{channel}/messages?limit={CATCH_UP_MESSAGES}"),
                };
                let Ok(list) = me.api_get(&q).await else { continue };
                let msgs: Vec<_> = {
                    let mut s = me.state.lock().unwrap();
                    list.as_array()
                        .into_iter()
                        .flatten()
                        .map(|m| {
                            let m = map::to_message(m, &mut s.users, true);
                            s.newest = s.newest.max(map::snowflake(&m.remote_id));
                            m
                        })
                        .collect()
                };
                for m in msgs {
                    if me.sink.emit(Event::Message(m)).await.is_err() {
                        return;
                    }
                }
            }
            let newest = me.state.lock().unwrap().newest;
            if newest > 0 {
                let _ = me.sink.emit(Event::Cursor { cursor: newest.to_string() }).await;
            }
        });
        Ok(())
    }
}

fn profile_event(u: &Value) -> Event {
    let username = u["username"].as_str().unwrap_or_default();
    Event::Profile {
        label: Some(u["global_name"].as_str().filter(|s| !s.is_empty()).unwrap_or(username).to_owned()),
        handle: (!username.is_empty()).then(|| format!("@{username}")),
    }
}

#[async_trait]
impl Connector for DiscordConnector {
    fn channel(&self) -> Channel {
        Channel::Discord
    }

    async fn run(self: Arc<Self>, cursor: Option<String>) -> Result<(), ConnectorError> {
        if let Some(c) = cursor.as_deref().and_then(|c| c.parse().ok()) {
            self.state.lock().unwrap().newest = c;
        }
        if self.endpoints.gateway == gateway::GATEWAY {
            return self.run_phoenix().await;
        }
        self.rest.write().await.refresh_build_number().await;
        let build = self.rest.read().await.build_number();
        let mut session = gateway::Session::default();
        let mut failures = 0u32;
        loop {
            self.sink.emit(Event::Account { state: AccountState::Connecting }).await?;
            let me = self.clone();
            let result = gateway::connect(&self.endpoints.gateway, &self.secret.token, build, &mut session, |t, d| {
                let me = me.clone();
                async move { me.dispatch(&t, &d).await }
            })
            .await;
            match result {
                Ok(()) => failures = 0,
                Err(gateway::GatewayError::Auth) => {
                    let rest_ok = self.rest().await.get("/users/@me").await.is_ok();
                    tracing::warn!(
                        user_id = %self.secret.user_id,
                        build,
                        rest_still_valid = rest_ok,
                        "discord gateway auth rejected (4004)"
                    );
                    return Err(ConnectorError::NeedsSignIn("Discord signed this device out".into()));
                }
                Err(gateway::GatewayError::Sink(e)) => {
                    tracing::warn!(error = %e, "discord dispatch/sink failed");
                    return Err(e);
                }
                Err(gateway::GatewayError::Other(e)) => {
                    tracing::info!(error = %e, resumable = session.id.is_some(), "discord gateway dropped");
                    failures += 1;
                    if failures >= 3 {
                        return Err(ConnectorError::Transient(e));
                    }
                }
            }
            // Resume quickly; a fresh identify only after Discord says the session is gone.
            let pause = 1 + rand::random::<u64>() % 4;
            tokio::time::sleep(std::time::Duration::from_secs(pause)).await;
        }
    }

    async fn send(&self, out: Outgoing) -> Result<SendReceipt, ConnectorError> {
        let mut body = json!({
            "content": out.body,
            "nonce": out.local_id,
            "tts": false,
            "flags": 0,
            "mobile_network_type": "unknown",
        });
        if let Some(r) = out.reply_to {
            body["message_reference"] = json!({ "channel_id": out.thread, "message_id": r });
        }
        let m = if out.attachments.is_empty() {
            self.api_post(&format!("/channels/{}/messages", out.thread), &body).await?
        } else {
            let mut files = Vec::new();
            for a in &out.attachments {
                let bytes = std::fs::read(&a.path)
                    .map_err(|e| ConnectorError::Fatal(format!("Couldn't read attachment {}: {e}", a.name)))?;
                files.push((a.name.clone(), a.mime.clone(), bytes));
            }
            self.rest()
                .await
                .post_multipart(&format!("/channels/{}/messages", out.thread), &body, &files)
                .await?
        };
        let id = m["id"].as_str().map(str::to_owned);
        Ok(SendReceipt { thread: None,
            sent_at: m["timestamp"].as_str().and_then(map::iso_time).unwrap_or_else(shhh_core::now_unix),
            remote_id: id,
        })
    }

    async fn mark_read(&self, thread: &str, up_to: &str) -> Result<(), ConnectorError> {
        self.api_post(&format!("/channels/{thread}/messages/{up_to}/ack"), &json!({ "token": null }))
            .await
            .map(|_| ())
    }

    async fn backfill(&self, thread: &str, before: Option<&str>, limit: u32) -> Result<Backfill, ConnectorError> {
        let limit = limit.clamp(1, 100);
        let mut q = format!("/channels/{thread}/messages?limit={limit}");
        if let Some(b) = before {
            q.push_str(&format!("&before={b}"));
        }
        let list = self.api_get(&q).await?;
        let messages: Vec<_> = {
            let mut s = self.state.lock().unwrap();
            list.as_array().into_iter().flatten().map(|m| map::to_message(m, &mut s.users, true)).collect()
        };
        Ok(Backfill { more: messages.len() as u32 == limit, messages })
    }

    async fn fetch(&self, remote: &str) -> Result<Vec<u8>, ConnectorError> {
        self.rest().await.download(remote).await
    }

    fn retries_sends(&self) -> bool {
        false
    }

    async fn sign_out(&self) -> Result<(), ConnectorError> {
        self.api_post("/auth/logout", &json!({ "provider": null, "voip_provider": null }))
            .await
            .map(|_| ())
    }
}

impl DiscordConnector {
    /// Connects to real Discord using `discord-client-rs` (Phoenix TLS/H2 impersonation,
    /// zstd-stream gateway, shared `ClientSession` between REST and Gateway).
    async fn run_phoenix(self: Arc<Self>) -> Result<(), ConnectorError> {
        use discord_client_gateway::events::Event as GwEvent;
        use discord_client_gateway::gateway::GatewayClient;
        use discord_client_gateway::subscriptions::GuildSelection;
        use discord_client_rest::rest::RestClient;
        use discord_client_structs::structs::client::ClientSession;

        self.sink.emit(Event::Account { state: AccountState::Connecting }).await?;
        let session = ClientSession::new();
        tracing::info!(user_id = %self.secret.user_id, "discord phoenix: connecting REST client");
        let rest_client = RestClient::connect(
            self.secret.token.clone(),
            None,
            None,
            Some(session.clone()),
            None,
        )
        .await
        .map_err(|e| {
            let msg = e.to_string();
            tracing::warn!(error = %msg, "discord phoenix REST connect failed");
            map_phoenix_err(e)
        })?;
        *self.phoenix.write().await = Some(Arc::new(rest_client));

        tracing::info!(user_id = %self.secret.user_id, "discord phoenix: connecting gateway");
        let mut gw = GatewayClient::builder(self.secret.token.clone())
            .client_session(session)
            .subscribe_guilds(GuildSelection::None)
            .connect()
            .await
            .map_err(|e| {
                let msg = e.to_string();
                tracing::warn!(error = %msg, "discord phoenix gateway connect failed");
                map_phoenix_err(e)
            })?;
        tracing::info!(user_id = %self.secret.user_id, "discord phoenix: gateway connected");

        let mut consecutive_errs = 0u32;
        loop {
            match gw.next_event().await {
                Ok(ev) => {
                    consecutive_errs = 0;
                    if let GwEvent::ParseError(pe) = &ev {
                        tracing::debug!(event_type = %pe.event_type, path = %pe.path, error = %pe.error, "discord phoenix parse error");
                        continue;
                    }
                    if let Some((t, d)) = phoenix_event_to_dispatch(ev) {
                        self.dispatch(t, &d).await?;
                    }
                }
                Err(e) => {
                    let msg = e.to_string();
                    tracing::warn!(error = %msg, "discord phoenix gateway error");
                    if msg.contains("Authentication failed") || msg.contains("4004") || msg.contains("Invalid token") {
                        let rest_ok = self.api_get("/users/@me").await.is_ok();
                        tracing::warn!(user_id = %self.secret.user_id, rest_still_valid = rest_ok, "discord phoenix auth rejected");
                        return Err(ConnectorError::NeedsSignIn("Discord signed this device out".into()));
                    }
                    consecutive_errs += 1;
                    if consecutive_errs >= 5 {
                        return Err(ConnectorError::Transient(msg));
                    }
                    tokio::time::sleep(std::time::Duration::from_secs(2)).await;
                }
            }
        }
    }
}

fn map_phoenix_err(e: Box<dyn std::error::Error + Send + Sync>) -> ConnectorError {
    let msg = e.to_string();
    let lower = msg.to_ascii_lowercase();
    if lower.contains("invalid token")
        || lower.contains("401")
        || lower.contains("unauthorized")
        || lower.contains("authentication failed")
        || lower.contains("4004")
    {
        ConnectorError::NeedsSignIn("Discord signed this device out".into())
    } else {
        ConnectorError::Transient(msg)
    }
}

fn phoenix_event_to_dispatch(ev: discord_client_gateway::events::Event) -> Option<(&'static str, Value)> {
    use discord_client_gateway::events::Event as E;
    match ev {
        E::Ready(r) => {
            let read_entries = r
                .read_state
                .map(|rs| serde_json::to_value(rs.entries).unwrap_or(Value::Array(Vec::new())))
                .unwrap_or(Value::Array(Vec::new()));
            let d = json!({
                "user": serde_json::to_value(&r.user).unwrap_or(Value::Null),
                "users": serde_json::to_value(&r.users.unwrap_or_default()).unwrap_or(Value::Array(Vec::new())),
                "private_channels": serde_json::to_value(&r.private_channels).unwrap_or(Value::Array(Vec::new())),
                "read_state": { "entries": read_entries },
            });
            Some(("READY", d))
        }
        E::MessageCreate(m) => {
            let mut v = serde_json::to_value(&m.message).ok()?;
            if let Some(gid) = m.guild_id {
                v["guild_id"] = Value::String(gid.to_string());
            }
            Some(("MESSAGE_CREATE", v))
        }
        E::MessageUpdate(m) => {
            let mut v = serde_json::to_value(&m.message).ok()?;
            if let Some(gid) = m.guild_id {
                v["guild_id"] = Value::String(gid.to_string());
            }
            Some(("MESSAGE_UPDATE", v))
        }
        E::MessageDelete(m) => Some((
            "MESSAGE_DELETE",
            json!({
                "id": m.id.to_string(),
                "channel_id": m.channel_id.to_string(),
                "guild_id": m.guild_id.map(|g| g.to_string()),
            }),
        )),
        E::ChannelCreate(c) => Some(("CHANNEL_CREATE", serde_json::to_value(&c.channel).ok()?)),
        E::ChannelUpdate(c) => Some(("CHANNEL_UPDATE", serde_json::to_value(&c.channel).ok()?)),
        E::ChannelDelete(c) => Some(("CHANNEL_DELETE", serde_json::to_value(&c.channel).ok()?)),
        E::MessageAck(a) => Some((
            "MESSAGE_ACK",
            json!({
                "channel_id": a.channel_id.to_string(),
                "message_id": a.message_id.to_string(),
            }),
        )),
        E::TypingStart(t) => Some((
            "TYPING_START",
            json!({
                "channel_id": t.channel_id.to_string(),
                "user_id": t.user_id.to_string(),
                "guild_id": t.guild_id.map(|g| g.to_string()),
            }),
        )),
        E::UserUpdate(u) => Some(("USER_UPDATE", u.inner)),
        _ => None,
    }
}

#[cfg(test)]
mod tests;
