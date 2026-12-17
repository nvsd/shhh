//! OAuth 2.0 for desktop apps: authorization code with PKCE and a one-shot loopback redirect.
//!
//! Shhh listens on a random `127.0.0.1` port, opens the system browser at the provider's
//! consent page, takes the one redirect that comes back, and closes the listener. One helper
//! serves Google (Gmail, Gemini) and OpenAI (Sign in with ChatGPT).

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use rand::RngCore;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

/// A provider and the app's registration with it.
#[derive(Clone, Debug)]
pub struct OAuthClient {
    pub auth_url: String,
    pub token_url: String,
    pub client_id: String,
    /// Desktop clients have a "secret" that is not secret (Google says so); some have none.
    pub client_secret: Option<String>,
    pub scopes: Vec<String>,
    /// Extra query parameters for the consent page (`access_type=offline`, `prompt=consent`).
    pub extra_auth_params: Vec<(String, String)>,
    /// Path the redirect uses on the loopback host, `/` for Google, `/auth/callback` for others.
    pub redirect_path: String,
    /// Fixed loopback port, for providers that only accept a registered one. `0` picks any.
    pub port: u16,
}

/// What the token endpoint returned, with expiry made absolute.
#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TokenSet {
    pub access_token: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refresh_token: Option<String>,
    /// Unix seconds when `access_token` stops working.
    #[serde(default)]
    pub expires_at: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id_token: Option<String>,
    #[serde(default)]
    pub scope: String,
}

impl std::fmt::Debug for TokenSet {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TokenSet")
            .field("expires_at", &self.expires_at)
            .field("scope", &self.scope)
            .finish_non_exhaustive()
    }
}

impl TokenSet {
    /// Expired or about to (within a minute).
    pub fn is_stale(&self) -> bool {
        self.expires_at <= now() + 60
    }

    /// Claims of the OpenID id token, unverified (it came straight from the token endpoint
    /// over TLS, which is what OpenID Connect allows for this flow).
    pub fn id_claims(&self) -> Option<serde_json::Value> {
        let token = self.id_token.as_ref()?;
        let payload = token.split('.').nth(1)?;
        let bytes = URL_SAFE_NO_PAD.decode(payload.trim_end_matches('=')).ok()?;
        serde_json::from_slice(&bytes).ok()
    }
}

#[derive(Debug, thiserror::Error)]
pub enum OAuthError {
    #[error("sign-in was cancelled or denied: {0}")]
    Denied(String),
    #[error("sign-in timed out")]
    TimedOut,
    #[error("the sign-in reply didn't match this request")]
    StateMismatch,
    /// The refresh token was revoked or expired: sign in again.
    #[error("sign-in expired: {0}")]
    InvalidGrant(String),
    #[error("network: {0}")]
    Http(String),
    #[error("{0}")]
    Other(String),
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

fn random_token(bytes: usize) -> String {
    let mut buf = vec![0u8; bytes];
    rand::rngs::OsRng.fill_bytes(&mut buf);
    URL_SAFE_NO_PAD.encode(buf)
}

/// A started sign-in: open [`url`](Self::url), then await [`finish`](Self::finish).
pub struct PendingAuth {
    pub url: String,
    listener: TcpListener,
    client: OAuthClient,
    verifier: String,
    state: String,
    redirect_uri: String,
}

impl PendingAuth {
    pub async fn start(client: OAuthClient) -> Result<PendingAuth, OAuthError> {
        let listener = TcpListener::bind(("127.0.0.1", client.port))
            .await
            .map_err(|e| OAuthError::Other(format!("couldn't open a local port: {e}")))?;
        let port = listener
            .local_addr()
            .map_err(|e| OAuthError::Other(e.to_string()))?
            .port();
        let redirect_uri = format!("http://127.0.0.1:{port}{}", client.redirect_path);
        let verifier = random_token(48);
        let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
        let state = random_token(16);
        let mut url =
            url::Url::parse(&client.auth_url).map_err(|e| OAuthError::Other(e.to_string()))?;
        {
            let mut q = url.query_pairs_mut();
            q.append_pair("response_type", "code")
                .append_pair("client_id", &client.client_id)
                .append_pair("redirect_uri", &redirect_uri)
                .append_pair("scope", &client.scopes.join(" "))
                .append_pair("code_challenge", &challenge)
                .append_pair("code_challenge_method", "S256")
                .append_pair("state", &state);
            for (k, v) in &client.extra_auth_params {
                q.append_pair(k, v);
            }
        }
        Ok(PendingAuth {
            url: url.into(),
            listener,
            client,
            verifier,
            state,
            redirect_uri,
        })
    }

