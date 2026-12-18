//! Gmail for Shhh. One account per address; "Add account" runs the same sign-in again.
//!
//! * **Sign-in**: one Sign in with Google button. Loopback OAuth with PKCE against Shhh's own
//!   Desktop client, scope `https://mail.google.com/`. The refresh token goes to the keychain.
//! * **Sync**: the Gmail API, which has real thread ids and an exact incremental feed
//!   (`history.list` from a saved `historyId`). The first run pulls the last 90 days of threads.
//! * **Push**: an IMAP IDLE connection on the inbox (XOAUTH2, same token) only as a wake-up
//!   signal, so new mail shows within a second or two, with a one-minute poll as a fallback for
//!   changes IDLE doesn't see (sent from another device, read elsewhere).
//! * **Send**: plain-text replies in-thread through `messages.send`, reply-all, with our own
//!   Message-ID so the echo replaces the pending message.
//! * **Plugin**: Gmail is an official Shhh plugin; its manifest is `plugin.json` beside this
//!   crate, and [`plugin::call`] runs the tools it declares.

#![forbid(unsafe_code)]

pub mod doc;
pub mod html;
pub mod mime;
pub mod plugin;

use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use shhh_core::connector::{
    Backfill, Connector, ConnectorError, ConnectorInit, EventSink, Outgoing, SendReceipt,
};
use shhh_core::event::Event;
use shhh_core::login::{Login, LoginInput, LoginStep, NewAccount};
use shhh_core::model::AccountState;
use shhh_core::Channel;
use shhh_sync::ConnectorFactory;
use shhh_sync::oauth::{self, OAuthError, PendingAuth, TokenKeeper, TokenSet};
use tokio::sync::Notify;

use crate::mime::GmailThread;

pub const GMAIL_SCOPE: &str = "https://mail.google.com/";
const API: &str = "https://gmail.googleapis.com/gmail/v1/users/me";
/// How far back the first sync reaches; older mail loads per thread on scroll.
const FIRST_SYNC_QUERY: &str = "newer_than:90d";
const FIRST_SYNC_MAX_THREADS: usize = 500;
const POLL: Duration = Duration::from_secs(60);
/// Marks cursors saved since spam and trash stopped showing. A cursor without it gets one pass
/// over recent spam and trash first, which takes away what older builds showed.
const CURSOR_V2: &str = "v2:";
/// A cursor saved part way through that pass: `v2r<next index>:<history id>`. The pass picks up
/// from there on the next connect instead of starting over.
const CURSOR_RECHECK: &str = "v2r";
/// How long a paused recheck waits before it tries again in the same session.
const RECHECK_RETRY: Duration = Duration::from_secs(10 * 60);
/// How many recent spam and trash threads the one-time pass reads.
const RECHECK_MAX_THREADS: usize = 200;
/// Gmail allows 250 quota units per second per user; stay well under it so a first sync and a
/// recheck running together never trip the per-minute limit.
const UNITS_PER_SEC: f64 = 150.0;
/// How many times one call waits out a rate limit before giving up on it.
const RATE_LIMIT_TRIES: u32 = 6;

/// What the keychain holds for one Gmail account.
#[derive(Clone, Serialize, Deserialize)]
pub struct GmailSecret {
    pub email: String,
    #[serde(default)]
    pub name: String,
    pub tokens: TokenSet,
}

impl GmailSecret {
    pub fn to_bytes(&self) -> Vec<u8> {
        serde_json::to_vec(self).unwrap_or_default()
    }
}

pub fn http_client() -> reqwest::Client {
    reqwest::Client::builder()
        .user_agent(concat!("Shhh/", env!("CARGO_PKG_VERSION")))
        .timeout(Duration::from_secs(60))
        .build()
        .expect("http client")
}

#[derive(Default)]
pub struct GmailFactory;

impl ConnectorFactory for GmailFactory {
    fn channel(&self) -> Channel {
        Channel::Email
    }

    fn build(&self, init: ConnectorInit) -> Result<Arc<dyn Connector>, ConnectorError> {
        let secret: GmailSecret = serde_json::from_slice(&init.secret)
            .map_err(|_| ConnectorError::NeedsSignIn("Sign in to Gmail again".into()))?;
        let client = oauth::google(&[GMAIL_SCOPE])
            .ok_or_else(|| ConnectorError::Fatal(oauth::GOOGLE_NOT_CONFIGURED.into()))?;
        let http = http_client();
        Ok(Arc::new(GmailConnector {
            email: secret.email.clone(),
            name: secret.name.clone(),
            keeper: TokenKeeper::new(client, http.clone(), secret.tokens),
            http,
            sink: init.sink,
            wake: Notify::new(),
            pacer: tokio::sync::Mutex::new(tokio::time::Instant::now()),
        }))
    }

