//! The `browser_*` MCP tools: how agents use Shhh Browser through the Chrome DevTools Protocol
//! ([`crate::browser::cdp`]), with what keeps that safe and useful for them:
//!
//! - While a voice task runs without the person's go-ahead to send ([`crate::harness::sends_held`]),
//!   the page can be read but not acted on: input and DOM changes are refused, and scripts run
//!   with V8's side-effect check, so a task can't post anything on a signed-in site.
//! - Screenshots come back as images, not as base64 text.
//! - `browser_open` answers once the new page has loaded.

use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::browser::{self, Ask, Size};

/// How long `browser_open` waits for the page to load.
const LOAD_WAIT: Duration = Duration::from_secs(20);
/// Key [`crate::mcp`] reads to answer with an image instead of text.
pub const IMAGE: &str = "__mcp_image";

/// Shows the browser, going to `url` when given, and answers once that page has loaded.
pub async fn open(url: Option<&str>, size: Option<&str>) -> Result<Value, String> {
    let size = size.map(|w| Size::parse(w).ok_or(format!("unknown size {w}: half, most or full"))).transpose()?;
    let before = if url.is_some() && browser::running() { here(Duration::from_secs(2)).await.ok().map(|(href, ..)| href) } else { None };
    browser::ask(Ask::Open { url: url.map(str::to_owned), size });
    let deadline = Instant::now() + LOAD_WAIT;
    let started_by = Instant::now() + Duration::from_secs(3);
    loop {
        if let Ok((href, title, state)) = here(Duration::from_secs(3)).await
            && state == "complete"
            && href != "about:blank"
            && (url.is_none() || before.as_deref() != Some(href.as_str()))
        {
            return Ok(json!({"url": href, "title": title}));
        }
        // Started but gone: it crashed or quit, and waiting longer won't help.
        if !browser::running() && Instant::now() >= started_by {
            return Err("Shhh Browser quit or didn't start. Its log is logs/browser.log in Shhh's data folder.".into());
        }
        if Instant::now() >= deadline {
            return Ok(json!({"opening": true, "loaded": false, "note": "The page hasn't finished loading; check again with browser_cdp."}));
        }
        tokio::time::sleep(Duration::from_millis(300)).await;
    }
}

/// The page's address, title and `document.readyState`.
async fn here(timeout: Duration) -> Result<(String, String, String), String> {
    let r = browser::cdp(
        "Runtime.evaluate",
        json!({"expression": "[location.href, document.title, document.readyState]", "returnByValue": true}),
        timeout,
    )
    .await?;
    let v = &r["result"]["value"];
    let s = |i: usize| v[i].as_str().unwrap_or_default().to_owned();
    Ok((s(0), s(1), s(2)))
}

/// DevTools methods that change the page or act on it, refused while sends are held.
fn acts(method: &str) -> bool {
    const ACTS: [&str; 9] = [
        "Input.", "DOM.set", "DOM.remove", "DOM.move", "DOM.insert", "DOM.focus", "Runtime.callFunctionOn",
        "Runtime.compileScript", "Page.addScriptToEvaluateOnNewDocument",
    ];
    ACTS.iter().any(|p| method.starts_with(p)) || method == "Runtime.runScript" || method == "Fetch.fulfillRequest"
}

/// One DevTools command for the page, under the send hold, with screenshots as images.
pub async fn cdp(method: &str, mut params: Value, timeout: Duration) -> Result<Value, String> {
    if crate::harness::sends_held() {
        if acts(method) {
            return Err(format!(
                "Not done: {method} acts on the page, and the user hasn't confirmed. Say what you'd do and ask first."
            ));
        }
        if method == "Runtime.evaluate" {
            // V8 throws instead of running anything with side effects: reading stays possible.
            params["throwOnSideEffect"] = json!(true);
        }
    }
    let result = browser::cdp(method, params, timeout).await?;
    if method == "Page.captureScreenshot"
        && let Some(data) = result["data"].as_str()
    {
        return Ok(json!({ IMAGE: {"data": data, "mimeType": "image/png"} }));
    }
    Ok(result)
}
