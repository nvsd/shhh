//! What a voice conversation needs from the backend: a Gemini credential from the keychain, the
//! Live model to talk to, and the app's own tools for the model to call.
//!
//! The credential is read fresh for every conversation, so a Google sign-in's short-lived
//! access token is always new. It never leaves memory: not the database, the log or config.

use std::sync::Arc;

use serde_json::{Value, json};
use shhh_ai::{AiSecret, GEMINI_SCOPES, Provider};
use shhh_core::Channel;
use shhh_sync::EngineHandle;
use shhh_sync::oauth::{self, TokenKeeper};
use shhh_voice::{GEMINI_DEFAULT_MODEL, GeminiCredential};

use crate::ops::Ops;

/// Overrides the Live model Shhh picks from Gemini's model list.
const MODEL_ENV: &str = "SHHH_GEMINI_LIVE_MODEL";
/// The most of a tool's answer the model is sent, so one long thread can't flood the session.
const ANSWER_CAP: usize = 24 * 1024;

/// How to reach Gemini Live for one conversation.
pub struct VoiceAuth {
    pub credential: GeminiCredential,
    pub model: Box<str>,
}

impl std::fmt::Debug for VoiceAuth {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Never the credential.
        f.debug_struct("VoiceAuth").field("model", &self.model).finish_non_exhaustive()
    }
}

/// The first Gemini account with an API key or a Google sign-in, and the newest Live model it
/// can use.
pub async fn auth(engine: &EngineHandle) -> Result<VoiceAuth, String> {
    let accounts = engine.accounts().await.map_err(|e| e.to_string())?;
    let mut web_only = false;
    for account in accounts.iter().filter(|a| a.channel == Channel::Ai) {
        let Ok(Some(raw)) = engine.secret(&account.id).await else { continue };
        let Ok(secret) = serde_json::from_slice::<AiSecret>(&raw) else { continue };
        if secret.provider != Provider::Gemini {
            continue;
        }
        let credential = match (secret.api_key, secret.google) {
            (Some(key), _) => GeminiCredential::Key(key.into()),
            (None, Some(tokens)) => {
                let client = oauth::google(GEMINI_SCOPES).ok_or("Shhh has no Google sign-in client set up")?;
                let keeper = TokenKeeper::new(client, shhh_ai::providers::http(), tokens);
                let (token, _) = keeper
                    .access_token()
                    .await
                    .map_err(|e| format!("Your Gemini sign-in needs renewing: {e}"))?;
                GeminiCredential::Bearer { token: token.into(), project: oauth::google_project().map(Arc::from) }
            }
            (None, None) => {
                web_only = true;
                continue;
            }
        };
        let model = live_model(&credential).await;
        return Ok(VoiceAuth { credential, model });
    }
    Err(if web_only {
        "Talking needs a Gemini API key; your Gemini account is signed in through the website, which \
         can't do live voice. Get a key at aistudio.google.com/apikey and add it with /connect Gemini."
    } else {
        "Talking needs a Gemini account. Get an API key at aistudio.google.com/apikey and add it with /connect Gemini."
    }
    .to_owned())
}

/// The Live model to use: `SHHH_GEMINI_LIVE_MODEL`, else the newest model in Gemini's list that
/// takes a live session, else the built-in default.
async fn live_model(credential: &GeminiCredential) -> Box<str> {
    if let Ok(model) = std::env::var(MODEL_ENV)
        && !model.trim().is_empty()
    {
        let model = model.trim();
        return if model.starts_with("models/") { model.into() } else { format!("models/{model}").into() };
    }
    let url = "https://generativelanguage.googleapis.com/v1beta/models?pageSize=1000";
    let http = shhh_ai::providers::http();
    let req = match credential {
        GeminiCredential::Key(key) => http.get(url).header("x-goog-api-key", &**key),
        GeminiCredential::Bearer { token, project } => {
            let req = http.get(url).bearer_auth(&**token);
            match project {
                Some(p) => req.header("x-goog-user-project", &**p),
                None => req,
            }
        }
    };
    let list: Value = match req.send().await {
        Ok(resp) => resp.json().await.unwrap_or_default(),
        Err(e) => {
            tracing::warn!(error = %e, "couldn't list Gemini models; using the default Live model");
            Value::Null
        }
    };
    let live = |m: &&Value| {
        m["supportedGenerationMethods"].as_array().is_some_and(|ms| ms.iter().any(|x| x == "bidiGenerateContent"))
    };
    let names = list["models"].as_array().into_iter().flatten().filter(live).filter_map(|m| m["name"].as_str());
    // Live models carry "live" in their name; among them the highest version sorts last.
    let best = names.filter(|n| n.contains("live")).max();
    best.map_or_else(|| GEMINI_DEFAULT_MODEL.into(), Into::into)
}

/// Runs one of the app's tools for the model and shapes the answer as Gemini wants it: an
/// object, small enough to send.
pub async fn tool(engine: EngineHandle, name: &str, args: Value) -> Value {
    let answer = match crate::mcp::call_tool(Ops::new(engine), name, &args).await {
        Ok(v @ Value::Object(_)) => v,
        Ok(v) => json!({ "result": v }),
        Err(e) => return json!({ "error": e }),
    };
    let text = answer.to_string();
    if text.len() <= ANSWER_CAP {
        return answer;
    }
    let mut cut = ANSWER_CAP;
    while !text.is_char_boundary(cut) {
        cut -= 1;
    }
    json!({ "result": &text[..cut], "truncated": true })
}
