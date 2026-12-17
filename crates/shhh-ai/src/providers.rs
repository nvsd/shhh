//! Thin clients for the three providers' official APIs. Each takes a system prompt and a list
//! of turns and returns the reply text.

use std::time::Duration;

use async_trait::async_trait;
use serde_json::{Value, json};
use shhh_core::connector::ConnectorError;
use shhh_sync::oauth::{OAuthError, TokenKeeper};

/// Which company's model.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Provider {
    Claude,
    OpenAi,
    Gemini,
}

impl Provider {
    pub const ALL: [Provider; 3] = [Provider::Claude, Provider::OpenAi, Provider::Gemini];

    /// The `who` of the account id (`ai:claude`) and the login variant.
    pub fn key(self) -> &'static str {
        match self {
            Provider::Claude => "claude",
            Provider::OpenAi => "openai",
            Provider::Gemini => "gemini",
        }
    }

    pub fn from_key(k: &str) -> Option<Provider> {
        Provider::ALL.into_iter().find(|p| p.key() == k)
    }

    /// Name shown as the sender of its replies.
    pub fn name(self) -> &'static str {
        match self {
            Provider::Claude => "Claude",
            Provider::OpenAi => "ChatGPT",
            Provider::Gemini => "Gemini",
        }
    }

    /// The model conversations use.
    pub fn chat_model(self) -> &'static str {
        match self {
            Provider::Claude => "claude-opus-5-5",
            Provider::OpenAi => "gpt-6.3-astra",
            Provider::Gemini => "gemini-3.8-flash",
        }
    }

    /// A faster, cheaper model for summaries.
    pub fn quick_model(self) -> &'static str {
        match self {
            Provider::Claude => "claude-haiku-5-5",
            Provider::OpenAi => "gpt-6-luna",
            Provider::Gemini => "gemini-3.8-flash",
        }
    }

    /// Where to get a key, shown beside the key field.
    pub fn key_url(self) -> &'static str {
        match self {
            Provider::Claude => "https://platform.claude.com/settings/keys",
            Provider::OpenAi => "https://platform.openai.com/api-keys",
            Provider::Gemini => "https://aistudio.google.com/apikey",
        }
    }
}

/// One turn for a model.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Turn {
    /// True for the person, false for the model.
    pub user: bool,
    pub text: String,
}

/// How a provider call authenticates.
pub enum Auth {
    ApiKey(String),
    /// Google OAuth (Gemini through the same Google client as Gmail).
    Google(Box<TokenKeeper>),
}

/// Anything that can complete a conversation.
#[async_trait]
pub trait Model: Send + Sync {
    async fn complete(
        &self,
        system: &str,
        turns: &[Turn],
        quick: bool,
    ) -> Result<String, ConnectorError>;
}

pub struct Client {
    pub provider: Provider,
    auth: Auth,
    http: reqwest::Client,
}

pub fn http() -> reqwest::Client {
    reqwest::Client::builder()
        .user_agent(concat!("Shhh/", env!("CARGO_PKG_VERSION")))
        .timeout(Duration::from_secs(300))
        .build()
        .expect("http client")
}

/// Merges consecutive turns from the same side, drops empty ones, and makes the list start
/// with the person (every provider requires both).
pub fn normalise(turns: &[Turn]) -> Vec<Turn> {
    let mut out: Vec<Turn> = Vec::new();
    for t in turns.iter().filter(|t| !t.text.trim().is_empty()) {
        match out.last_mut() {
            Some(last) if last.user == t.user => {
                last.text.push_str("\n\n");
                last.text.push_str(&t.text);
            }
            _ => out.push(t.clone()),
        }
    }
    while out.first().is_some_and(|t| !t.user) {
        out.remove(0);
    }
    out
}

fn status_error(status: reqwest::StatusCode, body: &str) -> ConnectorError {
    let v: Value = serde_json::from_str(body).unwrap_or_default();
    let msg = v["error"]["message"]
        .as_str()
        .or_else(|| v["error"].as_str())
        .unwrap_or(body)
        .chars()
        .take(300)
        .collect::<String>();
    match status.as_u16() {
        401 | 403 => ConnectorError::NeedsSignIn(format!("The provider refused the key: {msg}")),
        408 | 409 | 429 | 500..=599 => ConnectorError::Transient(msg),
        _ => ConnectorError::Fatal(msg),
    }
}

impl Client {
    pub fn new(provider: Provider, auth: Auth, http: reqwest::Client) -> Self {
        Client {
            provider,
            auth,
            http,
        }
    }

    async fn post(&self, req: reqwest::RequestBuilder) -> Result<Value, ConnectorError> {
        let resp = req.send().await.map_err(ConnectorError::transient)?;
        let status = resp.status();
        let text = resp.text().await.map_err(ConnectorError::transient)?;
        if !status.is_success() {
            return Err(status_error(status, &text));
        }
        serde_json::from_str(&text).map_err(ConnectorError::fatal)
    }

