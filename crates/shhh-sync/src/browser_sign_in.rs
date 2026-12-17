//! Web sign-ins through the person's own browser.
//!
//! A [`LoginStep::WebSignIn`](shhh_core::LoginStep::WebSignIn) that only needs cookies (or a
//! local-storage value, like Discord's token) is answered from the browser the person already
//! uses: when they're signed in there, Shhh picks the session up at once; otherwise the page
//! opens in their default browser and Shhh waits until it appears. `shhh-auth` does the reading
//! (see that crate).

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
    /// Every required cookie and local-storage value, and the browser it came from.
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

/// Picks up `cookies` (and `local_storage` values) for `url`'s origin from the person's browser,
/// opening `url` there when they aren't signed in yet (`opened` is told which browser, when
/// known). Errors say what to do.
#[cfg(target_os = "macos")]
pub async fn sign_in(
    data_dir: &Path,
    url: &str,
    cookies: &[CookieWanted],
    local_storage: &[String],
    opened: impl FnOnce(Option<String>),
) -> Result<Outcome, String> {
    use shhh_auth::client::{Client, Cookies};
    use std::time::Instant;
    let dir = data_dir.to_path_buf();
    let host = url::Url::parse(url).ok().and_then(|u| u.host_str().map(str::to_owned)).unwrap_or_else(|| url.to_owned());
    let origin = url::Url::parse(url).ok().map(|u| format!("{}://{}", u.scheme(), u.host_str().unwrap_or_default()));
    let mut names: Vec<&str> = cookies.iter().map(|c| c.name.as_str()).collect();
    names.extend(local_storage.iter().map(String::as_str));
    tracing::info!(%host, ?names, "browser sign-in: looking for a session");
    let Some(client) = tokio::task::spawn_blocking(move || Client::connect(&dir)).await.ok().flatten() else {
        tracing::warn!("browser sign-in: shhh-auth isn't available; using the built-in window");
        return Ok(Outcome::Unavailable);
    };

    let wanted = wanted(cookies);
    let storage = local_storage.to_vec();
    let origin2 = origin.clone();
    // One round: cookies and local storage together. Returns (values, every-piece-present, browser, problem).
    let look = move |client: Client| {
        let wanted = wanted.clone();
        let storage = storage.clone();
        let origin = origin2.clone();
        async move {
            tokio::task::spawn_blocking(move || {
                let mut map = BTreeMap::new();
                let mut browser = None;
                let mut problem = None;
                let mut ok = true;
                if !wanted.is_empty() {
                    match client.cookies(&wanted)? {
                        Cookies::Found { browser: b, cookies } => {
                            map.extend(cookies.0);
                            browser = Some(b);
                        }
                        Cookies::Missing { default_browser, problem: p } => {
                            ok = false;
                            browser = browser.or(default_browser);
                            problem = p;
                        }
                    }
                }
                if !storage.is_empty() {
                    let origin = origin.as_deref().unwrap_or_default();
                    match client.storage(origin, &storage)? {
                        Cookies::Found { browser: b, cookies } => {
                            map.extend(cookies.0);
                            browser = browser.or(Some(b));
                        }
                        Cookies::Missing { default_browser, problem: p } => {
                            ok = false;
                            browser = browser.or(default_browser);
                            problem = problem.or(p);
                        }
                    }
                }
                Ok::<_, String>((map, ok, browser, problem))
            })
            .await
            .map_err(|e| e.to_string())?
        }
    };

    let (map, ok, browser, problem) = look(client.clone()).await?;
    if ok {
        let browser = browser.unwrap_or_default();
        tracing::info!(%host, %browser, "browser sign-in: found a session");
        return Ok(Outcome::Found { browser, cookies: map });
    }
    tracing::info!(%host, ?browser, problem = ?problem, "browser sign-in: not signed in yet; opening the page");
    let mut last_problem = problem;
    crate::oauth::open_in_browser(url);
    opened(browser);

    let until = Instant::now() + WAIT;
    while Instant::now() < until {
        tokio::time::sleep(POLL).await;
        let (map, ok, browser, problem) = look(client.clone()).await?;
        if ok {
            let browser = browser.unwrap_or_default();
            tracing::info!(%host, %browser, "browser sign-in: found a session");
            return Ok(Outcome::Found { browser, cookies: map });
        }
        if problem.is_some() && problem != last_problem {
            tracing::warn!(%host, problem = ?problem, "browser sign-in: can't read a browser");
        }
        last_problem = problem.or(last_problem);
    }
    tracing::warn!(%host, problem = ?last_problem, "browser sign-in: gave up waiting");
    Err(match last_problem {
        Some(p) => format!("Didn't see you signed in to {host} in your browser ({p})."),
        None => format!("Didn't see you signed in to {host} in your browser. Sign in there, then try again."),
    })
}

#[cfg(not(target_os = "macos"))]
pub async fn sign_in(
    _data_dir: &Path,
    _url: &str,
    _cookies: &[CookieWanted],
    _local_storage: &[String],
    _opened: impl FnOnce(Option<String>),
) -> Result<Outcome, String> {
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
