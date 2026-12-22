//! AI in Shhh, two ways.
//!
//! * **As a channel.** Claude, ChatGPT and Gemini are accounts (`ai:claude`, `ai:openai`,
//!   `ai:gemini`); each conversation is a thread of kind `AiChat`. Sending a message calls the
//!   provider's official API with the conversation so far and the reply arrives as a message
//!   marked `ai`. Conversations live in Shhh's store.
//! * **As a layer** ([`layer`]): draft a reply, summarise a thread, ask your inbox. Each runs only
//!   when the person asks, and says exactly which messages it sent.
//!
//! Sign-in: Claude and ChatGPT take one pasted API key (subscription sign-ins aren't offered to
//! third-party apps). Gemini uses Sign in with Google through the same client as Gmail when
//! this build has one, otherwise one pasted key.

#![forbid(unsafe_code)]

pub mod activity;
pub mod agents;
pub mod antigravity_remote;
pub mod claude_projects;
pub mod gemini_web;
pub mod layer;
pub mod prepare;
pub mod project_thread;
pub mod prompt;
pub mod providers;
pub mod steps;
pub mod web_chats;

use std::sync::Arc;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use shhh_core::connector::{Connector, ConnectorError, ConnectorInit, EventSink, Outgoing, SendReceipt};
use shhh_core::event::{Event, MessageUpsert, ThreadUpsert};
use shhh_core::login::{Login, LoginInput, LoginStep, NewAccount};
use shhh_core::model::{AccountState, MessageStatus, Part, ThreadKind};
use shhh_core::Channel;
use shhh_sync::ConnectorFactory;
use shhh_sync::oauth::{self, PendingAuth, TokenKeeper, TokenSet};

pub use antigravity_remote::{
    AntigravityRemoteConnector, AntigravityRemoteLogin, AntigravityRemoteSecret,
};
pub use claude_projects::{ClaudeProjectsConnector, ClaudeProjectsLogin, ClaudeProjectsSecret};
pub use gemini_web::{GeminiWebConnector, GeminiWebLogin, GeminiWebSecret};
pub use providers::{Auth, Client, Model, Provider, Turn};

/// Google scopes for the Gemini API with OAuth.
pub const GEMINI_SCOPES: &[&str] = &[
    "https://www.googleapis.com/auth/generative-language.retriever",
    "https://www.googleapis.com/auth/cloud-platform",
];

/// The title a new chat has until its first message names it.
pub const NEW_CHAT_TITLE: &str = "New chat";

/// What the keychain holds for an AI account.
#[derive(Clone, Serialize, Deserialize)]
pub struct AiSecret {
    pub provider: Provider,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub api_key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub google: Option<TokenSet>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub claude_projects: Option<ClaudeProjectsSecret>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gemini_web: Option<GeminiWebSecret>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub antigravity_remote: Option<AntigravityRemoteSecret>,
}

impl AiSecret {
    pub fn claude_projects(cp: ClaudeProjectsSecret) -> Self {
        Self {
            provider: Provider::Claude,
            api_key: None,
            google: None,
            claude_projects: Some(cp),
            gemini_web: None,
            antigravity_remote: None,
        }
    }

    pub fn gemini_web(gw: GeminiWebSecret) -> Self {
        Self {
            provider: Provider::Gemini,
            api_key: None,
            google: None,
            claude_projects: None,
            gemini_web: Some(gw),
            antigravity_remote: None,
        }
    }

    pub fn antigravity_remote(ar: AntigravityRemoteSecret) -> Self {
        Self {
            provider: Provider::Gemini,
            api_key: None,
            google: None,
            claude_projects: None,
            gemini_web: None,
            antigravity_remote: Some(ar),
        }
    }

    /// A client for this secret. `None` when it holds nothing usable.
    pub fn client(&self) -> Option<Client> {
        let http = providers::http();
        let auth = match (&self.api_key, &self.google) {
            (Some(k), _) => Auth::ApiKey(k.clone()),
            (None, Some(t)) => Auth::Google(Box::new(TokenKeeper::new(oauth::google(GEMINI_SCOPES)?, http.clone(), t.clone()))),
            (None, None) => return None,
        };
        Some(Client::new(self.provider, auth, http))
    }
}

#[derive(Default)]
pub struct AiFactory;

impl ConnectorFactory for AiFactory {
    fn channel(&self) -> Channel {
        Channel::Ai
    }