    fn login(&self, _variant: Option<&str>) -> Box<dyn Login> {
        Box::new(GmailLogin::default())
    }
}

/// Sign in with Google: open the browser, wait for it to come back.
#[derive(Default)]
pub struct GmailLogin {
    pending: Option<PendingAuth>,
}

#[async_trait]
impl Login for GmailLogin {
    async fn next(&mut self, input: Option<LoginInput>) -> LoginStep {
        if matches!(input, Some(LoginInput::Cancel)) {
            self.pending = None;
            return LoginStep::Failed { reason: "Cancelled".into() };
        }
        let Some(pending) = self.pending.take() else {
            // No client yet: ask for the person's own, keep it, then carry on.
            if let Some(LoginInput::Secret(text)) = &input {
                match oauth::GoogleClient::parse(text) {
                    Ok(c) => {
                        if let Err(e) = oauth::set_google_client(c) {
                            return LoginStep::Failed { reason: format!("Couldn't keep your Google client: {e}") };
                        }
                    }
                    Err(e) => return LoginStep::Failed { reason: e },
                }
            }
            let Some(client) = oauth::google(&[GMAIL_SCOPE]) else {
                return oauth::ask_for_google_client();
            };
            return match PendingAuth::start(client).await {
                Ok(p) => {
                    let url = p.url.clone();
                    oauth::open_in_browser(&url);
                    self.pending = Some(p);
                    LoginStep::OpenBrowser { url }
                }
                Err(e) => LoginStep::Failed { reason: e.to_string() },
            };
        };
        let http = http_client();
        let tokens = match pending.finish(&http).await {
            Ok(t) => t,
            Err(e) => return LoginStep::Failed { reason: e.to_string() },
        };
        if !tokens.scope.split(' ').any(|s| s == GMAIL_SCOPE) && !tokens.scope.is_empty() {
            return LoginStep::Failed {
                reason: "Gmail access wasn't granted. Sign in again and allow Shhh to read and send mail.".into(),
            };
        }
        let claims = tokens.id_claims().unwrap_or_default();
        let mut email = claims["email"].as_str().unwrap_or_default().to_lowercase();
        if email.is_empty() {
            // No id token: ask Gmail who this is.
            match http
                .get(format!("{API}/profile"))
                .bearer_auth(&tokens.access_token)
                .send()
                .await
                .and_then(|r| r.error_for_status())
            {
                Ok(r) => {
                    let v: Value = r.json().await.unwrap_or_default();
                    email = v["emailAddress"].as_str().unwrap_or_default().to_lowercase();
                }
                Err(e) => return LoginStep::Failed { reason: e.to_string() },
            }
        }
        if tokens.refresh_token.is_none() {
            return LoginStep::Failed {
                reason: "Google didn't return a refresh token. Remove Shhh at myaccount.google.com/permissions and sign in again.".into(),
            };
        }
        let name = claims["name"].as_str().unwrap_or_default().to_owned();
        let secret = GmailSecret {
            email: email.clone(),
            name,
            tokens,
        };
        LoginStep::Done(NewAccount {
            channel: Channel::Email,
            who: email.clone(),
            label: email.clone(),
            handle: email,
            secret: secret.to_bytes(),
        })
    }
}

pub struct GmailConnector {
    email: String,
    name: String,
    keeper: TokenKeeper,
    http: reqwest::Client,
    sink: EventSink,
    wake: Notify,
    /// When the next call may go out: every call books its quota cost here first.
    pacer: tokio::sync::Mutex<tokio::time::Instant>,
}

/// The quota units Gmail charges for a call (developers.google.com/gmail/api/reference/quota).
fn quota_units(method: &reqwest::Method, path: &str) -> f64 {
    if path.ends_with("/send") {
        100.0
    } else if path.starts_with("/history") {
        2.0
    } else if path.starts_with("/profile") {
        1.0
    } else if path.contains("/attachments/")
        || (*method == reqwest::Method::GET && path.starts_with("/messages/"))
    {
        5.0
    } else {
        10.0
    }
}

