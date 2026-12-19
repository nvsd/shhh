//! The browser that drops out of the notch: Shhh Browser (`apps/browser-engine`), CEF in a
//! frameless window at half, 80% or all of the screen. It's an app of its own, started the
//! first time you browse and quitting on its own once it has been put away for a while, so
//! Chromium's memory is only spent while you use it. Shhh drives it a line at a time over its
//! stdin and hears back on its stdout (`apps/browser-engine/src/wire.rs`; keep the two in step).
//!
//! Every change goes through [`step`]; the effects it returns are run by the notch
//! (`notch/web.rs`).
//!
//! Agents drive the page through the Chrome DevTools Protocol ([`cdp`], the `browser_*` MCP
//! tools). Those messages go over the same stdin and stdout, and CEF hands them to the page
//! inside the browser: no debugging port is opened, so nothing else on the Mac can reach the
//! person's signed-in sites. Agents ask the notch to open or close the browser ([`ask`]), so
//! the window's life still runs through one state machine.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{ChildStdin, Command, Stdio};
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use rune::Waker;
use serde_json::{Value, json};
use tokio::sync::oneshot;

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

    pub fn parse(word: &str) -> Option<Size> {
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
    stdin: Arc<Mutex<ChildStdin>>,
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
            write_line(&link.stdin, line);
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
        // Chromium's guard against its files being replaced mid-run copies the app at launch,
        // and its clean-up helper crashes inside Shhh.app, leaving the copies behind. Shhh
        // closes the browser before an update replaces it, so the guard isn't needed.
        .arg("--disable-features=MacAppCodeSignClone")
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
    let stdin = Arc::new(Mutex::new(stdin));
    {
        let mut hub = hub();
        hub.pipe = Some(stdin.clone());
    }
    std::thread::Builder::new()
        .name("shhh-browser".into())
        .spawn(move || {
            for line in BufReader::new(stdout).lines() {
                let Ok(line) = line else { break };
                let Some(said) = line.strip_prefix("shhh: ") else { continue };
                let (word, rest) = said.split_once(' ').unwrap_or((said, ""));
                if word == "cdp" {
                    answered(rest);
                    continue;
                }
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
            gone();
            let _ = tx.send(Heard::Gone);
            if let Some(w) = &waker {
                w();
            }
        })
        .map_err(|e| format!("Couldn't start Shhh Browser: {e}"))?;
    Ok(Link { stdin, heard })
}

fn write_line(pipe: &Mutex<ChildStdin>, line: &str) -> bool {
    let mut pipe = pipe.lock().unwrap_or_else(|p| p.into_inner());
    let wrote = pipe.write_all(line.as_bytes()).and_then(|()| pipe.write_all(b"\n")).and_then(|()| pipe.flush());
    wrote.is_ok()
}

// ── Agents ──────────────────────────────────────────────────────────────────────────────────

/// What an agent asks of the browser's window; the notch runs it through [`step`].
#[derive(Clone, Debug, PartialEq)]
pub enum Ask {
    Open { url: Option<String>, size: Option<Size> },
    Size(Size),
    Close,
}

/// The most window asks waiting for the notch.
const ASKS_CAP: usize = 16;
/// The most DevTools requests waiting for answers at once.
const WAITING_CAP: usize = 64;
/// The most DevTools events kept for agents, and their most bytes in all.
const EVENTS_CAP: usize = 500;
const EVENTS_BYTES: usize = 512 * 1024;
/// How long a DevTools request waits for the browser to start and its page to exist.
const READY_WAIT: Duration = Duration::from_secs(15);

/// What the notch's thread and the agents' threads share about the running browser.
#[derive(Default)]
struct Hub {
    /// The running browser's stdin, while there is one.
    pipe: Option<Arc<Mutex<ChildStdin>>>,
    /// DevTools requests waiting for their answers, by id.
    waiting: HashMap<u64, oneshot::Sender<Result<Value, String>>>,
    next_id: u64,
    asks: Vec<Ask>,
    waker: Option<Waker>,
    /// The page's latest DevTools events (console, network, …), oldest first, for agents to
    /// read with [`events`]. At most [`EVENTS_CAP`] of them and [`EVENTS_BYTES`] in all.
    events: std::collections::VecDeque<Box<str>>,
    events_bytes: usize,
}

fn hub() -> std::sync::MutexGuard<'static, Hub> {
    static HUB: OnceLock<Mutex<Hub>> = OnceLock::new();
    HUB.get_or_init(Mutex::default).lock().unwrap_or_else(|p| p.into_inner())
}

/// The notch's waker, for asks.
pub fn set_waker(waker: Waker) {
    hub().waker = Some(waker);
}

/// Asks the notch to open, resize or close the browser.
pub fn ask(what: Ask) {
    let waker = {
        let mut hub = hub();
        if hub.asks.len() >= ASKS_CAP {
            hub.asks.remove(0);
        }
        hub.asks.push(what);
        hub.waker.clone()
    };
    if let Some(w) = waker {
        w();
    }
}

