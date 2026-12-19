//! The browser that drops out of the notch: Shhh Browser (`apps/browser-engine`), CEF in a
//! frameless window at half, 80% or all of the screen. It's an app of its own, started the
//! first time you browse and quitting on its own once it has been put away for a while, so
//! Chromium's memory is only spent while you use it. Shhh drives it a line at a time over its
//! stdin and hears back on its stdout (`apps/browser-engine/src/wire.rs`; keep the two in step).
//!
//! Every change goes through [`step`]; the effects it returns are run by the notch
//! (`notch/web.rs`).

use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{ChildStdin, Command, Stdio};
use std::sync::mpsc::{Receiver, channel};

use rune::Waker;

/// How much of the screen the browser takes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Size {
    Half,
    Most,
    Full,
}

impl Size {
    pub const ALL: [Size; 3] = [Size::Half, Size::Most, Size::Full];

    /// The word the browser reads.
    fn wire(self) -> &'static str {
        match self {
            Size::Half => "half",
            Size::Most => "most",
            Size::Full => "full",
        }
    }

    fn parse(word: &str) -> Option<Size> {
        Size::ALL.into_iter().find(|s| s.wire() == word)
    }

    /// For people.
    pub fn label(self) -> &'static str {
        match self {
            Size::Half => "half the screen",
            Size::Most => "80% of the screen",
            Size::Full => "full screen",
        }
    }
}

/// What the browser said.
#[derive(Clone, Debug, PartialEq)]
pub enum Heard {
    Shown(Size),
    Hidden,
    Title(String),
    /// ⌘L: the person wants to type where to go.
    Address,
    /// The browser quit (put away long enough) or crashed.
    Gone,
}

/// The running browser: what we write to, and what it said.
pub struct Link {
    stdin: ChildStdin,
    heard: Receiver<Heard>,
}

pub enum State {
    /// Not running.
    Off,
    /// Running, its window put away.
    Hidden { link: Link },
    /// On screen at `size`, showing the page titled `title`.
    Shown { link: Link, size: Size, title: Box<str> },
}

pub enum Event {
    /// Show the browser, at `size` (or as it was), going to `url` when given.
    Open { url: Option<String>, size: Option<Size> },
    Size(Size),
    Close,
    /// The browser was started.
    Started(Link),
    Heard(Heard),
}

#[derive(Debug, PartialEq)]
pub enum Effect {
    /// Start the browser; feed [`Event::Started`] back.
    Start,
    /// Tell the running browser this line.
    Say(String),
    /// Open the composer to type an address.
    AskAddress,
}

fn open_line(url: Option<&str>, size: Option<Size>) -> String {
    let size = size.map_or("-", Size::wire);
    match url {
        Some(url) => format!("open {size} {url}"),
        None => format!("open {size}"),
    }
}

pub fn step(state: &mut State, event: Event) -> Vec<Effect> {
    let mut fx = Vec::new();
    let now = std::mem::replace(state, State::Off);
    *state = match (now, event) {
        (State::Off, Event::Open { url, size }) => {
            fx.push(Effect::Start);
            fx.push(Effect::Say(open_line(url.as_deref(), size)));
            State::Off
        }
        (State::Off, Event::Size(size)) => {
            fx.push(Effect::Start);
            fx.push(Effect::Say(open_line(None, Some(size))));
            State::Off
        }
        (State::Off, Event::Started(link)) => State::Hidden { link },
        (State::Off, _) => State::Off,
        (running, Event::Open { url, size }) => {
            fx.push(Effect::Say(open_line(url.as_deref(), size)));
            running
        }
        (State::Hidden { link }, Event::Size(size)) => {
            fx.push(Effect::Say(open_line(None, Some(size))));
            State::Hidden { link }
        }
        (State::Shown { link, size: was, title }, Event::Size(size)) => {
            if size != was {
                fx.push(Effect::Say(format!("size {}", size.wire())));
            }
            State::Shown { link, size: was, title }
        }
        (State::Shown { link, size, title }, Event::Close) => {
            fx.push(Effect::Say("close".into()));
            State::Shown { link, size, title }
        }
        (State::Hidden { link }, Event::Heard(Heard::Shown(size))) => State::Shown { link, size, title: "".into() },
        (State::Shown { link, title, .. }, Event::Heard(Heard::Shown(size))) => State::Shown { link, size, title },
        (State::Shown { link, .. }, Event::Heard(Heard::Hidden)) => State::Hidden { link },
        (State::Shown { link, size, .. }, Event::Heard(Heard::Title(title))) => State::Shown { link, size, title: title.into() },
        (_, Event::Heard(Heard::Gone)) => State::Off,
        (running, Event::Heard(Heard::Address)) => {
            fx.push(Effect::AskAddress);
            running
        }
        // A second start can't happen (only `Off` starts); drop the extra link, which quits it.
        (running, _) => running,
    };
    fx
}