/// Whether an error answer means "slow down" rather than "no": 429, or a 403 whose reason is a
/// rate or quota limit.
fn is_rate_limited(status: u16, body: &Value) -> bool {
    if status == 429 {
        return true;
    }
    if status != 403 {
        return false;
    }
    let reasons = body["error"]["errors"].as_array().into_iter().flatten().filter_map(|e| e["reason"].as_str());
    let msg = body["error"]["message"].as_str().unwrap_or_default();
    reasons.chain(std::iter::once(body["error"]["status"].as_str().unwrap_or_default())).any(|r| {
        matches!(r, "rateLimitExceeded" | "userRateLimitExceeded" | "quotaExceeded" | "RESOURCE_EXHAUSTED")
    }) || msg.contains("Quota exceeded")
}

/// How long to wait before rate-limited try `n` (0-based): Retry-After when Gmail gives one,
/// else 2, 4, 8, 16, 32 seconds, plus up to a second of jitter.
fn rate_limit_wait(n: u32, retry_after: Option<u64>) -> Duration {
    let base = retry_after.unwrap_or(2u64 << n.min(4)).min(120);
    let jitter = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.subsec_millis() as u64)
        .unwrap_or(0);
    Duration::from_secs(base) + Duration::from_millis(jitter)
}

/// Where a saved cursor leaves the one-time spam and trash pass.
#[derive(Debug, PartialEq)]
enum Resume<'a> {
    /// No cursor: a full sync, after which nothing needs rechecking.
    Fresh,
    /// The pass is done (or never needed): carry on from this history id.
    Done(&'a str),
    /// The pass still has to run, from this index, then carry on from the history id.
    Recheck(usize, &'a str),
}

/// The cursor to save: the history id, marked done or with where the recheck resumes.
fn cursor_for(raw: &str, recheck: Option<usize>) -> String {
    match recheck {
        Some(n) => format!("{CURSOR_RECHECK}{n}:{raw}"),
        None => format!("{CURSOR_V2}{raw}"),
    }
}

fn parse_cursor(c: Option<&str>) -> Resume<'_> {
    let Some(c) = c else { return Resume::Fresh };
    if let Some(raw) = c.strip_prefix(CURSOR_V2) {
        return Resume::Done(raw);
    }
    if let Some(rest) = c.strip_prefix(CURSOR_RECHECK)
        && let Some((n, raw)) = rest.split_once(':')
        && let Ok(n) = n.parse()
    {
        return Resume::Recheck(n, raw);
    }
    Resume::Recheck(0, c)
}

fn map_oauth(e: OAuthError) -> ConnectorError {
    match e {
        OAuthError::InvalidGrant(r) => ConnectorError::NeedsSignIn(format!("Google sign-in expired ({r})")),
        OAuthError::Http(r) => ConnectorError::Transient(r),
        e => ConnectorError::Transient(e.to_string()),
    }
}

impl GmailConnector {
    async fn token(&self) -> Result<String, ConnectorError> {
        let (token, fresh) = self.keeper.access_token().await.map_err(map_oauth)?;
        if let Some(tokens) = fresh {
            let secret = GmailSecret {
                email: self.email.clone(),
                name: self.name.clone(),
                tokens,
            };
            self.sink.emit(Event::Secret { secret: secret.to_bytes() }).await?;
        }
        Ok(token)
    }

    /// Waits until this call's quota cost fits under [`UNITS_PER_SEC`].
    async fn pace(&self, units: f64) {
        let at = {
            let mut next = self.pacer.lock().await;
            let now = tokio::time::Instant::now();
            let at = (*next).max(now);
            *next = at + Duration::from_secs_f64(units / UNITS_PER_SEC);
            at
        };
        tokio::time::sleep_until(at).await;
    }

    /// Pushes every later call back by `wait`, so concurrent callers back off together.
    async fn hold_off(&self, wait: Duration) {
        let mut next = self.pacer.lock().await;
        *next = (*next).max(tokio::time::Instant::now() + wait);
    }

