//! What a voice conversation needs from the backend: a Gemini credential from the keychain, the
//! Live model to talk to, and its one tool, [`crate::harness`].
//!
//! The credential is read fresh for every conversation, so a Google sign-in's short-lived
//! access token is always new. It never leaves memory: not the database, the log or config.

use std::sync::Arc;

use serde_json::{Value, json};
use shhh_ai::{AiSecret, GEMINI_SCOPES, Provider};
use shhh_core::Channel;
use shhh_sync::EngineHandle;
use shhh_sync::oauth::{self, TokenKeeper};
use shhh_voice::GeminiCredential;

use crate::ops::Ops;

/// Overrides the voice model picked in the notch.
const MODEL_ENV: &str = "SHHH_GEMINI_LIVE_MODEL";
/// The most of a tool's answer the model is sent, so one long thread can't flood the session.
const ANSWER_CAP: usize = 24 * 1024;

/// How to reach Gemini Live for one conversation.
pub struct VoiceAuth {
    pub credential: GeminiCredential,
    pub model: Box<str>,
}

impl VoiceAuth {
    /// The engine for [`Self::model`]: Live Interactions models (Duplex 1, Live 1) on their own
    /// API, the rest on `BidiGenerateContent`.
    pub fn engine(self) -> Box<dyn shhh_voice::LiveEngine> {
        let model = self.model.trim_start_matches("models/");
        if model.starts_with("gemini-live-duplex") || model == "gemini-live-1" {
            Box::new(shhh_voice::GeminiDuplex::new(self.credential).with_model(model))
        } else {
            Box::new(shhh_voice::GeminiLive::with_credential(self.credential).with_model(&self.model))
        }
    }
}

impl std::fmt::Debug for VoiceAuth {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Never the credential.
        f.debug_struct("VoiceAuth").field("model", &self.model).finish_non_exhaustive()
    }
}

/// The first Gemini account with an API key or a Google sign-in, and the Live model to use.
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
        let model = live_model();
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

/// The Live model to use: `SHHH_GEMINI_LIVE_MODEL` (such as `gemini-4-live`), else the one
/// picked in the notch ([`crate::choices`]), else Duplex 1.
fn live_model() -> Box<str> {
    match std::env::var(MODEL_ENV) {
        Ok(model) if !model.trim().is_empty() => {
            let model = model.trim();
            if model.starts_with("models/") { model.into() } else { format!("models/{model}").into() }
        }
        _ => crate::choices::voice().0.into(),
    }
}

/// Runs one of the app's tools for the model and shapes the answer as Gemini wants it: an
/// object, small enough to send.
pub async fn tool(engine: EngineHandle, name: &str, args: Value, progress: crate::harness::Progress) -> Value {
    if name == crate::harness::DELEGATE {
        return crate::harness::delegate(engine, &args, progress).await;
    }
    use crate::harness::toolbox;
    if name == toolbox::FIND {
        return toolbox::find(&args);
    }
    let (name, args) = if name == toolbox::USE {
        match toolbox::unwrap_use(&args) {
            Ok((name, args)) => (std::borrow::Cow::Owned(name), args),
            Err(why) => return json!({ "error": why }),
        }
    } else {
        (std::borrow::Cow::Borrowed(name), args)
    };
    let name = &*name;
    // The voice model's own sends wait for the user's yes, like a worker's.
    if crate::mcp::reaches_out(name, &args) && args[toolbox::CONFIRMED] != true {
        return json!({ "error": "Not done: read back who it goes to and exactly what it says (or what will change), and call again with confirmed true once the user says yes." });
    }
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
