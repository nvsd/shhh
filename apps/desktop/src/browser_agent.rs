//! The `browser_*` MCP tools: how agents use Shhh Browser through the Chrome DevTools Protocol
//! ([`crate::browser::cdp`]), with what keeps that safe and useful for them:
//!
//! - Agents can read and act on the page (click, type, run scripts); workers are told to ask
//!   the person before posting, buying or submitting anything for them.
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

/// One DevTools command for the page, with screenshots as images.
pub async fn cdp(method: &str, params: Value, timeout: Duration) -> Result<Value, String> {
    let result = browser::cdp(method, params, timeout).await?;
    if method == "Page.captureScreenshot"
        && let Some(data) = result["data"].as_str()
    {
        return Ok(json!({ IMAGE: {"data": data, "mimeType": "image/png"} }));
    }
    Ok(result)
}