    /// One API call, paced to Gmail's quota. Retries once with a fresh token after a 401, and
    /// waits out rate limits (429, or a 403 for quota) with backoff before giving up.
    async fn call(
        &self,
        method: reqwest::Method,
        path: &str,
        query: &[(&str, String)],
        body: Option<Value>,
    ) -> Result<Value, ConnectorError> {
        let units = quota_units(&method, path);
        let mut refreshed = false;
        let mut limited = 0;
        loop {
            self.pace(units).await;
            let token = self.token().await?;
            let mut req = self
                .http
                .request(method.clone(), format!("{API}{path}"))
                .bearer_auth(token)
                .query(query);
            if let Some(b) = &body {
                req = req.json(b);
            }
            let resp = req.send().await.map_err(ConnectorError::transient)?;
            let status = resp.status();
            if status == reqwest::StatusCode::UNAUTHORIZED && !refreshed {
                refreshed = true;
                self.keeper.invalidate().await;
                continue;
            }
            let retry_after = resp
                .headers()
                .get(reqwest::header::RETRY_AFTER)
                .and_then(|v| v.to_str().ok())
                .and_then(|v| v.trim().parse::<u64>().ok());
            let text = resp.text().await.map_err(ConnectorError::transient)?;
            if status.is_success() {
                return Ok(serde_json::from_str(&text).unwrap_or(Value::Null));
            }
            let parsed = serde_json::from_str::<Value>(&text).unwrap_or(Value::Null);
            if is_rate_limited(status.as_u16(), &parsed) {
                if limited + 1 >= RATE_LIMIT_TRIES {
                    tracing::warn!(account = %self.email, path, "Gmail rate limit held; giving up on this call");
                    return Err(ConnectorError::Transient(
                        "Gmail asked Shhh to slow down. It will pick up again in a minute.".into(),
                    ));
                }
                let wait = rate_limit_wait(limited, retry_after);
                limited += 1;
                tracing::info!(account = %self.email, path, wait = ?wait, "Gmail rate limit; waiting");
                self.hold_off(wait).await;
                continue;
            }
            let msg = parsed["error"]["message"]
                .as_str()
                .map(str::to_owned)
                .unwrap_or_else(|| status.to_string());
            return Err(match status.as_u16() {
                401 => ConnectorError::NeedsSignIn(format!("Gmail refused the sign-in: {msg}")),
                403 if msg.contains("insufficient") => {
                    ConnectorError::NeedsSignIn("Gmail access wasn't granted".into())
                }
                404 => ConnectorError::Fatal(format!("not found: {msg}")),
                429 | 500..=599 => ConnectorError::Transient(msg),
                _ => ConnectorError::Fatal(msg),
            });
        }
    }

    async fn get(&self, path: &str, query: &[(&str, String)]) -> Result<Value, ConnectorError> {
        self.call(reqwest::Method::GET, path, query, None).await
    }

    async fn thread(&self, id: &str, format: &str) -> Result<GmailThread, ConnectorError> {
        let v = self.get(&format!("/threads/{id}"), &[("format", format.into())]).await?;
        serde_json::from_value(v).map_err(ConnectorError::fatal)
    }

    /// Emits a whole thread: its row, then every message (upserts make repeats harmless).
    /// Mail Gmail filed as spam or put in the trash never shows: those messages are dropped (or
    /// taken away if they were shown before), and a thread with nothing else left is gone.
    async fn emit_thread(&self, t: &GmailThread) -> Result<(), ConnectorError> {
        let (hidden, shown): (Vec<_>, Vec<_>) = t.messages.iter().cloned().partition(|m| m.is_spam_or_trash());
        if shown.is_empty() {
            return self.sink.emit(Event::ThreadGone { thread: t.id.clone() }).await;
        }
        for m in &hidden {
            self.sink.emit(Event::MessageGone { thread: t.id.clone(), message: m.id.clone() }).await?;
        }
        for m in &shown {
            self.sink.emit(Event::Message(mime::to_message(m, &self.email))).await?;
        }
        let t = if hidden.is_empty() { t.clone() } else { GmailThread { messages: shown, ..t.clone() } };
        // After the messages, so the network's unread count wins over local counting.
        self.sink.emit(Event::Thread(mime::to_thread(&t, &self.email))).await
    }

    async fn sync_thread(&self, id: &str) -> Result<(), ConnectorError> {
        match self.thread(id, "full").await {
            Ok(t) => self.emit_thread(&t).await,
            Err(ConnectorError::Fatal(e)) if e.starts_with("not found") => {
                self.sink.emit(Event::ThreadGone { thread: id.to_owned() }).await
            }
            Err(e) => Err(e),
        }
    }

