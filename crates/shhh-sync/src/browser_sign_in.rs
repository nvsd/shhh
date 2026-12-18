//! Web sign-ins through the person's own browser.
//!
//! A [`LoginStep::WebSignIn`](shhh_core::LoginStep::WebSignIn) that only needs cookies is
//! answered from the browser the person already uses: when they're signed in there, Shhh picks
//! the session up at once; otherwise the page opens in their default browser and Shhh waits
//! until it appears. A sign-in that needs a local-storage value (Discord's token) is read from
//! the browser without opening anything, because Discord erases the token from localStorage
//! while a tab is open. `shhh-auth` does the reading (see that crate).

use std::collections::BTreeMap;
use std::path::Path;
use std::time::Duration;

use shhh_core::login::CookieWanted;

/// How long to wait for someone to finish signing in in their browser.
pub const WAIT: Duration = Duration::from_secs(10 * 60);
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
const POLL: Duration = Duration::from_secs(2);

/// What happened.
#[derive(Debug)]
pub enum Outcome {
    /// Every required cookie, and the browser it came from.
    Found { browser: String, cookies: BTreeMap<String, String> },
    /// This computer's browsers can't be read (not macOS, or no keeper): use the built-in window.
    Unavailable,
}

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn wanted(cookies: &[CookieWanted]) -> Vec<shhh_auth::proto::Wanted> {
    cookies
        .iter()
        .map(|c| shhh_auth::proto::Wanted { name: c.name.clone(), domain: c.domain.clone(), required: c.required })
        .collect()
}

#[cfg(target_os = "macos")]
fn origin_of(url: &str) -> String {
    url::Url::parse(url)
        .ok()
        .and_then(|u| u.host_str().map(|h| format!("{}://{}", u.scheme(), h)))
        .unwrap_or_else(|| url.to_owned())
}

#[cfg(target_os = "macos")]
fn default_browser_blocked(default_browser: Option<&str>, problem: Option<&str>) -> bool {
    let (Some(name), Some(problem)) = (default_browser, problem) else {
        return false;
    };
    let prefix = format!("{name}:");
    problem.split(';').any(|part| part.trim().starts_with(&prefix))
}

/// Picks up `cookies` for `url`'s origin from the person's browser, opening `url` there when
/// they aren't signed in yet (`opened` is told which browser, when known). Errors say what to do.
#[cfg(target_os = "macos")]
pub async fn sign_in(
    data_dir: &Path,
    url: &str,
    cookies: &[CookieWanted],
    opened: impl FnOnce(Option<String>),
) -> Result<Outcome, String> {
    use shhh_auth::client::{Client, Cookies};
    use std::time::Instant;
    let dir = data_dir.to_path_buf();
    let host = url::Url::parse(url).ok().and_then(|u| u.host_str().map(str::to_owned)).unwrap_or_else(|| url.to_owned());
    let names: Vec<&str> = cookies.iter().map(|c| c.name.as_str()).collect();
    tracing::info!(%host, ?names, "browser sign-in: looking for a session");
    let Some(client) = tokio::task::spawn_blocking(move || Client::connect(&dir)).await.ok().flatten() else {
        tracing::warn!("browser sign-in: shhh-auth isn't available; using the built-in window");
        return Ok(Outcome::Unavailable);
    };

    let wanted = wanted(cookies);
    let look = {
        let wanted = wanted.clone();
        move |client: Client| {
            let wanted = wanted.clone();
            async move { tokio::task::spawn_blocking(move || client.cookies(&wanted)).await.map_err(|e| e.to_string())? }
        }
    };

    match look(client.clone()).await? {
        Cookies::Found { browser, cookies, diag } => {
            log_diag(&host, &diag);
            tracing::info!(%host, %browser, "browser sign-in: found a session");
            return Ok(Outcome::Found { browser, cookies: cookies.0 });
        }
        Cookies::Missing { default_browser, problem, diag } => {
            log_diag(&host, &diag);
            if default_browser_blocked(default_browser.as_deref(), problem.as_deref()) {
                tracing::warn!(
                    %host,
                    browser = ?default_browser,
                    problem = ?problem,
                    "browser sign-in: default browser can't be read; using the built-in window"
                );
                return Ok(Outcome::Unavailable);
            }
            tracing::info!(%host, browser = ?default_browser, problem = ?problem, "browser sign-in: not signed in yet; opening the page");
            crate::oauth::open_in_browser(url);
            opened(default_browser);
        }
    }

    let until = Instant::now() + WAIT;
    while Instant::now() < until {
        tokio::time::sleep(POLL).await;
        match look(client.clone()).await? {
            Cookies::Found { browser, cookies, diag } => {
                log_diag(&host, &diag);
                tracing::info!(%host, %browser, "browser sign-in: found a session");
                return Ok(Outcome::Found { browser, cookies: cookies.0 });
            }
            Cookies::Missing { default_browser, problem, .. } => {
                if default_browser_blocked(default_browser.as_deref(), problem.as_deref()) {
                    tracing::warn!(
                        %host,
                        browser = ?default_browser,
                        problem = ?problem,
                        "browser sign-in: default browser can't be read; using the built-in window"
                    );
                    return Ok(Outcome::Unavailable);
                }
                if let Some(p) = &problem {
                    tracing::warn!(%host, problem = %p, "browser sign-in: a browser couldn't be read");
                }
            }
        }
    }
    tracing::warn!(%host, "browser sign-in: gave up waiting");
    Err(format!("Didn't see you signed in to {host} in your browser. Sign in there, then try again."))
}