    /// Waits (up to ten minutes) for the browser to come back, then trades the code for tokens.
    pub async fn finish(self, http: &reqwest::Client) -> Result<TokenSet, OAuthError> {
        let code = tokio::time::timeout(Duration::from_secs(600), self.wait_for_code())
            .await
            .map_err(|_| OAuthError::TimedOut)??;
        let mut form = vec![
            ("grant_type", "authorization_code".to_owned()),
            ("code", code),
            ("redirect_uri", self.redirect_uri.clone()),
            ("client_id", self.client.client_id.clone()),
            ("code_verifier", self.verifier.clone()),
        ];
        if let Some(s) = &self.client.client_secret {
            form.push(("client_secret", s.clone()));
        }
        token_request(http, &self.client.token_url, &form, None).await
    }

    async fn wait_for_code(&self) -> Result<String, OAuthError> {
        loop {
            let (mut sock, _) = self
                .listener
                .accept()
                .await
                .map_err(|e| OAuthError::Other(e.to_string()))?;
            let mut buf = vec![0u8; 8192];
            let n = sock.read(&mut buf).await.unwrap_or(0);
            let req = String::from_utf8_lossy(&buf[..n]);
            let Some(target) = req
                .lines()
                .next()
                .and_then(|l| l.strip_prefix("GET "))
                .and_then(|l| l.split(' ').next())
            else {
                continue;
            };
            let Ok(url) = url::Url::parse(&format!("http://127.0.0.1{target}")) else {
                continue;
            };
            let get = |k: &str| {
                url.query_pairs()
                    .find(|(key, _)| key == k)
                    .map(|(_, v)| v.into_owned())
            };
            let (code, error) = (get("code"), get("error"));
            if code.is_none() && error.is_none() {
                // A favicon request or similar.
                let _ = sock
                    .write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n")
                    .await;
                continue;
            }
            let ok = code.is_some() && get("state").as_deref() == Some(&self.state);
            let body = if ok {
                "<!doctype html><meta charset=utf-8><title>Shhh</title>\
                 <body style=\"font:16px system-ui;margin:4em;color:#222\">\
                 Signed in. You can close this tab and go back to Shhh.</body>"
            } else {
                "<!doctype html><meta charset=utf-8><title>Shhh</title>\
                 <body style=\"font:16px system-ui;margin:4em;color:#222\">\
                 Sign-in didn't finish. Go back to Shhh to try again.</body>"
            };
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = sock.write_all(resp.as_bytes()).await;
            if let Some(e) = error {
                return Err(OAuthError::Denied(e));
            }
            if get("state").as_deref() != Some(&self.state) {
                return Err(OAuthError::StateMismatch);
            }
            return Ok(code.unwrap_or_default());
        }
    }
}

/// Trades a refresh token for a fresh access token. Keeps the old refresh token when the
/// provider doesn't rotate it.
pub async fn refresh(
    http: &reqwest::Client,
    client: &OAuthClient,
    refresh_token: &str,
) -> Result<TokenSet, OAuthError> {
    let mut form = vec![
        ("grant_type", "refresh_token".to_owned()),
        ("refresh_token", refresh_token.to_owned()),
        ("client_id", client.client_id.clone()),
    ];
    if let Some(s) = &client.client_secret {
        form.push(("client_secret", s.clone()));
    }
    token_request(http, &client.token_url, &form, Some(refresh_token)).await
}

async fn token_request(
    http: &reqwest::Client,
    url: &str,
    form: &[(&str, String)],
    old_refresh: Option<&str>,
) -> Result<TokenSet, OAuthError> {
    #[derive(Deserialize)]
    struct Raw {
        access_token: String,
        refresh_token: Option<String>,
        expires_in: Option<u64>,
        id_token: Option<String>,
        #[serde(default)]
        scope: String,
    }
    let resp = http
        .post(url)
        .form(form)
        .send()
        .await
        .map_err(|e| OAuthError::Http(e.to_string()))?;
    let status = resp.status();
    let text = resp
        .text()
        .await
        .map_err(|e| OAuthError::Http(e.to_string()))?;
    if !status.is_success() {
        let err: serde_json::Value = serde_json::from_str(&text).unwrap_or_default();
        let code = err["error"].as_str().unwrap_or_default();
        let desc = err["error_description"].as_str().unwrap_or(code).to_owned();
        return Err(if code == "invalid_grant" {
            OAuthError::InvalidGrant(desc)
        } else if status.is_server_error() {
            OAuthError::Http(format!("{status}: {desc}"))
        } else {
            OAuthError::Other(format!("{status}: {desc}"))
        });
    }
    let raw: Raw = serde_json::from_str(&text).map_err(|e| OAuthError::Other(e.to_string()))?;
    Ok(TokenSet {
        access_token: raw.access_token,
        refresh_token: raw.refresh_token.or_else(|| old_refresh.map(str::to_owned)),
        expires_at: now() + raw.expires_in.unwrap_or(3600),
        id_token: raw.id_token,
        scope: raw.scope,
    })
}

/// A Google "Desktop app" OAuth client: what each person creates in their own Google Cloud
/// project. Release builds carry none, so everyone brings their own.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GoogleClient {
    pub client_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client_secret: Option<String>,
    /// The Cloud project that owns the client (Gemini calls bill to it).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
}