    /// Reads recent threads holding spam or trash again, once, so ones an older build stored
    /// lose those messages (or go, when nothing else is left in them). Labels only, paced by
    /// [`Self::call`], starting at `from`. Saves its place in the cursor as it goes (see
    /// [`cursor_for`]) and stops early, without failing the sync, when Gmail keeps refusing.
    /// Returns where it stopped, or `None` once every thread is done.
    async fn recheck_spam_and_trash(&self, from: usize, raw: &str) -> Result<Option<usize>, ConnectorError> {
        let q = vec![
            ("q", format!("(in:spam OR in:trash) {FIRST_SYNC_QUERY}")),
            ("includeSpamTrash", "true".to_owned()),
            ("maxResults", RECHECK_MAX_THREADS.to_string()),
        ];
        let v = match self.get("/threads", &q).await {
            Ok(v) => v,
            Err(ConnectorError::Transient(e)) => {
                tracing::info!(error = %e, "Gmail is busy; the spam and trash recheck will try later");
                return Ok(Some(from));
            }
            Err(e) => return Err(e),
        };
        let ids: Vec<String> = v["threads"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|t| t["id"].as_str().map(str::to_owned))
            .collect();
        tracing::info!(account = %self.email, threads = ids.len(), from, "rechecking spam and trash once");
        for (i, id) in ids.iter().enumerate().skip(from) {
            let t = match self.thread(id, "minimal").await {
                Ok(t) => t,
                Err(ConnectorError::Transient(e)) => {
                    tracing::info!(error = %e, at = i, "Gmail is busy; pausing the spam and trash recheck");
                    self.sink.emit(Event::Cursor { cursor: cursor_for(raw, Some(i)) }).await?;
                    return Ok(Some(i));
                }
                Err(ConnectorError::Fatal(_)) => continue,
                Err(e) => return Err(e),
            };
            let hidden: Vec<_> = t.messages.iter().filter(|m| m.is_spam_or_trash()).collect();
            if !hidden.is_empty() && hidden.len() == t.messages.len() {
                self.sink.emit(Event::ThreadGone { thread: t.id.clone() }).await?;
            } else {
                for m in hidden {
                    self.sink.emit(Event::MessageGone { thread: t.id.clone(), message: m.id.clone() }).await?;
                }
            }
            if (i + 1) % 20 == 0 {
                self.sink.emit(Event::Cursor { cursor: cursor_for(raw, Some(i + 1)) }).await?;
            }
        }
        self.sink.emit(Event::Cursor { cursor: cursor_for(raw, None) }).await?;
        Ok(None)
    }

    /// The first run (or a cursor Gmail no longer knows): recent threads, newest first.
    async fn full_sync(&self) -> Result<String, ConnectorError> {
        let profile = self.get("/profile", &[]).await?;
        let history_id = profile["historyId"].as_str().unwrap_or_default().to_owned();
        let mut ids = Vec::new();
        let mut page: Option<String> = None;
        while ids.len() < FIRST_SYNC_MAX_THREADS {
            let mut q = vec![("q", FIRST_SYNC_QUERY.to_owned()), ("maxResults", "100".to_owned())];
            if let Some(p) = &page {
                q.push(("pageToken", p.clone()));
            }
            let v = self.get("/threads", &q).await?;
            for t in v["threads"].as_array().into_iter().flatten() {
                if let Some(id) = t["id"].as_str() {
                    ids.push(id.to_owned());
                }
            }
            page = v["nextPageToken"].as_str().map(str::to_owned);
            if page.is_none() {
                break;
            }
        }
        ids.truncate(FIRST_SYNC_MAX_THREADS);
        use futures::StreamExt;
        let mut fetches = futures::stream::iter(ids.into_iter().map(|id| async move {
            self.thread(&id, "full").await
        }))
        .buffered(4);
        while let Some(t) = fetches.next().await {
            match t {
                Ok(t) => self.emit_thread(&t).await?,
                Err(ConnectorError::Fatal(e)) => tracing::warn!(error = %e, "skipping a thread"),
                Err(e) => return Err(e),
            }
        }
        Ok(history_id)
    }

