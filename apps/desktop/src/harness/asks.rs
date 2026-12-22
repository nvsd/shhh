//! Questions from Shhh's own jobs. A worker that can't go on without the person (which of
//! these, may I pay for this) asks through the `ask_user` tool; the question becomes an item in
//! the notch, and the worker waits for the answer, however long it takes.
//!
//! The board lives in the running app. A question leaves it when it's answered, or when whoever
//! asked stops waiting. Some agents give up on a slow tool and call it again: the same question
//! from the same worker keeps its place, and the newest call gets the answer.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use base64::Engine as _;
use rune::Waker;
use serde_json::{Value, json};
use shhh_core::Choice;
use tokio::sync::oneshot;

/// The tool workers ask with.
pub const TOOL: &str = "ask_user";
/// How wide the picture of a page is, in the page's pixels: sharp at the size the notch shows it,
/// whether or not the browser counts a Retina screen's double pixels.
const PICTURE_W: f64 = 800.0;
/// How long the browser gets to answer for the picture. The question goes without it after that.
const PICTURE_WAIT: Duration = Duration::from_secs(5);

/// A question waiting on the person.
#[derive(Clone, Debug)]
pub struct Ask {
    pub id: u64,
    pub question: Box<str>,
    /// More to go on, in a sentence or two.
    pub detail: Box<str>,
    /// What saying yes does, for the button ("Reserve for $480").
    pub verb: Box<str>,
    /// Answers to pick from. Empty: yes, or words.
    pub options: Vec<Choice>,
    /// Whether yes spends money: that takes its own key, and can't be undone.
    pub spends: bool,
    /// The page it's about, as it looked when the worker asked.
    pub page: Option<Arc<Page>>,
    /// When it was asked, in Unix seconds.
    pub at: u64,
}

/// A web page as a picture.
#[derive(Debug)]
pub struct Page {
    pub address: Box<str>,
    pub picture: rune::Pixels,
}

/// What the person said.
#[derive(Clone, Debug, PartialEq)]
pub enum Answer {
    /// The button, or one of the options.
    Yes(Box<str>),
    /// Something they wrote instead.
    Words(Box<str>),
    /// They put it away.
    No,
}

struct Waiting {
    ask: Ask,
    /// Whose question it is: one worker's connection.
    from: u64,
    /// The call waiting for it, among those that asked it.
    call: u64,
    to: oneshot::Sender<Answer>,
}

static BOARD: Mutex<Vec<Waiting>> = Mutex::new(Vec::new());
static NEXT: AtomicU64 = AtomicU64::new(1);
/// Goes up with every change, so the notch reads the board only when it moved.
static MOVED: AtomicU64 = AtomicU64::new(0);
static WAKER: Mutex<Option<Waker>> = Mutex::new(None);

pub fn set_waker(waker: Waker) {
    *WAKER.lock().unwrap_or_else(PoisonError::into_inner) = Some(waker);
}

fn moved() {
    MOVED.fetch_add(1, Ordering::Release);
    let waker = WAKER.lock().unwrap_or_else(PoisonError::into_inner).clone();
    if let Some(wake) = waker {
        wake();
    }
}

/// Which change the board is at.
pub fn turn() -> u64 {
    MOVED.load(Ordering::Acquire)
}

/// What's waiting, oldest first.
pub fn waiting() -> Vec<Ask> {
    let board = BOARD.lock().unwrap_or_else(PoisonError::into_inner);
    board.iter().map(|w| w.ask.clone()).collect()
}

/// Takes a question off the board when the call waiting for it stops waiting.
struct Leave {
    call: u64,
}

impl Drop for Leave {
    fn drop(&mut self) {
        drop(take(|w| w.call == self.call));
    }
}

fn take(which: impl Fn(&Waiting) -> bool) -> Option<Waiting> {
    let mut board = BOARD.lock().unwrap_or_else(PoisonError::into_inner);
    let at = board.iter().position(which)?;
    let waiting = board.remove(at);
    if board.is_empty() {
        board.shrink_to(4);
    }
    drop(board);
    moved();
    Some(waiting)
}

/// Puts a question from worker `from` on the board; `ask.id` is filled in here. The answer comes
/// on the receiver, or an error when the worker asked the same thing again and that call has it.
fn put(mut ask: Ask, from: u64) -> (Leave, oneshot::Receiver<Answer>) {
    let call = NEXT.fetch_add(1, Ordering::Relaxed);
    let (to, answer) = oneshot::channel();
    let mut board = BOARD.lock().unwrap_or_else(PoisonError::into_inner);
    // The same question keeps its id, and with it the person's place on it.
    let same = board.iter_mut().find(|w| w.from == from && w.ask.question == ask.question && w.ask.spends == ask.spends);
    if let Some(waiting) = same {
        ask.id = waiting.ask.id;
        *waiting = Waiting { ask, from, call, to };
    } else {
        ask.id = call;
        board.push(Waiting { ask, from, call, to });
    }
    drop(board);
    moved();
    (Leave { call }, answer)
}