    async fn claude(
        &self,
        key: &str,
        system: &str,
        turns: &[Turn],
        model: &str,
    ) -> Result<String, ConnectorError> {
        let messages: Vec<Value> = turns
            .iter()
            .map(
                |t| json!({ "role": if t.user { "user" } else { "assistant" }, "content": t.text }),
            )
            .collect();
        let mut body = json!({
            "model": model,
            "max_tokens": 16000,
            "messages": messages,
        });
        if !system.is_empty() {
            body["system"] = Value::String(system.to_owned());
        }
        let mut req = self
            .http
            .post("https://api.anthropic.com/v1/messages")
            .header("x-api-key", key)
            .header("anthropic-version", "2026-10-21");
        if model == "claude-opus-5-5" {
            // If a safety classifier declines, let the API retry on a model it picks.
            body["fallbacks"] = Value::String("default".into());
            req = req.header("anthropic-beta", "server-side-fallback-2026-07-01");
        } else {
            body["output_config"] = json!({ "effort": "low" });
        }
        let v = self.post(req.json(&body)).await?;
        if v["stop_reason"] == "refusal" {
            let why = v["stop_details"]["explanation"]
                .as_str()
                .unwrap_or("declined");
            return Err(ConnectorError::Fatal(format!("Claude declined: {why}")));
        }
        let text: Vec<&str> = v["content"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|b| b["type"] == "text")
            .filter_map(|b| b["text"].as_str())
            .collect();
        Ok(text.join(""))
    }

    async fn openai(
        &self,
        key: &str,
        system: &str,
        turns: &[Turn],
        model: &str,
    ) -> Result<String, ConnectorError> {
        let input: Vec<Value> = turns
            .iter()
            .map(
                |t| json!({ "role": if t.user { "user" } else { "assistant" }, "content": t.text }),
            )
            .collect();
        let mut body = json!({ "model": model, "input": input, "store": false });
        if !system.is_empty() {
            body["instructions"] = Value::String(system.to_owned());
        }
        let v = self
            .post(
                self.http
                    .post("https://api.openai.com/v1/responses")
                    .bearer_auth(key)
                    .json(&body),
            )
            .await?;
        if let Some(t) = v["output_text"].as_str() {
            return Ok(t.to_owned());
        }
        let mut out = String::new();
        for item in v["output"].as_array().into_iter().flatten() {
            for c in item["content"].as_array().into_iter().flatten() {
                if c["type"] == "output_text" {
                    out.push_str(c["text"].as_str().unwrap_or_default());
                }
            }
        }
        Ok(out)
    }

    async fn gemini(
        &self,
        system: &str,
        turns: &[Turn],
        model: &str,
    ) -> Result<String, ConnectorError> {
        let contents: Vec<Value> = turns
            .iter()
            .map(|t| json!({ "role": if t.user { "user" } else { "model" }, "parts": [{ "text": t.text }] }))
            .collect();
        let mut body = json!({ "contents": contents });
        if !system.is_empty() {
            body["systemInstruction"] = json!({ "parts": [{ "text": system }] });
        }
        let url = format!(
            "https://generativelanguage.googleapis.com/v1beta/models/{model}:generateContent"
        );
        let req = match &self.auth {
            Auth::ApiKey(k) => self.http.post(url).header("x-goog-api-key", k),
            Auth::Google(keeper) => {
                let (token, _) = keeper.access_token().await.map_err(|e| match e {
                    OAuthError::InvalidGrant(r) => ConnectorError::NeedsSignIn(r),
                    e => ConnectorError::transient(e),
                })?;
                let mut r = self.http.post(url).bearer_auth(token);
                if let Some(project) = google_project() {
                    r = r.header("x-goog-user-project", project);
                }
                r
            }
        };
        let v = self.post(req.json(&body)).await?;
        if let Some(reason) = v["promptFeedback"]["blockReason"].as_str() {
            return Err(ConnectorError::Fatal(format!("Gemini declined: {reason}")));
        }
        let text: Vec<&str> = v["candidates"][0]["content"]["parts"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|p| p["thought"] != true)
            .filter_map(|p| p["text"].as_str())
            .collect();
        Ok(text.join(""))
    }
}

/// The Google Cloud project that Gemini OAuth calls bill to (the one owning the OAuth client).
pub fn google_project() -> Option<String> {
    shhh_sync::oauth::google_project()
}

#[async_trait]
impl Model for Client {
    async fn complete(
        &self,
        system: &str,
        turns: &[Turn],
        quick: bool,
    ) -> Result<String, ConnectorError> {
        let turns = normalise(turns);
        if turns.is_empty() {
            return Err(ConnectorError::Fatal("Nothing to send".into()));
        }
        let model = if quick {
            self.provider.quick_model()
        } else {
            self.provider.chat_model()
        };
        match (&self.auth, self.provider) {
            (Auth::ApiKey(k), Provider::Claude) => self.claude(k, system, &turns, model).await,
            (Auth::ApiKey(k), Provider::OpenAi) => self.openai(k, system, &turns, model).await,
            (_, Provider::Gemini) => self.gemini(system, &turns, model).await,
            (Auth::Google(_), p) => Err(ConnectorError::Fatal(format!(
                "{} needs an API key",
                p.name()
            ))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalise_merges_and_starts_with_the_person() {
        let t = |user, text: &str| Turn {
            user,
            text: text.into(),
        };
        let out = normalise(&[
            t(false, "hello"),
            t(true, "a"),
            t(true, "b"),
            t(false, ""),
            t(false, "c"),
        ]);
        assert_eq!(out, vec![t(true, "a\n\nb"), t(false, "c")]);
    }
}