    /// Applies everything since `start`. Returns the new history id, or `None` when Gmail no
    /// longer has that point (a full sync is needed).
    async fn incremental(&self, start: &str) -> Result<Option<String>, ConnectorError> {
        let mut changed: Vec<String> = Vec::new();
        let mut page: Option<String> = None;
        let mut latest = start.to_owned();
        loop {
            let mut q = vec![("startHistoryId", start.to_owned()), ("maxResults", "500".to_owned())];
            if let Some(p) = &page {
                q.push(("pageToken", p.clone()));
            }
            let v = match self.get("/history", &q).await {
                Ok(v) => v,
                Err(ConnectorError::Fatal(e)) if e.starts_with("not found") => return Ok(None),
                Err(e) => return Err(e),
            };
            for h in v["history"].as_array().into_iter().flatten() {
                for key in ["messagesAdded", "messagesDeleted", "labelsAdded", "labelsRemoved"] {
                    for item in h[key].as_array().into_iter().flatten() {
                        if let Some(t) = item["message"]["threadId"].as_str()
                            && !changed.iter().any(|c| c == t)
                        {
                            changed.push(t.to_owned());
                        }
                        if key == "messagesDeleted"
                            && let (Some(t), Some(m)) =
                                (item["message"]["threadId"].as_str(), item["message"]["id"].as_str())
                            {
                                self.sink
                                    .emit(Event::MessageGone { thread: t.into(), message: m.into() })
                                    .await?;
                            }
                    }
                }
            }
            if let Some(h) = v["historyId"].as_str() {
                latest = h.to_owned();
            }
            page = v["nextPageToken"].as_str().map(str::to_owned);
            if page.is_none() {
                break;
            }
        }
        for t in changed {
            self.sync_thread(&t).await?;
        }
        Ok(Some(latest))
    }

    /// Keeps an IMAP IDLE session on the inbox and pokes `wake` when anything happens there.
    async fn idle_loop(self: Arc<Self>) {
        loop {
            match self.idle_once().await {
                Ok(()) => {}
                Err(e) => {
                    tracing::debug!(error = %e, "imap idle dropped");
                    tokio::time::sleep(Duration::from_secs(30)).await;
                }
            }
        }
    }

    async fn idle_once(&self) -> Result<(), String> {
        use std::sync::Arc as StdArc;
        let token = self.token().await.map_err(|e| e.to_string())?;
        let mut roots = tokio_rustls::rustls::RootCertStore::empty();
        roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
        #[allow(deprecated)] // ring's provider lacks post-quantum key exchange; fine for IMAP.
        let provider = tokio_rustls::rustls::crypto::ring::default_provider();
        let config = tokio_rustls::rustls::ClientConfig::builder_with_provider(StdArc::new(provider))
        .with_safe_default_protocol_versions()
        .map_err(|e| e.to_string())?
        .with_root_certificates(roots)
        .with_no_client_auth();
        let tcp = tokio::net::TcpStream::connect(("imap.gmail.com", 993))
            .await
            .map_err(|e| e.to_string())?;
        let name = tokio_rustls::rustls::pki_types::ServerName::try_from("imap.gmail.com")
            .map_err(|e| e.to_string())?;
        let tls = tokio_rustls::TlsConnector::from(StdArc::new(config))
            .connect(name, tcp)
            .await
            .map_err(|e| e.to_string())?;
        let mut client = async_imap::Client::new(tls);
        client.read_response().await.map_err(|e| e.to_string())?;
        struct XOAuth2(String);
        impl async_imap::Authenticator for XOAuth2 {
            type Response = String;
            fn process(&mut self, _challenge: &[u8]) -> String {
                std::mem::take(&mut self.0)
            }
        }
        let auth = XOAuth2(format!("user={}\x01auth=Bearer {token}\x01\x01", self.email));
        let mut session = client
            .authenticate("XOAUTH2", auth)
            .await
            .map_err(|(e, _)| e.to_string())?;
        session.select("INBOX").await.map_err(|e| e.to_string())?;
        // Gmail drops idle sessions after about 29 minutes; renew well before, and the access
        // token's hour is up anyway.
        let mut idle = session.idle();
        idle.init().await.map_err(|e| e.to_string())?;
        let started = tokio::time::Instant::now();
        loop {
            let (wait, _stop) = idle.wait_with_timeout(Duration::from_secs(20 * 60));
            match wait.await.map_err(|e| e.to_string())? {
                async_imap::extensions::idle::IdleResponse::NewData(_) => {
                    // Gmail sends several lines per change; give it a moment, then sync once.
                    tokio::time::sleep(Duration::from_millis(500)).await;
                    self.wake.notify_one();
                }
                _ => break,
            }
            if started.elapsed() > Duration::from_secs(20 * 60) {
                break;
            }
        }
        let mut session = idle.done().await.map_err(|e| e.to_string())?;
        let _ = session.logout().await;
        Ok(())
    }
}