/// The asks waiting for the notch.
pub fn take_asks() -> Vec<Ask> {
    let mut hub = hub();
    let asks = std::mem::take(&mut hub.asks);
    hub.asks.shrink_to(ASKS_CAP);
    asks
}

/// A DevTools message arrived: an answer goes to whoever asked; an event is kept for
/// [`events`].
fn answered(json: &str) {
    let Ok(v) = serde_json::from_str::<Value>(json) else { return };
    let Some(id) = v.get("id").and_then(Value::as_u64) else {
        keep_event(json);
        return;
    };
    let Some(to) = hub().waiting.remove(&id) else { return };
    let answer = match v.get("error") {
        Some(e) => Err(e["message"].as_str().unwrap_or("DevTools refused").to_owned()),
        None => Ok(v.get("result").cloned().unwrap_or(Value::Null)),
    };
    let _ = to.send(answer);
}

fn keep_event(json: &str) {
    if json.len() > EVENTS_BYTES / 4 {
        return;
    }
    let mut hub = hub();
    hub.events_bytes += json.len();
    hub.events.push_back(json.into());
    while hub.events.len() > EVENTS_CAP || hub.events_bytes > EVENTS_BYTES {
        let Some(old) = hub.events.pop_front() else { break };
        hub.events_bytes -= old.len();
    }
}

/// Takes the page's DevTools events kept since last time, oldest first, keeping those whose
/// method starts with `prefix` (all when empty). Agents turn a domain on first
/// (`Runtime.enable`, `Network.enable`, `Log.enable`) for its events to arrive.
pub fn events(prefix: &str, limit: usize) -> Vec<Value> {
    let taken = {
        let mut hub = hub();
        hub.events_bytes = 0;
        let taken = std::mem::take(&mut hub.events);
        hub.events.shrink_to(64);
        taken
    };
    taken
        .iter()
        .filter_map(|e| serde_json::from_str::<Value>(e).ok())
        .filter(|v| prefix.is_empty() || v["method"].as_str().is_some_and(|m| m.starts_with(prefix)))
        .take(limit)
        .collect()
}

/// Whether the browser is running.
pub fn running() -> bool {
    hub().pipe.is_some()
}

/// The browser quit: whoever is still waiting hears so.
fn gone() {
    let waiting = {
        let mut hub = hub();
        hub.pipe = None;
        hub.events.clear();
        hub.events_bytes = 0;
        std::mem::take(&mut hub.waiting)
    };
    for (_, to) in waiting {
        let _ = to.send(Err("Shhh Browser quit".into()));
    }
}

/// Sends one Chrome DevTools Protocol command to the page and waits up to `timeout` for its
/// result. Waits for the browser to start and its page to exist first, a few seconds at most;
/// open it with [`ask`].
pub async fn cdp(method: &str, params: Value, timeout: Duration) -> Result<Value, String> {
    let ready_by = Instant::now() + READY_WAIT;
    loop {
        match cdp_once(method, &params, timeout).await {
            Err(e) if e.starts_with("No page open") || e == NOT_RUNNING => {
                if Instant::now() >= ready_by {
                    return Err(format!("{e}: open it first with browser_open"));
                }
                tokio::time::sleep(Duration::from_millis(250)).await;
            }
            other => return other,
        }
    }
}

const NOT_RUNNING: &str = "Shhh Browser isn't running";

async fn cdp_once(method: &str, params: &Value, timeout: Duration) -> Result<Value, String> {
    let (id, pipe, rx) = {
        let mut hub = hub();
        let Some(pipe) = hub.pipe.clone() else { return Err(NOT_RUNNING.into()) };
        if hub.waiting.len() >= WAITING_CAP {
            return Err("Too many DevTools requests waiting; try again in a moment".into());
        }
        hub.next_id += 1;
        let id = hub.next_id;
        let (tx, rx) = oneshot::channel();
        hub.waiting.insert(id, tx);
        (id, pipe, rx)
    };
    let line = format!("cdp {}", json!({"id": id, "method": method, "params": params}));
    let wrote = tokio::task::spawn_blocking(move || write_line(&pipe, &line)).await.unwrap_or(false);
    if !wrote {
        hub().waiting.remove(&id);
        return Err(NOT_RUNNING.into());
    }
    match tokio::time::timeout(timeout, rx).await {
        Ok(Ok(answer)) => answer,
        Ok(Err(_)) => Err("Shhh Browser quit".into()),
        Err(_) => {
            let mut hub = hub();
            hub.waiting.remove(&id);
            if hub.waiting.is_empty() {
                hub.waiting.shrink_to(WAITING_CAP);
            }
            Err(format!("{method} didn't answer within {} s", timeout.as_secs()))
        }
    }
}