    fn build(&self, init: ConnectorInit) -> Result<Arc<dyn Connector>, ConnectorError> {
        // Coding agents on this computer (`ai:claude-code`, `ai:codex`) go by the account id,
        // never by what the keychain holds: they have no key, and a missing or stray entry must
        // not send them down the API-key path ("Add the key again").
        if let Some(agent) = agents::Agent::from_account(&init.account) {
            return Ok(Arc::new(agents::AgentConnector::new(agent, init.sink)?));
        }
        let raw: serde_json::Value = serde_json::from_slice(&init.secret).unwrap_or_default();
        if let Some(agent) = raw["agent"].as_str().and_then(agents::Agent::from_key) {
            return Ok(Arc::new(agents::AgentConnector::new(agent, init.sink)?));
        }
        // Existing chats read from the provider's website (`ai:chatgpt-web`).
        if raw["web"].as_str() == Some(web_chats::CHATGPT_KEY) {
            let session = web_chats::session_cookies(&raw);
            return Ok(Arc::new(web_chats::ChatGptConnector::new(init.sink).with_session(session)));
        }
        let secret: AiSecret = serde_json::from_slice(&init.secret)
            .map_err(|_| ConnectorError::NeedsSignIn("Add the key again".into()))?;
        if let Some(cp) = secret.claude_projects {
            return Ok(Arc::new(ClaudeProjectsConnector::from_init(init, cp)));
        }
        if let Some(gw) = secret.gemini_web {
            return Ok(Arc::new(GeminiWebConnector::from_init(init, gw)));
        }
        if let Some(ar) = secret.antigravity_remote {
            return Ok(Arc::new(AntigravityRemoteConnector::from_init(init, ar)));
        }
        let client = secret
            .client()
            .ok_or_else(|| ConnectorError::NeedsSignIn("Add the key again".into()))?;
        Ok(Arc::new(AiConnector {
            provider: secret.provider,
            model: Box::new(client),
            sink: init.sink,
        }))
    }

    /// Coding agents read files on this computer; they start without a keychain entry.
    fn needs_secret_for(&self, account: &shhh_core::AccountId) -> bool {
        agents::Agent::from_account(account).is_none()
    }

    /// `variant` is the provider key: `claude`, `claude-projects`, `gemini-ultra`, `openai` or
    /// `gemini`; a coding agent on this computer (`claude-code`, `codex`); or `chatgpt-web`.
    fn login(&self, variant: Option<&str>) -> Box<dyn Login> {
        if let Some(a) = variant.and_then(agents::Agent::from_key) {
            return Box::new(agents::AgentLogin(a));
        }
        if variant == Some(web_chats::CHATGPT_KEY) {
            return Box::new(web_chats::ChatGptLogin::new());
        }
        if matches!(
            variant,
            Some("claude-projects" | "claude_projects" | "projects")
        ) {
            return Box::new(ClaudeProjectsLogin::default());
        }
        if matches!(
            variant,
            Some("gemini-ultra" | "gemini_ultra" | "gemini-web" | "ultra")
        ) {
            return Box::new(GeminiWebLogin::default());
        }
        if matches!(
            variant,
            Some("antigravity-remote" | "antigravity_remote" | "agy-remote")
        ) {
            return Box::new(AntigravityRemoteLogin::default());
        }
        Box::new(AiLogin {
            provider: variant.and_then(Provider::from_key).unwrap_or(Provider::Claude),
            phase: AiPhase::Fresh,
        })
    }
}

pub struct AiLogin {
    provider: Provider,
    phase: AiPhase,
}

/// Where an AI sign-in is.
enum AiPhase {
    /// Nothing asked yet. A key handed over now (pasted straight into the composer) is taken.
    Fresh,
    /// Waiting on Sign in with Google in the browser (Gemini only).
    Browser(Box<PendingAuth>),
    /// The key field is showing.
    Asked,
}

impl AiLogin {
    fn done(&self, secret: AiSecret) -> LoginStep {
        let p = self.provider;
        let key = secret.api_key.as_deref().unwrap_or_default();
        let mut h: u64 = 14695981039346656037;
        for b in key.as_bytes() {
            h ^= *b as u64;
            h = h.wrapping_mul(1099511628211);
        }
        let who = if key.is_empty() {
            p.key().to_owned()
        } else {
            format!("{}:{:08x}", p.key(), h as u32)
        };
        let suffix: String = key
            .chars()
            .rev()
            .take(4)
            .collect::<String>()
            .chars()
            .rev()
            .collect();
        let handle = if suffix.is_empty() {
            p.chat_model().to_owned()
        } else {
            format!("{} · …{suffix}", p.chat_model())
        };
        LoginStep::Done(NewAccount {
            channel: Channel::Ai,
            who,
            label: p.name().into(),
            handle,
            secret: serde_json::to_vec(&secret).unwrap_or_default(),
        })
    }

    fn ask(&mut self) -> LoginStep {
        self.phase = AiPhase::Asked;
        let p = self.provider;
        LoginStep::AskSecret {
            label: format!("{} API key", p.name()),
            hint: "Paste your API key. It stays in your keychain.".into(),
            url: Some(p.key_url().into()),
        }
    }
}

