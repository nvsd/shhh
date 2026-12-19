//! gpsoauth: the Android sign-in protocol at `android.clients.google.com/auth`. A form goes in,
//! `Key=Value` lines come out. Two calls: trade the sign-in page's `oauth_token` for a master
//! token once, then trade the master token for short-lived bearers as needed.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crate::Secret;

const AUTH_URL: &str = "https://android.clients.google.com/auth";
const PLAY_SERVICES_VERSION: &str = "240913000";
/// Google Play services' signing certificate, for the master-token trade.
const GMS_SIG: &str = "38918a453d07199354f8b19af05ec6562ced5788";
/// The Google Home Android app and its signing certificate: foyer takes bearers minted for it.
const HOME_APP: &str = "com.google.android.apps.chromecast.app";
const HOME_SIG: &str = "24bb24c05e47e0aefa68a58a766179d9b613a600";
/// Scopes to ask for, the first that Google grants wins.
const SCOPES: [&str; 2] = ["oauth2:https://www.googleapis.com/auth/homegraph", "oauth2:https://www.google.com/accounts/OAuthLogin"];
/// The master token names the account, so any well-formed address goes here.
const ANY_EMAIL: &str = "owner@example.com";
/// How long a bearer is trusted when Google doesn't say, and how early it's renewed.
const FALLBACK_LIFE: Duration = Duration::from_secs(55 * 60);
const RENEW_EARLY: Duration = Duration::from_secs(60);

/// The one cached bearer.
enum Bearer {
    None,
    Minted { token: Arc<str>, until: Instant },
}

static BEARER: Mutex<Bearer> = Mutex::new(Bearer::None);

/// Trades the sign-in page's `oauth_token` for a master token.
pub(crate) async fn exchange(oauth_token: &str, android_id: &str) -> Result<String, String> {
    let form = [
        ("accountType", "HOSTED_OR_GOOGLE"),
        ("Email", ANY_EMAIL),
        ("has_permission", "1"),
        ("add_account", "1"),
        ("ACCESS_TOKEN", "1"),
        ("Token", oauth_token),
        ("service", "ac2dm"),
        ("source", "android"),
        ("androidId", android_id),
        ("device_country", "us"),
        ("operatorCountry", "us"),
        ("lang", "en"),
        ("sdk_version", "17"),
        ("google_play_services_version", PLAY_SERVICES_VERSION),
        ("client_sig", GMS_SIG),
        ("callerSig", GMS_SIG),
        ("droidguard_results", "dummy123"),
    ];
    let mut reply = post(&form).await?;
    reply.remove("Token").ok_or_else(|| refusal("Google wouldn't trade the sign-in for a token", &reply))
}

/// A bearer for foyer: the cached one, or a new one.
pub(crate) async fn bearer(secret: &Secret) -> Result<Arc<str>, String> {
    let cached = {
        let held = BEARER.lock().unwrap_or_else(|e| e.into_inner());
        match &*held {
            Bearer::Minted { token, until } if Instant::now() < *until => Some(token.clone()),
            _ => None,
        }
    };
    if let Some(token) = cached {
        return Ok(token);
    }
    let (token, life) = mint(secret).await?;
    let token: Arc<str> = token.into();
    let until = Instant::now() + life.min(FALLBACK_LIFE).saturating_sub(RENEW_EARLY);
    *BEARER.lock().unwrap_or_else(|e| e.into_inner()) = Bearer::Minted { token: token.clone(), until };
    Ok(token)
}

/// Drops the cached bearer, after foyer refused it or the sign-in changed.
pub(crate) fn forget_bearer() {
    *BEARER.lock().unwrap_or_else(|e| e.into_inner()) = Bearer::None;
}

async fn mint(secret: &Secret) -> Result<(String, Duration), String> {
    let mut last = String::new();
    for scope in SCOPES {
        let form = [
            ("accountType", "HOSTED_OR_GOOGLE"),
            ("Email", ANY_EMAIL),
            ("has_permission", "1"),
            // Not encrypted, despite the name: the master token as is.
            ("EncryptedPasswd", secret.master_token.as_str()),
            ("service", scope),
            ("source", "android"),
            ("androidId", secret.android_id.as_str()),
            ("app", HOME_APP),
            ("client_sig", HOME_SIG),
            ("device_country", "us"),
            ("operatorCountry", "us"),
            ("lang", "en"),
            ("sdk_version", "17"),
            ("google_play_services_version", PLAY_SERVICES_VERSION),
        ];
        let mut reply = post(&form).await?;
        if let Some(auth) = reply.remove("Auth") {
            let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs();
            let life = reply
                .get("Expiry")
                .and_then(|e| e.parse::<u64>().ok())
                .filter(|&e| e > now)
                .map_or(FALLBACK_LIFE, |e| Duration::from_secs(e - now));
            return Ok((auth, life));
        }
        last = refusal("Google Home sign-in expired; sign in again with `shhh-cli google-home`", &reply);
    }
    Err(last)
}

#[cold]
#[inline(never)]
fn refusal(what: &str, reply: &HashMap<String, String>) -> String {
    match reply.get("Error") {
        Some(e) => format!("{what} ({e})."),
        None => format!("{what}."),
    }
}

async fn post(form: &[(&str, &str)]) -> Result<HashMap<String, String>, String> {
    let body = reqwest::Client::new()
        .post(AUTH_URL)
        .header("User-Agent", "GoogleAuth/1.4")
        .header("Accept-Encoding", "identity")
        .form(form)
        .send()
        .await
        .map_err(|e| format!("Couldn't reach Google: {e}"))?
        .text()
        .await
        .map_err(|e| format!("Couldn't read Google's answer: {e}"))?;
    Ok(body
        .lines()
        .filter_map(|l| l.trim().split_once('='))
        .map(|(k, v)| (k.to_owned(), v.to_owned()))
        .collect())
}