impl std::fmt::Debug for GoogleClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GoogleClient")
            .field("project", &self.project)
            .finish_non_exhaustive()
    }
}

impl GoogleClient {
    /// Reads what someone pasted: the `client_secret_….json` Google downloads (`installed` or
    /// `web`), or the client ID, optionally followed by the secret, separated by spaces.
    pub fn parse(text: &str) -> Result<GoogleClient, String> {
        let text = text.trim();
        if text.starts_with('{') {
            let v: serde_json::Value = serde_json::from_str(text)
                .map_err(|_| "That isn't the JSON file Google gave you.".to_owned())?;
            let c = v.get("installed").or_else(|| v.get("web")).unwrap_or(&v);
            let field = |k: &str| {
                c[k].as_str()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned)
            };
            let client_id = field("client_id").ok_or("That file has no client_id.")?;
            return Self::checked(GoogleClient {
                client_id,
                client_secret: field("client_secret"),
                project: field("project_id"),
            });
        }
        let mut words = text.split_whitespace();
        let client_id = words
            .next()
            .ok_or("Paste your Google OAuth client.")?
            .to_owned();
        Self::checked(GoogleClient {
            client_id,
            client_secret: words.next().map(str::to_owned),
            project: None,
        })
    }

    fn checked(c: GoogleClient) -> Result<GoogleClient, String> {
        if c.client_id.ends_with(".apps.googleusercontent.com") {
            Ok(c)
        } else {
            Err("That doesn't look like a Google OAuth client ID (it ends in .apps.googleusercontent.com).".into())
        }
    }
}

/// Where the keychain keeps the person's own Google client.
pub const GOOGLE_CLIENT_KEY: &str = "google-oauth-client";

static RUNTIME_GOOGLE: std::sync::RwLock<Option<GoogleClient>> = std::sync::RwLock::new(None);
static GOOGLE_STORE: std::sync::OnceLock<std::sync::Arc<dyn shhh_core::SecretStore>> =
    std::sync::OnceLock::new();

/// Loads the Google client saved in `store`, and saves there whatever [`set_google_client`]
/// gets later. Called once at start.
pub fn use_google_store(store: std::sync::Arc<dyn shhh_core::SecretStore>) {
    if let Ok(Some(bytes)) = store.get(GOOGLE_CLIENT_KEY)
        && let Ok(c) = serde_json::from_slice::<GoogleClient>(&bytes)
    {
        *RUNTIME_GOOGLE.write().unwrap() = Some(c);
    }
    let _ = GOOGLE_STORE.set(store);
}