#[cfg(not(target_os = "macos"))]
pub async fn sign_in(
    _data_dir: &Path,
    _url: &str,
    _cookies: &[CookieWanted],
    _opened: impl FnOnce(Option<String>),
) -> Result<Outcome, String> {
    Ok(Outcome::Unavailable)
}

/// Picks up local-storage `keys` for `url`'s origin from the person's browser, polling until they
/// appear, WITHOUT opening anything. Discord's web client deletes its `token` from localStorage
/// while a tab is open and writes it back on unload, so Shhh can only read it when no Discord tab
/// is open — the person closes the tab and Shhh picks the session straight up, no sign-in window.
/// `Unavailable` means no browser could be read at all (no keeper): the caller uses the window as
/// a last resort. An `Err` is a clear "couldn't find it, here's what to do".
#[cfg(target_os = "macos")]
pub async fn pick_up_storage(data_dir: &Path, url: &str, keys: &[String]) -> Result<Outcome, String> {
    use shhh_auth::client::{Client, Cookies};
    use std::time::{Duration, Instant};
    // Only wait briefly if a readable browser already has site data (e.g. an open Discord tab).
    // If no readable browser has site data, fall back to the built-in window immediately.
    const STORAGE_TAB_WAIT: Duration = Duration::from_secs(60);

    let dir = data_dir.to_path_buf();
    let origin = origin_of(url);
    let host = url::Url::parse(url).ok().and_then(|u| u.host_str().map(str::to_owned)).unwrap_or_default();
    tracing::info!(%host, ?keys, "browser sign-in: reading a local-storage token from the browser");
    let Some(client) = tokio::task::spawn_blocking(move || Client::connect(&dir)).await.ok().flatten() else {
        tracing::warn!("browser sign-in: shhh-auth isn't available; using the built-in window");
        return Ok(Outcome::Unavailable);
    };

    let look = |client: Client, origin: String, keys: Vec<String>| async move {
        tokio::task::spawn_blocking(move || client.storage(&origin, &keys)).await.map_err(|e| e.to_string())?
    };
    let has_site_data = |diag: &[String]| {
        diag.iter().any(|l| l.contains("token missing") || l.contains("storage read, key not present"))
    };

    let mut logged = false;
    let until = Instant::now() + STORAGE_TAB_WAIT;
    loop {
        match look(client.clone(), origin.clone(), keys.to_vec()).await? {
            Cookies::Found { browser, cookies, diag } => {
                log_diag(&host, &diag);
                tracing::info!(%host, %browser, "browser sign-in: read a local-storage token");
                return Ok(Outcome::Found { browser, cookies: cookies.0 });
            }
            Cookies::Missing { default_browser, problem, diag } => {
                if !logged {
                    log_diag(&host, &diag);
                }
                if default_browser_blocked(default_browser.as_deref(), problem.as_deref()) {
                    tracing::warn!(
                        %host,
                        browser = ?default_browser,
                        problem = ?problem,
                        "browser sign-in: default browser can't be read; using the built-in window"
                    );
                    return Ok(Outcome::Unavailable);
                }
                if !has_site_data(&diag) {
                    tracing::info!(%host, "browser sign-in: no site data in readable browsers; using the built-in window");
                    return Ok(Outcome::Unavailable);
                }
                if !logged {
                    tracing::info!(%host, "browser sign-in: token not in the browser yet (a tab may be open); waiting for it");
                    logged = true;
                }
            }
        }
        if Instant::now() >= until {
            tracing::warn!(%host, "browser sign-in: waited for open browser tab; using the built-in window");
            return Ok(Outcome::Unavailable);
        }
        tokio::time::sleep(POLL).await;
    }
}

/// Human-readable title for the built-in sign-in window from a login URL.
pub fn sign_in_title(url: &str) -> String {
    let host = url.split("://").nth(1).unwrap_or(url).split('/').next().unwrap_or_default();
    let name = if host.ends_with("google.com") {
        "Google"
    } else if host.ends_with("chatgpt.com") || host.ends_with("openai.com") {
        "ChatGPT"
    } else if host.ends_with("claude.ai") {
        "Claude"
    } else if host.ends_with("discord.com") {
        "Discord"
    } else {
        host
    };
    format!("Sign in to {name}")
}

#[cfg(not(target_os = "macos"))]
pub async fn pick_up_storage(_data_dir: &Path, _url: &str, _keys: &[String]) -> Result<Outcome, String> {
    Ok(Outcome::Unavailable)
}

/// Cookies for `wanted` from the browser right now, without opening anything (for refreshing a
/// session that expired). `None` when not found or not readable.
#[cfg(target_os = "macos")]
pub async fn current(data_dir: &Path, cookies: &[CookieWanted]) -> Option<BTreeMap<String, String>> {
    use shhh_auth::client::{Client, Cookies};
    let dir = data_dir.to_path_buf();
    let wanted = wanted(cookies);
    tokio::task::spawn_blocking(move || match Client::connect(&dir)?.cookies(&wanted).ok()? {
        Cookies::Found { cookies, .. } => Some(cookies.0),
        Cookies::Missing { .. } => None,
    })
    .await
    .ok()
    .flatten()
}

#[cfg(not(target_os = "macos"))]
pub async fn current(_data_dir: &Path, _cookies: &[CookieWanted]) -> Option<BTreeMap<String, String>> {
    None
}

/// Writes shhh-auth's per-browser notes (never any value) to the log.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn log_diag(host: &str, diag: &[String]) {
    for line in diag {
        tracing::info!(%host, "browser sign-in: {line}");
    }
}
