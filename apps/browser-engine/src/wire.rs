//! What Shhh and the browser say to each other: one line each, over the browser's stdin and
//! stdout. Shhh's side is `apps/desktop/src/browser.rs`; keep the two in step.
//!
//! Shhh → browser:
//! - `open <half|most|full|-> [url]`: show the browser (at that size, or as it was with `-`),
//!   loading `url` when given.
//! - `size <half|most|full>`, `close`, `back`, `forward`, `reload`, `quit`.
//! - `cdp <json>`: one Chrome DevTools Protocol message for the page (`{"id", "method",
//!   "params"}`), sent inside the browser: no debugging port is ever opened.
//!
//! Browser → Shhh, each line starting `shhh: `:
//! - `shown <size>`, `hidden`: the window came or went (Shhh asked, or ⌘W in the browser).
//! - `title <text>`: the page's title.
//! - `address`: ⌘L in the browser: Shhh opens its composer to type where to go.
//! - `cdp <json>`: a DevTools result (with the request's `id`) or event, as Chromium wrote it.

use crate::layout::Size;

#[derive(Clone, Debug, PartialEq)]
pub enum Cmd {
    Open { size: Option<Size>, url: Option<String> },
    Size(Size),
    Close,
    Back,
    Forward,
    Reload,
    Quit,
    Cdp(String),
}

pub fn parse(line: &str) -> Option<Cmd> {
    let line = line.trim();
    let (word, rest) = line.split_once(' ').unwrap_or((line, ""));
    let rest = rest.trim();
    Some(match word {
        "open" => {
            let (size, url) = rest.split_once(' ').unwrap_or((rest, ""));
            let url = url.trim();
            Cmd::Open { size: Size::parse(size), url: (!url.is_empty()).then(|| url.to_owned()) }
        }
        "size" => Cmd::Size(Size::parse(rest)?),
        "close" => Cmd::Close,
        "back" => Cmd::Back,
        "forward" => Cmd::Forward,
        "reload" => Cmd::Reload,
        "quit" => Cmd::Quit,
        "cdp" if !rest.is_empty() => Cmd::Cdp(rest.to_owned()),
        _ => return None,
    })
}

/// Something to tell Shhh.
#[derive(Clone, Debug, PartialEq)]
pub enum Out {
    Shown(Size),
    Hidden,
    Title(String),
    Address,
    Cdp(String),
}

pub fn say(out: &Out) {
    use std::io::Write;
    let line = match out {
        Out::Shown(size) => format!("shhh: shown {}\n", size.name()),
        Out::Hidden => "shhh: hidden\n".to_owned(),
        // One line, whatever the page put in its title.
        Out::Title(title) => format!("shhh: title {}\n", title.replace(['\n', '\r'], " ")),
        Out::Address => "shhh: address\n".to_owned(),
        // Chromium writes compact JSON, so it is already one line.
        Out::Cdp(json) => format!("shhh: cdp {}\n", json.replace(['\n', '\r'], " ")),
    };
    let mut out = std::io::stdout().lock();
    // Shhh gone means the browser is about to be told to quit (stdin closes); nothing to do.
    let _ = out.write_all(line.as_bytes());
    let _ = out.flush();
}
