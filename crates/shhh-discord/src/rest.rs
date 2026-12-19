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
const FALLBACK_BUILD: u64 = 697_750;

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
    /// Before sign-in, the web client gets a fingerprint from `/experiments` and sends it as
    /// `X-Fingerprint` on every call until it has a token. Without it Discord is far more
    /// likely to ask for a CAPTCHA.
    fingerprint: Option<String>,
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
                // Keeps Discord's and Cloudflare's cookies (__dcfduid, __cfruid...) like a browser.
                .cookie_store(true)
                .timeout(Duration::from_secs(30))
                .build()
                .expect("http client"),
            base: base.trim_end_matches('/').to_owned(),
            token,
            build,
            fingerprint: None,
        }
    }

    /// Gets ready for calls made before there's a token, the way the web client does on its
    /// login page: current build number, cookies, and a fingerprint.
    pub async fn prepare_anon(&mut self) {
        self.refresh_build_number().await;
        match self.http.get(format!("{}/experiments", self.base)).headers(self.base_headers("https://discord.com/login")).send().await {
            Ok(r) => {
                let status = r.status().as_u16();
                let v: Value = r.json().await.unwrap_or_default();
                self.fingerprint = v["fingerprint"].as_str().map(str::to_owned);
                tracing::info!(status, fingerprint = self.fingerprint.is_some(), build = self.build, "discord sign-in prepared");
            }
            Err(e) => tracing::warn!(error = %e, "discord experiments request failed"),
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
            tracing::info!(build = b, "discord build number refreshed");
            self.build = b;
        } else {
            tracing::warn!(fallback = self.build, "discord build number fetch failed; using fallback");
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

    fn base_headers(&self, referer: &str) -> reqwest::header::HeaderMap {
        use reqwest::header::{HeaderMap, HeaderValue};
        let mut h = HeaderMap::new();
        let mut put = |k: &'static str, v: &str| {
            if let Ok(v) = HeaderValue::from_str(v) {
                h.insert(k, v);
            }
        };
        put("X-Super-Properties", &STANDARD.encode(super_properties(self.build).to_string()));
        put("X-Discord-Locale", "en-US");
        put("X-Debug-Options", "bugReporterEnabled");
        put("Accept-Language", "en-US,en;q=0.9");
        put("Origin", "https://discord.com");
        put("Referer", referer);
        h
    }

    fn request(&self, method: reqwest::Method, path: &str) -> reqwest::RequestBuilder {
        let referer = if self.token.is_some() { "https://discord.com/channels/@me" } else { "https://discord.com/login" };
        let mut r = self.http.request(method, format!("{}{}", self.base, path)).headers(self.base_headers(referer));
        match (&self.token, &self.fingerprint) {
            (Some(t), _) => r = r.header("Authorization", t),
            (None, Some(f)) => r = r.header("X-Fingerprint", f),
            (None, None) => {}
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
            let resp = r.send().await.map_err(ConnectorError::network)?;
            let status = resp.status();
            if status.as_u16() == 429 {
                let v: Value = resp.json().await.unwrap_or_default();
                let wait = v["retry_after"].as_f64().unwrap_or(2.0).clamp(0.1, 60.0);
                tokio::time::sleep(Duration::from_secs_f64(wait)).await;
                continue;
            }
            if status.as_u16() == 401 && self.token.is_some() {
                let text = resp.text().await.unwrap_or_default();
                let preview: String = text.chars().take(200).collect();
                tracing::warn!(path, %preview, "discord REST 401 unauthorized");
                return Err(ConnectorError::NeedsSignIn("Discord signed this device out".into()));
            }
            if status.as_u16() == 204 {
                return Ok(Value::Null);
            }
            let text = resp.text().await.unwrap_or_default();
            if status.is_success() {
                return Ok(serde_json::from_str(&text).unwrap_or_default());
            }
            return Err(refusal(status.as_u16(), path, &text));
        }
        Err(ConnectorError::Transient("Discord is rate limiting".into()))
    }

    pub async fn get(&self, path: &str) -> Result<Value, ConnectorError> {
        self.call(reqwest::Method::GET, path, None).await
    }

    /// Any other method (`PUT`, `PATCH`, `DELETE`).
    pub async fn send(&self, method: reqwest::Method, path: &str, body: Option<&Value>) -> Result<Value, ConnectorError> {
        self.call(method, path, body).await
    }

    pub async fn post(&self, path: &str, body: &Value) -> Result<Value, ConnectorError> {
        self.call(reqwest::Method::POST, path, Some(body)).await
    }

    /// A call before there's a token (the QR sign-in's ticket exchange).
    pub async fn post_anon(&self, path: &str, body: &Value) -> Result<Value, ConnectorError> {
        self.call(reqwest::Method::POST, path, Some(body)).await
    }

    /// Downloads an attachment from Discord's CDN (or media proxy).
    pub async fn download(&self, url: &str) -> Result<Vec<u8>, ConnectorError> {
        if !(url.starts_with("https://") || url.starts_with("http://")) {
            return Err(ConnectorError::Fatal("Invalid Discord attachment URL".into()));
        }
        let resp = self.http.get(url).send().await.map_err(ConnectorError::network)?;
        let status = resp.status();
        if !status.is_success() {
            return Err(ConnectorError::transient(format!("Discord attachment HTTP {}", status.as_u16())));
        }
        resp.bytes().await.map(|b| b.to_vec()).map_err(ConnectorError::network)
    }

    /// Sends a message with file attachments using `multipart/form-data`.
    pub async fn post_multipart(
        &self,
        path: &str,
        payload: &Value,
        files: &[(String, String, Vec<u8>)],
    ) -> Result<Value, ConnectorError> {
        let boundary = format!("shhh-boundary-{}", shhh_core::local_id());
        let mut buf: Vec<u8> = Vec::new();
        let json_str = serde_json::to_string(payload).unwrap_or_else(|_| "{}".into());
        buf.extend_from_slice(
            format!(
                "--{boundary}\r\nContent-Disposition: form-data; name=\"payload_json\"\r\nContent-Type: application/json\r\n\r\n{json_str}\r\n"
            )
            .as_bytes(),
        );
        for (i, (name, mime, bytes)) in files.iter().enumerate() {
            let safe_name = name.replace(['"', '\r', '\n'], "_");
            let safe_mime = if mime.is_empty() { "application/octet-stream" } else { mime.as_str() };
            buf.extend_from_slice(
                format!(
                    "--{boundary}\r\nContent-Disposition: form-data; name=\"files[{i}]\"; filename=\"{safe_name}\"\r\nContent-Type: {safe_mime}\r\n\r\n"
                )
                .as_bytes(),
            );
            buf.extend_from_slice(bytes);
            buf.extend_from_slice(b"\r\n");
        }
        buf.extend_from_slice(format!("--{boundary}--\r\n").as_bytes());

        let resp = self
            .request(reqwest::Method::POST, path)
            .header("Content-Type", format!("multipart/form-data; boundary={boundary}"))
            .body(buf)
            .send()
            .await
            .map_err(ConnectorError::network)?;
        let status = resp.status();
        if status.as_u16() == 401 && self.token.is_some() {
            return Err(ConnectorError::NeedsSignIn("Discord signed this device out".into()));
        }
        let text = resp.text().await.unwrap_or_default();
        if status.is_success() {
            return Ok(serde_json::from_str(&text).unwrap_or_default());
        }
        Err(refusal(status.as_u16(), path, &text))
    }
}

