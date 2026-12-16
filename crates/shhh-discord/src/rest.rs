//! Discord's HTTP API, called the way the web client calls it.

use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use serde_json::{Value, json};
use shhh_core::connector::ConnectorError;

pub const USER_AGENT: &str = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 \
     (KHTML, like Gecko) Chrome/143.0.0.0 Safari/537.36";
const BROWSER_VERSION: &str = "143.0.0.0";

/// Used when the live build number can't be read from discord.com. `SHHH_DISCORD_BUILD`
/// overrides it.
const FALLBACK_BUILD: u64 = 480_000;

/// The `properties` the web client sends on identify, and base64'd as `X-Super-Properties`.
pub fn super_properties(build: u64) -> Value {
    let os = if cfg!(target_os = "macos") {
        "Mac OS X"
    } else if cfg!(windows) {
        "Windows"
    } else {
        "Linux"
    };
    json!({
        "os": os,
        "browser": "Chrome",
        "device": "",
        "system_locale": "en-US",
        "browser_user_agent": USER_AGENT,
        "browser_version": BROWSER_VERSION,
        "os_version": "",
        "referrer": "",
        "referring_domain": "",
        "referrer_current": "",
        "referring_domain_current": "",
        "release_channel": "stable",
        "client_build_number": build,
        "client_event_source": null,
    })
}

#[derive(Clone)]
pub struct Rest {
    http: reqwest::Client,
    base: String,
    token: Option<String>,
    build: u64,
}

impl Rest {
    pub fn new(token: Option<String>) -> Rest {
        Rest::with_base("https://discord.com/api/v9", token)
    }

    pub fn with_base(base: &str, token: Option<String>) -> Rest {
        let build = std::env::var("SHHH_DISCORD_BUILD")
            .ok()
            .and_then(|b| b.parse().ok())
            .unwrap_or(FALLBACK_BUILD);
        Rest {
            http: reqwest::Client::builder()
                .user_agent(USER_AGENT)
                .timeout(Duration::from_secs(30))
                .build()
                .expect("http client"),
            base: base.trim_end_matches('/').to_owned(),
            token,
            build,
        }
    }

    pub fn build_number(&self) -> u64 {
        self.build
    }

    /// Reads the current client build number from discord.com's own scripts, as other
    /// unofficial clients do, so identify looks current. Keeps the fallback on any failure.
    pub async fn refresh_build_number(&mut self) {
        // Only against the real Discord (tests use local servers).
        if std::env::var_os("SHHH_DISCORD_BUILD").is_some() || !self.base.starts_with("https://discord.com") {
            return;
        }
        if let Some(b) = self.fetch_build_number().await {
            self.build = b;
        }
    }

    async fn fetch_build_number(&self) -> Option<u64> {
        let page = self.http.get("https://discord.com/login").send().await.ok()?.text().await.ok()?;
        let mut scripts: Vec<&str> = page
            .split("src=\"")
            .skip(1)
            .filter_map(|s| s.split('"').next())
            .filter(|s| s.starts_with("/assets/") && s.ends_with(".js"))
            .collect();
        scripts.reverse();
        for s in scripts.into_iter().take(6) {
            let js = self.http.get(format!("https://discord.com{s}")).send().await.ok()?.text().await.ok()?;
            for marker in ["buildNumber:\"", "build_number:\"", "buildNumber\",\""] {
                if let Some(i) = js.find(marker) {
                    let rest = &js[i + marker.len()..];
                    let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
                    if let Ok(n) = digits.parse() {
                        return Some(n);
                    }
                }
            }
        }
        None
    }

    fn request(&self, method: reqwest::Method, path: &str) -> reqwest::RequestBuilder {
        let mut r = self
            .http
            .request(method, format!("{}{}", self.base, path))
            .header("X-Super-Properties", STANDARD.encode(super_properties(self.build).to_string()))
            .header("X-Discord-Locale", "en-US")
            .header("Origin", "https://discord.com")
            .header("Referer", "https://discord.com/channels/@me");
        if let Some(t) = &self.token {
            r = r.header("Authorization", t);
        }
        r
    }

    /// One call, waiting out a single rate limit.
    async fn call(&self, method: reqwest::Method, path: &str, body: Option<&Value>) -> Result<Value, ConnectorError> {
        for _ in 0..2 {
            let mut r = self.request(method.clone(), path);
            if let Some(b) = body {
                r = r.json(b);
            }
            let resp = r.send().await.map_err(ConnectorError::transient)?;
            let status = resp.status();
            if status.as_u16() == 429 {
                let v: Value = resp.json().await.unwrap_or_default();
                let wait = v["retry_after"].as_f64().unwrap_or(2.0).clamp(0.1, 60.0);
                tokio::time::sleep(Duration::from_secs_f64(wait)).await;
                continue;
            }
            if status.as_u16() == 401 {
                return Err(ConnectorError::NeedsSignIn("Discord signed this device out".into()));
            }
            if status.as_u16() == 204 {
                return Ok(Value::Null);
            }
            let v: Value = resp.json().await.unwrap_or_default();
            if status.is_success() {
                return Ok(v);
            }
            let msg = v["message"].as_str().unwrap_or("request failed").to_owned();
            return Err(if status.is_server_error() {
                ConnectorError::Transient(format!("Discord: {msg}"))
            } else {
                ConnectorError::Fatal(format!("Discord: {msg}"))
            });
        }
        Err(ConnectorError::Transient("Discord is rate limiting".into()))
    }

    pub async fn get(&self, path: &str) -> Result<Value, ConnectorError> {
        self.call(reqwest::Method::GET, path, None).await
    }

    pub async fn post(&self, path: &str, body: &Value) -> Result<Value, ConnectorError> {
        self.call(reqwest::Method::POST, path, Some(body)).await
    }

    /// A call before there's a token (the QR sign-in's ticket exchange).
    pub async fn post_anon(&self, path: &str, body: &Value) -> Result<Value, ConnectorError> {
        self.call(reqwest::Method::POST, path, Some(body)).await
    }
}