/// Uses `client` from now on, and keeps it in the keychain when there is one.
pub fn set_google_client(client: GoogleClient) -> Result<(), String> {
    if let Some(store) = GOOGLE_STORE.get() {
        store.put(
            GOOGLE_CLIENT_KEY,
            &serde_json::to_vec(&client).map_err(|e| e.to_string())?,
        )?;
    }
    *RUNTIME_GOOGLE.write().unwrap() = Some(client);
    Ok(())
}

fn env_or_baked(name: &str, baked: Option<&'static str>) -> Option<String> {
    std::env::var(name)
        .ok()
        .or_else(|| baked.map(str::to_owned))
        .filter(|s| !s.is_empty())
}

/// The Google client in use: environment, then the one the person pasted, then one baked in
/// from `.env.google` (developer builds only; releases have none).
pub fn google_client() -> Option<GoogleClient> {
    if let Some(client_id) = std::env::var("SHHH_GOOGLE_CLIENT_ID")
        .ok()
        .filter(|s| !s.is_empty())
    {
        return Some(GoogleClient {
            client_id,
            client_secret: std::env::var("SHHH_GOOGLE_CLIENT_SECRET")
                .ok()
                .filter(|s| !s.is_empty()),
            project: env_or_baked("SHHH_GOOGLE_PROJECT", option_env!("SHHH_GOOGLE_PROJECT")),
        });
    }
    if let Some(c) = RUNTIME_GOOGLE.read().unwrap().clone() {
        return Some(c);
    }
    Some(GoogleClient {
        client_id: option_env!("SHHH_GOOGLE_CLIENT_ID")
            .filter(|s| !s.is_empty())?
            .to_owned(),
        client_secret: option_env!("SHHH_GOOGLE_CLIENT_SECRET")
            .filter(|s| !s.is_empty())
            .map(str::to_owned),
        project: option_env!("SHHH_GOOGLE_PROJECT")
            .filter(|s| !s.is_empty())
            .map(str::to_owned),
    })
}

/// The Cloud project that Gemini OAuth calls bill to (the one owning the client).
pub fn google_project() -> Option<String> {
    env_or_baked("SHHH_GOOGLE_PROJECT", None).or_else(|| google_client()?.project)
}

/// Google's OAuth endpoints with the client in use, asking for `scopes` plus OpenID.
pub fn google(scopes: &[&str]) -> Option<OAuthClient> {
    let GoogleClient {
        client_id,
        client_secret,
        ..
    } = google_client()?;
    let mut all = vec!["openid", "email", "profile"];
    all.extend_from_slice(scopes);
    Some(OAuthClient {
        auth_url: "https://accounts.google.com/o/oauth2/v2/auth".into(),
        token_url: "https://oauth2.googleapis.com/token".into(),
        client_id,
        client_secret,
        scopes: all.into_iter().map(str::to_owned).collect(),
        extra_auth_params: vec![
            ("access_type".into(), "offline".into()),
            // Always ask, so Google always returns a refresh token.
            ("prompt".into(), "consent select_account".into()),
            ("include_granted_scopes".into(), "true".into()),
        ],
        redirect_path: "/".into(),
        port: 0,
    })
}

/// No Google client yet: the person pastes their own, once.
pub fn ask_for_google_client() -> shhh_core::LoginStep {
    shhh_core::LoginStep::AskSecret {
        label: "Your Google OAuth client".into(),
        hint: "Paste the client JSON you downloaded (Desktop app client)".into(),
        url: Some(GOOGLE_CLIENT_HELP.into()),
    }
}

/// Where a person creates their Desktop OAuth client.
pub const GOOGLE_CLIENT_HELP: &str = "https://console.cloud.google.com/auth/clients/create";

/// Kept for callers that can't ask (the CLI without a terminal, connectors starting up).
pub const GOOGLE_NOT_CONFIGURED: &str = "No Google OAuth client yet. Sign in again and paste \
the client JSON for a Desktop app client from your own Google Cloud project, or set \
SHHH_GOOGLE_CLIENT_ID (and SHHH_GOOGLE_CLIENT_SECRET); see docs/backend.md.";

/// Keeps an OAuth token fresh for a connector, and reports each refresh so the engine can put
/// it in the keychain.
pub struct TokenKeeper {
    client: OAuthClient,
    http: reqwest::Client,
    tokens: tokio::sync::Mutex<TokenSet>,
}