/// Turns a refused call into something a person can act on, and logs what Discord said
/// (status, code, captcha service; never the body, which can echo what was sent).
pub(crate) fn refusal(status: u16, path: &str, body: &str) -> ConnectorError {
    let v: Option<Value> = serde_json::from_str(body).ok().filter(Value::is_object);
    let Some(v) = v else {
        let cloudflare = body.contains("cloudflare") || body.contains("cf-ray") || body.contains("Just a moment");
        tracing::warn!(status, path, cloudflare, bytes = body.len(), "discord refused with a non-JSON answer");
        let msg = if cloudflare || status == 403 {
            format!(
                "Discord's firewall blocked the request (HTTP {status}). That's usually a VPN, proxy or \
                 flagged network; try again without one, or in a few minutes."
            )
        } else if status >= 500 {
            format!("Discord is having trouble right now (HTTP {status}). Try again in a minute.")
        } else {
            format!("Discord refused the request (HTTP {status}) without saying why.")
        };
        return if status >= 500 { ConnectorError::Transient(msg) } else { ConnectorError::Fatal(msg) };
    };
    if v.get("captcha_key").is_some() || v.get("captcha_sitekey").is_some() {
        let service = v["captcha_service"].as_str().unwrap_or("unknown");
        let reason = v["captcha_key"].get(0).and_then(Value::as_str).unwrap_or("");
        tracing::warn!(status, path, service, reason, "discord asked for a captcha");
        return ConnectorError::Fatal(
            "Discord wants a CAPTCHA before it will finish this sign-in, and Shhh can't show one yet. \
             Signing in to discord.com once in your browser on this computer, then trying again, \
             usually gets past it."
                .into(),
        );
    }
    let code = v["code"].as_u64();
    let mut msg = v["message"].as_str().unwrap_or("").to_owned();
    if let Some(detail) = first_error(&v["errors"]) {
        msg = if msg.is_empty() { detail } else { format!("{msg}: {detail}") };
    }
    tracing::warn!(status, path, code, "discord refused the request");
    let msg = match (msg.is_empty(), code) {
        (true, _) => format!("Discord refused the request (HTTP {status}) without saying why."),
        (false, Some(c)) => format!("Discord said \"{msg}\" (HTTP {status}, code {c})."),
        (false, None) => format!("Discord said \"{msg}\" (HTTP {status})."),
    };
    if status >= 500 { ConnectorError::Transient(msg) } else { ConnectorError::Fatal(msg) }
}

/// The first `message` inside Discord's nested `errors` object.
fn first_error(v: &Value) -> Option<String> {
    match v {
        Value::Object(m) => {
            if let Some(Value::Array(list)) = m.get("_errors")
                && let Some(s) = list.iter().find_map(|e| e["message"].as_str())
            {
                return Some(s.to_owned());
            }
            m.values().find_map(first_error)
        }
        _ => None,
    }
}
