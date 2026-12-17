//! Drives `shhh-web`, Shhh's web view (see crates/shhh-web). One process keeps its pages and
//! cookies for as long as it lives: a sign-in's later steps see what the earlier ones signed in
//! with, and a connector can keep one open to read a site the way its own page does. What a site
//! signs in with stays in the web view's own storage, never in Shhh's.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::process::Stdio;

use serde_json::{Value, json};
use shhh_core::login::CookieWanted;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, Lines};
use tokio::process::{Child, ChildStdin, ChildStdout, Command};

pub struct WebWindow {
    _child: Child,
    stdin: ChildStdin,
    lines: Lines<BufReader<ChildStdout>>,
    session: Vec<(String, String, String)>,
}

/// `SHHH_WEB_BIN`, next to the running executable (or one level up, for test binaries), or on
/// `PATH`.
pub fn locate() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("SHHH_WEB_BIN") {
        return Some(PathBuf::from(p));
    }
    let name = if cfg!(windows) { "shhh-web.exe" } else { "shhh-web" };
    if let Ok(exe) = std::env::current_exe() {
        for dir in exe.ancestors().skip(1).take(2) {
            let p = dir.join(name);
            if p.is_file() {
                return Some(p);
            }
        }
    }
    std::env::var_os("PATH").and_then(|paths| std::env::split_paths(&paths).map(|d| d.join(name)).find(|p| p.is_file()))
}

impl WebWindow {
    pub fn open() -> Result<WebWindow, String> {
        Self::open_with_profile(None)
    }

    /// Opens `shhh-web` with an isolated, persistent per-account cookie/storage profile on macOS.
    pub fn open_profile(profile: &str) -> Result<WebWindow, String> {
        Self::open_with_profile(Some(profile))
    }

    fn open_with_profile(profile: Option<&str>) -> Result<WebWindow, String> {
        let bin = locate().ok_or(
            "Shhh's web window (shhh-web) isn't installed next to Shhh. Rebuild with \
             `cargo build --release --workspace` and bundle again.",
        )?;
        let mut cmd = Command::new(bin);
        if let Some(p) = profile.filter(|s| !s.is_empty()) {
            cmd.arg("--profile").arg(p);
        }
        let mut child = cmd
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .map_err(|e| format!("couldn't open the sign-in window: {e}"))?;
        let stdin = child.stdin.take().expect("piped");
        let stdout = child.stdout.take().expect("piped");
        if let Some(stderr) = child.stderr.take() {
            tokio::spawn(async move {
                let mut lines = BufReader::new(stderr).lines();
                while let Ok(Some(line)) = lines.next_line().await {
                    let trimmed = line.trim();
                    if !trimmed.is_empty() {
                        tracing::warn!(target: "shhh_web", "{trimmed}");
                    }
                }
            });
        }
        Ok(WebWindow { _child: child, stdin, lines: BufReader::new(stdout).lines(), session: Vec::new() })
    }

    /// Cookies (name, value, domain) set in the window before every page it opens: a session
    /// picked up from the person's own browser.
    pub fn set_session(&mut self, cookies: Vec<(String, String, String)>) {
        self.session = cookies;
    }

    /// Shows `url` until the wanted cookies are set, or, with `extract_js`, runs it in the page
    /// (in sight when `visible`), and returns what came back as one map. An empty `url` runs the
    /// script on the page already open.
    pub async fn ask(
        &mut self,
        title: &str,
        url: &str,
        cookies: &[CookieWanted],
        extract_js: Option<&str>,
        visible: bool,
    ) -> Result<BTreeMap<String, String>, String> {
        let set: Vec<Value> = self
            .session
            .iter()
            .map(|(name, value, domain)| json!({ "name": name, "value": value, "domain": domain }))
            .collect();
        let job = json!({ "title": title, "url": url, "cookies": cookies, "extract_js": extract_js, "visible": visible, "set_cookies": set });
        let line = format!("{job}\n");
        self.stdin.write_all(line.as_bytes()).await.map_err(|_| "the sign-in window closed".to_owned())?;
        self.stdin.flush().await.map_err(|_| "the sign-in window closed".to_owned())?;
        let answer = loop {
            match self.lines.next_line().await {
                Ok(Some(l)) => match serde_json::from_str::<Value>(&l) {
                    Ok(v) => break v,
                    Err(_) => continue,
                },
                _ => {
                    tracing::warn!(title, url, "shhh-web process exited unexpectedly");
                    return Err("the sign-in window quit".into());
                }
            }
        };
        if let Some(e) = answer["error"].as_str() {
            tracing::warn!(title, url, error = e, "shhh-web job returned error");
            return Err(if e == "closed" { "You closed the sign-in window.".into() } else { e.to_owned() });
        }
        let obj = answer["cookies"].as_object().or(answer["values"].as_object()).cloned().unwrap_or_default();
        Ok(obj
            .into_iter()
            .map(|(k, v)| (k, v.as_str().map(str::to_owned).unwrap_or_else(|| v.to_string())))
            .collect())
    }
}