impl State {
    /// Writes one line to the running browser. A browser that has gone away says so on its
    /// stdout, so a failed write needs nothing more here.
    pub fn say(&mut self, line: &str) {
        if let State::Hidden { link } | State::Shown { link, .. } = self {
            let _ = link.stdin.write_all(line.as_bytes()).and_then(|()| link.stdin.write_all(b"\n")).and_then(|()| link.stdin.flush());
        }
    }

    /// What the browser said since last time.
    pub fn drain(&mut self) -> Vec<Heard> {
        match self {
            State::Hidden { link } | State::Shown { link, .. } => link.heard.try_iter().collect(),
            State::Off => Vec::new(),
        }
    }
}

/// Where Shhh Browser is: `SHHH_BROWSER`, inside Shhh.app, or next to a development build
/// (`scripts/build-browser.sh` puts it in `target/browser`).
fn executable() -> Option<PathBuf> {
    if let Some(path) = std::env::var_os("SHHH_BROWSER") {
        return Some(PathBuf::from(path));
    }
    let exe = std::env::current_exe().ok()?;
    let dir = exe.parent()?;
    let inner = "shhh-browser.app/Contents/MacOS/shhh-browser";
    [dir.join("../Helpers").join(inner), dir.join("../browser").join(inner), dir.join(inner)]
        .into_iter()
        .find(|p| p.is_file())
}

/// Starts Shhh Browser. `waker` wakes the notch when it says something.
pub fn start(waker: Option<Waker>) -> Result<Link, String> {
    if !cfg!(target_os = "macos") {
        return Err("The browser runs on macOS only, for now.".into());
    }
    let Some(exe) = executable() else {
        return Err("Shhh Browser isn't built yet: run scripts/build-browser.sh, then try again.".into());
    };
    let data = crate::backend::data_dir();
    let log = std::fs::create_dir_all(data.join("logs"))
        .and_then(|()| std::fs::File::create(data.join("logs").join("browser.log")))
        .map_or_else(|_| Stdio::null(), Stdio::from);
    let mut child = Command::new(&exe)
        .env("SHHH_BROWSER_DATA", data.join("browser"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(log)
        .spawn()
        .map_err(|e| format!("Couldn't start Shhh Browser: {e}"))?;
    let (Some(stdin), Some(stdout)) = (child.stdin.take(), child.stdout.take()) else {
        let _ = child.kill();
        return Err("Couldn't start Shhh Browser: no pipe to it.".into());
    };
    let (tx, heard) = channel();
    std::thread::Builder::new()
        .name("shhh-browser".into())
        .spawn(move || {
            for line in BufReader::new(stdout).lines() {
                let Ok(line) = line else { break };
                let Some(said) = line.strip_prefix("shhh: ") else { continue };
                let (word, rest) = said.split_once(' ').unwrap_or((said, ""));
                let heard = match word {
                    "shown" => Size::parse(rest).map(Heard::Shown),
                    "hidden" => Some(Heard::Hidden),
                    "title" => Some(Heard::Title(rest.to_owned())),
                    "address" => Some(Heard::Address),
                    _ => None,
                };
                if let Some(heard) = heard {
                    if tx.send(heard).is_err() {
                        break;
                    }
                    if let Some(w) = &waker {
                        w();
                    }
                }
            }
            let _ = child.wait();
            let _ = tx.send(Heard::Gone);
            if let Some(w) = &waker {
                w();
            }
        })
        .map_err(|e| format!("Couldn't start Shhh Browser: {e}"))?;
    Ok(Link { stdin, heard })
}