impl TokenKeeper {
    pub fn new(client: OAuthClient, http: reqwest::Client, tokens: TokenSet) -> Self {
        TokenKeeper {
            client,
            http,
            tokens: tokio::sync::Mutex::new(tokens),
        }
    }

    /// A working access token, refreshed when stale. `Some(new)` in the second slot when it
    /// changed, for [`shhh_core::Event::Secret`].
    pub async fn access_token(&self) -> Result<(String, Option<TokenSet>), OAuthError> {
        let mut t = self.tokens.lock().await;
        if !t.is_stale() {
            return Ok((t.access_token.clone(), None));
        }
        let refresh_token = t
            .refresh_token
            .clone()
            .ok_or_else(|| OAuthError::InvalidGrant("no refresh token".into()))?;
        let fresh = refresh(&self.http, &self.client, &refresh_token).await?;
        *t = fresh.clone();
        Ok((fresh.access_token.clone(), Some(fresh)))
    }

    /// Forces the next [`access_token`](Self::access_token) to refresh (after a 401).
    pub async fn invalidate(&self) {
        self.tokens.lock().await.expires_at = 0;
    }

    pub async fn current(&self) -> TokenSet {
        self.tokens.lock().await.clone()
    }
}

/// Opens a URL in the system browser. Best effort: the sign-in sheet also shows the link.
pub fn open_in_browser(url: &str) -> bool {
    #[cfg(target_os = "macos")]
    let cmd = ("open", vec![url]);
    #[cfg(target_os = "windows")]
    let cmd = ("rundll32", vec!["url.dll,FileProtocolHandler", url]);
    #[cfg(all(unix, not(target_os = "macos")))]
    let cmd = ("xdg-open", vec![url]);
    std::process::Command::new(cmd.0)
        .args(cmd.1)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_a_pasted_google_client() {
        let json = r#"{"installed":{"client_id":"123-abc.apps.googleusercontent.com","project_id":"my-proj","client_secret":"GOCSPX-x","redirect_uris":["http://localhost"]}}"#;
        let c = GoogleClient::parse(json).unwrap();
        assert_eq!(c.client_id, "123-abc.apps.googleusercontent.com");
        assert_eq!(c.client_secret.as_deref(), Some("GOCSPX-x"));
        assert_eq!(c.project.as_deref(), Some("my-proj"));
        let c = GoogleClient::parse("  123-abc.apps.googleusercontent.com GOCSPX-y ").unwrap();
        assert_eq!(c.client_secret.as_deref(), Some("GOCSPX-y"));
        assert!(GoogleClient::parse("sk-ant-nope").is_err());
        assert!(GoogleClient::parse("{not json").is_err());
        assert!(!format!("{c:?}").contains("GOCSPX"));
    }

    #[tokio::test]
    async fn loopback_takes_the_code_and_checks_state() {
        let client = OAuthClient {
            auth_url: "https://example.com/auth".into(),
            token_url: "https://example.com/token".into(),
            client_id: "cid".into(),
            client_secret: None,
            scopes: vec!["a".into(), "b".into()],
            extra_auth_params: vec![("access_type".into(), "offline".into())],
            redirect_path: "/".into(),
            port: 0,
        };
        let pending = PendingAuth::start(client).await.unwrap();
        let url = url::Url::parse(&pending.url).unwrap();
        let q: std::collections::HashMap<_, _> = url.query_pairs().into_owned().collect();
        assert_eq!(q["scope"], "a b");
        assert_eq!(q["code_challenge_method"], "S256");
        assert_eq!(q["access_type"], "offline");
        let redirect = q["redirect_uri"].clone();
        let state = q["state"].clone();

        let browser = tokio::spawn(async move {
            let http = reqwest::Client::new();
            http.get(format!("{redirect}favicon.ico")).send().await.ok();
            http.get(format!("{redirect}?state={state}&code=abc"))
                .send()
                .await
                .unwrap()
                .text()
                .await
                .unwrap()
        });
        let code = pending.wait_for_code().await.unwrap();
        assert_eq!(code, "abc");
        assert!(browser.await.unwrap().contains("Signed in"));
    }
}