#[async_trait]
impl Login for AiLogin {
    async fn next(&mut self, input: Option<LoginInput>) -> LoginStep {
        match input {
            Some(LoginInput::Cancel) => return LoginStep::Failed { reason: "Cancelled".into() },
            Some(LoginInput::Secret(key)) if matches!(self.phase, AiPhase::Fresh | AiPhase::Asked) => {
                let key = key.trim().to_owned();
                if key.len() < 10 || key.contains(char::is_whitespace) {
                    return LoginStep::Failed { reason: "That doesn't look like an API key.".into() };
                }
                let secret = AiSecret {
                    provider: self.provider,
                    api_key: Some(key),
                    google: None,
                    claude_projects: None,
                    gemini_web: None,
                    antigravity_remote: None,
                };
                // One tiny call proves the key before it's saved.
                let client = secret.client().expect("key auth");
                let probe = client
                    .complete("Reply with one word.", &[Turn { user: true, text: "ping".into() }], true)
                    .await;
                return match probe {
                    Ok(_) => self.done(secret),
                    Err(ConnectorError::NeedsSignIn(r)) | Err(ConnectorError::Fatal(r)) => {
                        LoginStep::Failed { reason: r }
                    }
                    // A busy provider shouldn't block saving a good-looking key.
                    Err(_) => self.done(secret),
                };
            }
            _ => {}
        }
        match std::mem::replace(&mut self.phase, AiPhase::Asked) {
            AiPhase::Browser(pending) => {
                return match pending.finish(&providers::http()).await {
                    Ok(tokens) if tokens.refresh_token.is_some() => self.done(AiSecret {
                        provider: Provider::Gemini,
                        api_key: None,
                        google: Some(tokens),
                        claude_projects: None,
                        gemini_web: None,
                        antigravity_remote: None,
                    }),
                    Ok(_) => LoginStep::Failed { reason: "Google didn't return a refresh token.".into() },
                    Err(e) => LoginStep::Failed { reason: e.to_string() },
                };
            }
            AiPhase::Fresh if self.provider == Provider::Gemini => {
                if let Some(client) = oauth::google(GEMINI_SCOPES).filter(|_| providers::google_project().is_some())
                    && let Ok(p) = PendingAuth::start(client).await
                {
                    let url = p.url.clone();
                    oauth::open_in_browser(&url);
                    self.phase = AiPhase::Browser(Box::new(p));
                    return LoginStep::OpenBrowser { url };
                }
            }
            _ => {}
        }
        self.ask()
    }
}

pub struct AiConnector {
    provider: Provider,
    model: Box<dyn Model>,
    sink: EventSink,
}

/// A short title from the first thing someone asked.
pub fn title_from(text: &str) -> String {
    let words: Vec<&str> = text.split_whitespace().take(7).collect();
    let mut t = words.join(" ");
    if text.split_whitespace().count() > 7 {
        t.push('…');
    }
    if t.is_empty() { NEW_CHAT_TITLE.into() } else { t }
}

#[async_trait]
impl Connector for AiConnector {
    fn channel(&self) -> Channel {
        Channel::Ai
    }

    async fn run(self: Arc<Self>, _cursor: Option<String>) -> Result<(), ConnectorError> {
        // Nothing to stream: conversations start here. Being live means the key is saved.
        self.sink.emit(Event::Account { state: AccountState::Live }).await?;
        std::future::pending::<()>().await;
        Ok(())
    }

    fn wants_history(&self) -> bool {
        true
    }

    async fn send(&self, out: Outgoing) -> Result<SendReceipt, ConnectorError> {
        let mut turns: Vec<Turn> = out
            .history
            .iter()
            .map(|h| Turn { user: h.from_me, text: h.text.clone() })
            .collect();
        if !turns.last().is_some_and(|t| t.user && t.text == out.body) {
            turns.push(Turn { user: true, text: out.body.clone() });
        }
        let system = "You are a helpful assistant inside Shhh, a personal messaging app. Answer \
                      plainly and concisely; use Markdown only when it helps.";
        let reply = self.model.complete(system, &turns, false).await?;
        let now = shhh_core::now_unix();
        if out.thread_title.is_empty() || out.thread_title == NEW_CHAT_TITLE {
            self.sink
                .emit(Event::Thread(ThreadUpsert {
                    remote_id: out.thread.clone(),
                    kind: ThreadKind::AiChat,
                    title: Some(title_from(&out.body)),
                    subtitle: Some(self.provider.chat_model().into()),
                    ..Default::default()
                }))
                .await?;
        }
        self.sink
            .emit(Event::Message(MessageUpsert {
                remote_id: format!("{}-reply", out.local_id),
                thread: out.thread.clone(),
                sender: Some(self.provider.key().into()),
                sender_name: self.provider.name().into(),
                from_me: false,
                sent_at: now.max(1),
                parts: vec![Part::text(reply)],
                status: MessageStatus::Sent,
                ai: true,
                ..Default::default()
            }))
            .await?;
        Ok(SendReceipt { thread: None, remote_id: Some(out.local_id), sent_at: now })
    }
}

/// An AI account's client, for the layer's actions.
pub async fn client_for(
    engine: &shhh_sync::EngineHandle,
    provider: Provider,
) -> Result<Client, ConnectorError> {
    let id = shhh_core::AccountId::new(Channel::Ai, provider.key());
    let raw = engine
        .secret(&id)
        .await
        .map_err(ConnectorError::fatal)?
        .ok_or_else(|| ConnectorError::NeedsSignIn(format!("Add {} first", provider.name())))?;
    let secret: AiSecret = serde_json::from_slice(&raw).map_err(ConnectorError::fatal)?;
    secret.client().ok_or_else(|| ConnectorError::NeedsSignIn("Add the key again".into()))
}

#[cfg(test)]
mod tests;