/// Gives the worker its answer. Returns whether it was still waiting.
pub fn answer(id: u64, said: Answer) -> bool {
    take(|w| w.ask.id == id).is_some_and(|w| w.to.send(said).is_ok())
}

/// A name for one worker's connection, for [`call`].
pub fn worker() -> u64 {
    NEXT.fetch_add(1, Ordering::Relaxed)
}

/// What the tool says it does.
pub const DESCRIPTION: &str = "Asks the person a question and waits for their answer, however long it takes. It shows in Shhh \
with the button you name, so they answer with one key. Use it when you can't go on without them: to pick between options, or \
before you post, book, buy or submit something for them. Anything that costs money must be asked with `spends` true. While \
Shhh Browser is on the page it's about, set `show_page` so they see it. It doesn't unlock sending messages: save those as drafts.";

/// The tool's arguments.
pub fn parameters() -> Value {
    json!({
        "question": {"type": "string", "description": "One short question, with the price when there is one: \"Fern Hollow is free that weekend. Reserve it for $480?\""},
        "detail": {"type": "string", "description": "What they need to decide, in a sentence or two"},
        "button": {"type": "string", "description": "What saying yes does, in two or three words: \"Reserve for $480\""},
        "options": {"type": "array", "description": "Answers to pick from, best first. Leave out for yes or no.", "items": {
            "type": "object", "properties": {"title": {"type": "string"}, "detail": {"type": "string", "description": "What it means or costs, in a few words"}}, "required": ["title"],
        }},
        "spends": {"type": "boolean", "description": "True when saying yes spends money"},
        "show_page": {"type": "boolean", "description": "Show the page Shhh Browser is on with the question"},
    })
}

/// Runs the tool for worker `from`: the person's answer, once they give it.
pub async fn call(a: &Value, from: u64) -> Result<Value, String> {
    let say = |k: &str| Box::<str>::from(a[k].as_str().unwrap_or_default().trim());
    let question = say("question");
    if question.is_empty() {
        return Err("missing `question`".into());
    }
    let options = a["options"].as_array().into_iter().flatten().filter_map(|o| {
        // Some models give the options as plain words.
        let title = o.as_str().or_else(|| o["title"].as_str())?.trim();
        (!title.is_empty()).then(|| Choice {
            title: title.into(),
            detail: o["detail"].as_str().unwrap_or_default().trim().into(),
            reply: title.into(),
        })
    });
    let page = if a["show_page"] == true {
        // The question matters more than its picture.
        picture().await.inspect_err(|why| tracing::warn!(%why, "no picture of the page for a question")).ok().map(Arc::new)
    } else {
        None
    };
    let spends = a["spends"] == true;
    let ask = Ask {
        id: 0,
        question,
        detail: say("detail"),
        verb: say("button"),
        options: options.collect(),
        spends,
        page,
        at: shhh_core::now_unix(),
    };
    let (_leave, answer) = put(ask, from);
    Ok(match answer.await.ok() {
        Some(Answer::Yes(said)) => json!({"approved": true, "answer": said}),
        Some(Answer::Words(said)) if spends => {
            json!({"approved": false, "answer": said, "note": "They wrote this instead of approving: don't spend anything. Ask again if it still makes sense."})
        }
        Some(Answer::Words(said)) => json!({"answer": said, "note": "Their own words, instead of the button."}),
        Some(Answer::No) => json!({"approved": false, "note": "They said no. Don't do it, and don't ask the same thing again."}),
        None => json!({"asked_again": true, "note": "You asked this again; the newer call gets the answer."}),
    })
}

/// The page Shhh Browser is on, at the size the notch shows it.
async fn picture() -> Result<Page, String> {
    let look = json!({"expression": "[location.href, innerWidth, innerHeight, scrollX, scrollY]", "returnByValue": true});
    let seen = crate::browser::cdp("Runtime.evaluate", look, PICTURE_WAIT).await?;
    let seen = &seen["result"]["value"];
    let n = |i: usize| seen[i].as_f64().unwrap_or_default();
    let (w, h) = (n(1), n(2));
    if w < 1.0 || h < 1.0 {
        return Err("the page has no size".into());
    }
    let clip = json!({"x": n(3), "y": n(4), "width": w, "height": h, "scale": (PICTURE_W / w).min(1.0)});
    let shot = crate::browser::cdp("Page.captureScreenshot", json!({"format": "jpeg", "quality": 85, "clip": clip}), PICTURE_WAIT).await?;
    let data = shot["data"].as_str().ok_or("no picture came back")?;
    let bytes = base64::engine::general_purpose::STANDARD.decode(data).map_err(|e| e.to_string())?;
    let jpeg = rune_jpeg::decode_rgba8(&bytes, rune_jpeg::DecodeLimits::default()).map_err(|e| format!("{e:?}"))?;
    Ok(Page {
        address: seen[0].as_str().unwrap_or_default().into(),
        picture: rune::Pixels::from_rgba(jpeg.info.width, jpeg.info.height, jpeg.pixels),
    })
}