#[async_trait]
impl Connector for GmailConnector {
    fn channel(&self) -> Channel {
        Channel::Email
    }

    async fn run(self: Arc<Self>, cursor: Option<String>) -> Result<(), ConnectorError> {
        // Prove the sign-in works before saying we're live.
        let profile = self.get("/profile", &[]).await?;
        let email = profile["emailAddress"].as_str().unwrap_or(&self.email).to_lowercase();
        self.sink
            .emit(Event::Profile { label: None, handle: Some(email) })
            .await?;
        self.sink.emit(Event::Account { state: AccountState::Live }).await?;

        let idle = tokio::spawn(self.clone().idle_loop());
        struct AbortOnDrop(tokio::task::JoinHandle<()>);
        impl Drop for AbortOnDrop {
            fn drop(&mut self) {
                self.0.abort();
            }
        }
        let _idle = AbortOnDrop(idle);

        // The one-time spam and trash pass: where it still has to start, and when it last tried.
        let mut recheck: Option<usize> = None;
        let mut cursor = match parse_cursor(cursor.as_deref()) {
            Resume::Done(raw) => raw.to_owned(),
            Resume::Recheck(from, raw) => {
                recheck = self.recheck_spam_and_trash(from, raw).await?;
                raw.to_owned()
            }
            Resume::Fresh => {
                let c = self.full_sync().await?;
                self.sink.emit(Event::Cursor { cursor: cursor_for(&c, None) }).await?;
                c
            }
        };
        let mut last_recheck = tokio::time::Instant::now();
        loop {
            match self.incremental(&cursor).await? {
                Some(next) => {
                    if next != cursor {
                        cursor = next;
                        self.sink.emit(Event::Cursor { cursor: cursor_for(&cursor, recheck) }).await?;
                    }
                }
                None => {
                    tracing::info!(account = %self.email, "history expired; full resync");
                    cursor = self.full_sync().await?;
                    // A full sync reads only what should show, so nothing is left to recheck.
                    recheck = None;
                    self.sink.emit(Event::Cursor { cursor: cursor_for(&cursor, None) }).await?;
                }
            }
            if let Some(from) = recheck
                && last_recheck.elapsed() >= RECHECK_RETRY
            {
                last_recheck = tokio::time::Instant::now();
                recheck = self.recheck_spam_and_trash(from, &cursor).await?;
            }
            let _ = tokio::time::timeout(POLL, self.wake.notified()).await;
        }
    }

    async fn send(&self, out: Outgoing) -> Result<SendReceipt, ConnectorError> {
        // A first email to someone: there is no Gmail thread yet, and the send makes one.
        let new = shhh_core::is_new_thread(&out.thread);
        let thread = if new { None } else { self.thread(&out.thread, "metadata").await.ok() };
        let last = thread.as_ref().and_then(|t| {
            t.messages.iter().rev().find(|m| !m.label_ids.iter().any(|l| l == "DRAFT"))
        });
        let fallback: Vec<String> = out.recipients.iter().filter(|r| r.contains('@')).cloned().collect();
        if last.is_none() && fallback.is_empty() {
            return Err(ConnectorError::Fatal("No one to send this to".into()));
        }
        let mut files = Vec::new();
        for a in &out.attachments {
            let bytes = std::fs::read(&a.path)
                .map_err(|e| ConnectorError::Fatal(format!("Couldn't read attachment {}: {e}", a.name)))?;
            files.push((a.name.clone(), a.mime.clone(), bytes));
        }
        let raw = mime::build_reply_with_attachments(
            &self.email,
            &self.name,
            last,
            &fallback,
            if new { "" } else { &out.thread_title },
            &out.body,
            &out.local_id,
            &files,
        );
        let mut body = serde_json::json!({ "raw": raw });
        if thread.is_some() {
            body["threadId"] = Value::String(out.thread.clone());
        }
        let v = self
            .call(reqwest::Method::POST, "/messages/send", &[], Some(body))
            .await?;
        self.wake.notify_one();
        Ok(SendReceipt {
            thread: if new { v["threadId"].as_str().map(str::to_owned) } else { None },
            remote_id: v["id"].as_str().map(str::to_owned),
            sent_at: shhh_core::now_unix(),
        })
    }

