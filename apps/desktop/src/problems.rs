//! Something isn't working: one place every part of Shhh says so, and the notch shows it.
//!
//! Call [`report`] from anywhere (any thread, any crate linked into the app) with a short line
//! the person can read ("Couldn't start talking: no Gemini key"). Errors logged with
//! `tracing::error!` from Shhh's own crates, and panics, are reported too, by the [`Catch`]
//! layer [`crate::logs::init`] installs. The notch drains them with [`drain`] and drops down
//! with a red notice; the lines stay in Shhh's own item.

use std::collections::VecDeque;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use rune::Waker;
use tracing::field::{Field, Visit};
use tracing_subscriber::layer::Context;

/// The most problems waiting for the notch; older ones are dropped.
const CAP: usize = 16;
/// The same line again within this long is the same problem.
const REPEAT: Duration = Duration::from_secs(60);
/// The longest line kept.
const LINE_CAP: usize = 300;

#[derive(Default)]
struct Queue {
    waiting: VecDeque<Box<str>>,
    /// Lately reported lines and when, to drop repeats. At most [`CAP`].
    recent: VecDeque<(Box<str>, Instant)>,
    waker: Option<Waker>,
}

fn queue() -> &'static Mutex<Queue> {
    static Q: OnceLock<Mutex<Queue>> = OnceLock::new();
    Q.get_or_init(Mutex::default)
}

/// Tells the person something isn't working. Repeats within a minute are dropped.
#[inline]
pub fn report(what: impl Into<String>) {
    report_inner(what.into());
}

fn report_inner(mut what: String) {
    let trimmed = what.trim();
    if trimmed.is_empty() {
        return;
    }
    if trimmed.len() != what.len() {
        what = trimmed.to_owned();
    }
    if what.len() > LINE_CAP {
        let mut cut = LINE_CAP;
        while !what.is_char_boundary(cut) {
            cut -= 1;
        }
        what.truncate(cut);
        what.push('…');
    }
    let waker = {
        let mut q = queue().lock().unwrap_or_else(|p| p.into_inner());
        let now = Instant::now();
        q.recent.retain(|(_, at)| now.duration_since(*at) < REPEAT);
        if q.recent.iter().any(|(line, _)| **line == *what) {
            return;
        }
        let line: Box<str> = what.into();
        if q.recent.len() == CAP {
            q.recent.pop_front();
        }
        q.recent.push_back((line.clone(), now));
        if q.waiting.len() == CAP {
            q.waiting.pop_front();
        }
        q.waiting.push_back(line);
        q.waker.clone()
    };
    if let Some(wake) = waker {
        wake();
    }
}

/// The problems reported since the last call, oldest first.
pub fn drain() -> Vec<Box<str>> {
    let mut q = queue().lock().unwrap_or_else(|p| p.into_inner());
    let out: Vec<Box<str>> = q.waiting.drain(..).collect();
    q.waiting.shrink_to(CAP);
    out
}

/// Wakes the window when a problem is reported.
pub fn set_waker(waker: Waker) {
    let mut q = queue().lock().unwrap_or_else(|p| p.into_inner());
    q.waker = Some(waker);
}

/// Reports `tracing::error!` events from Shhh's own crates.
pub struct Catch;

impl<S: tracing::Subscriber> tracing_subscriber::Layer<S> for Catch {
    fn on_event(&self, event: &tracing::Event<'_>, _: Context<'_, S>) {
        let meta = event.metadata();
        if *meta.level() != tracing::Level::ERROR || !meta.target().starts_with("shhh") {
            return;
        }
        let mut line = Line::default();
        event.record(&mut line);
        if line.message == "PANIC" {
            line.message = "Shhh hit a bug".into();
        }
        let text = match (line.message.is_empty(), line.error.is_empty()) {
            (_, true) => line.message,
            (true, false) => line.error,
            (false, false) => format!("{}: {}", line.message, line.error),
        };
        report_inner(sentence(text));
    }
}

/// A log message reads as a lowercase phrase ("couldn't save a refreshed secret").
fn sentence(mut text: String) -> String {
    if let Some(first) = text.chars().next()
        && first.is_lowercase()
    {
        let upper: String = first.to_uppercase().collect();
        text.replace_range(..first.len_utf8(), &upper);
    }
    text
}

#[derive(Default)]
struct Line {
    message: String,
    error: String,
}

impl Visit for Line {
    fn record_str(&mut self, field: &Field, value: &str) {
        self.record(field.name(), value.to_owned());
    }

    fn record_debug(&mut self, field: &Field, value: &dyn std::fmt::Debug) {
        self.record(field.name(), format!("{value:?}"));
    }
}

impl Line {
    fn record(&mut self, name: &str, value: String) {
        match name {
            "message" => self.message = value,
            "error" | "msg" => self.error = value,
            _ => {}
        }
    }
}