    async fn mark_read(&self, thread: &str, _up_to: &str) -> Result<(), ConnectorError> {
        self.call(
            reqwest::Method::POST,
            &format!("/threads/{thread}/modify"),
            &[],
            Some(serde_json::json!({ "removeLabelIds": ["UNREAD"] })),
        )
        .await?;
        Ok(())
    }

    async fn backfill(
        &self,
        thread: &str,
        _before: Option<&str>,
        _limit: u32,
    ) -> Result<Backfill, ConnectorError> {
        // Gmail threads are small enough to load whole.
        let t = self.thread(thread, "full").await?;
        Ok(Backfill {
            messages: t.messages.iter().map(|m| mime::to_message(m, &self.email)).collect(),
            more: false,
        })
    }

    async fn fetch(&self, remote: &str) -> Result<Vec<u8>, ConnectorError> {
        fetch_attachment(self, remote).await
    }
}

/// Fetches one attachment's bytes (for lazy download when a message is opened).
pub async fn fetch_attachment(
    connector: &GmailConnector,
    remote: &str,
) -> Result<Vec<u8>, ConnectorError> {
    use base64::Engine as _;
    let mut it = remote.strip_prefix("gmail:").unwrap_or(remote).splitn(2, ':');
    let (msg, att) = (it.next().unwrap_or_default(), it.next().unwrap_or_default());
    let v = connector
        .get(&format!("/messages/{msg}/attachments/{att}"), &[])
        .await?;
    let data = v["data"].as_str().unwrap_or_default();
    base64::engine::general_purpose::URL_SAFE
        .decode(data)
        .or_else(|_| base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(data.trim_end_matches('=')))
        .map_err(ConnectorError::fatal)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn login_asks_for_a_client_when_there_is_none() {
        if oauth::google(&[]).is_some() {
            return;
        }
        let step = GmailLogin::default().next(None).await;
        assert!(matches!(step, LoginStep::AskSecret { .. }));
    }

    #[test]
    fn cursors_remember_the_recheck() {
        assert_eq!(parse_cursor(None), Resume::Fresh);
        assert_eq!(parse_cursor(Some("123")), Resume::Recheck(0, "123"));
        assert_eq!(parse_cursor(Some("v2:123")), Resume::Done("123"));
        assert_eq!(parse_cursor(Some(&cursor_for("123", Some(40)))), Resume::Recheck(40, "123"));
        assert_eq!(parse_cursor(Some(&cursor_for("123", None))), Resume::Done("123"));
        // A malformed resume marker starts the pass over rather than skipping it.
        assert_eq!(parse_cursor(Some("v2rx:123")), Resume::Recheck(0, "v2rx:123"));
    }

    #[test]
    fn quota_errors_are_rate_limits() {
        let quota = serde_json::json!({"error": {"code": 403, "message": "Quota exceeded for quota metric 'Queries' and limit 'Queries per minute per user'", "status": "PERMISSION_DENIED"}});
        assert!(is_rate_limited(403, &quota));
        let user = serde_json::json!({"error": {"errors": [{"reason": "userRateLimitExceeded"}]}});
        assert!(is_rate_limited(403, &user));
        assert!(is_rate_limited(429, &Value::Null));
        let denied = serde_json::json!({"error": {"message": "Request had insufficient authentication scopes."}});
        assert!(!is_rate_limited(403, &denied));
        assert!(rate_limit_wait(0, None) >= Duration::from_secs(2));
        assert!(rate_limit_wait(9, None) < Duration::from_secs(34));
        assert!(rate_limit_wait(0, Some(7)) >= Duration::from_secs(7));
    }

    #[test]
    fn secret_round_trips_without_leaking_in_debug() {
        let s = GmailSecret {
            email: "a@b.c".into(),
            name: "A".into(),
            tokens: TokenSet {
                access_token: "ya29.secret".into(),
                refresh_token: Some("1//refresh".into()),
                expires_at: 1,
                id_token: None,
                scope: GMAIL_SCOPE.into(),
            },
        };
        let back: GmailSecret = serde_json::from_slice(&s.to_bytes()).unwrap();
        assert_eq!(back.tokens.refresh_token.as_deref(), Some("1//refresh"));
        assert!(!format!("{:?}", back.tokens).contains("ya29"));
    }
}
