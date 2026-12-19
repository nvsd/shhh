//! The browser from the notch, as the composer drives it: `/browse <address or search>` drops
//! it out of the notch, and `/` lists its sizes (half, 80%, full screen) and closing it while
//! it's out. ⌘L in the browser comes back here to type where to go next.

use rune::{Tx, Waker};

use super::compose::Command;
use super::{Event, Island, Notch};
use crate::browser::{self, Effect, Size, State};

/// The browser, and what to wake when it says something.
pub struct Web {
    state: State,
    waker: Option<Waker>,
}

impl Web {
    pub fn new() -> Web {
        Web { state: State::Off, waker: None }
    }

    pub fn set_waker(&mut self, waker: Waker) {
        browser::set_waker(waker.clone());
        self.waker = Some(waker);
    }
}

/// What follows `/browse ` in the composer, if anything does.
pub fn typed(text: &str) -> Option<&str> {
    let rest = text.strip_prefix('/')?;
    let (word, arg) = rest.split_once(char::is_whitespace)?;
    let arg = arg.trim();
    (word.eq_ignore_ascii_case("browse") && !arg.is_empty()).then_some(arg)
}

impl Notch {
    /// The `/` list's rows for the browser: going somewhere when an address follows
    /// `/browse`, otherwise browsing, and the sizes and closing while it's out.
    pub(super) fn web_options(&self) -> Vec<(String, String, Command)> {
        if let Some(to) = typed(&self.input.text) {
            return vec![(format!("Browse {to}"), "Drops down from the notch".into(), Command::Browse)];
        }
        let mut all = vec![("Browse".to_owned(), "The web, from the notch: type an address or a search after it".to_owned(), Command::Browse)];
        if let State::Shown { size, title, .. } = &self.web.state {
            let page = if title.is_empty() { "the page".to_owned() } else { title.to_string() };
            for other in Size::ALL.into_iter().filter(|s| s != size) {
                all.push((format!("Browser at {}", other.label()), format!("Resize {page}"), Command::BrowserSize(other)));
            }
            all.push(("Close the browser".into(), format!("Fold {page} back into the notch"), Command::CloseBrowser));
        }
        all
    }

    /// `/browse`, with what was typed after it (an address or a search), or none to show the
    /// browser as it was.
    pub(super) fn browse(&mut self, to: Option<String>, tx: &mut Tx) {
        self.web_on(browser::Event::Open { url: to, size: None }, tx);
        // The browser has the keyboard now: fold the island away.
        self.on(Event::Fold, tx);
    }

    pub(super) fn browser_size(&mut self, size: Size, tx: &mut Tx) {
        self.web_on(browser::Event::Size(size), tx);
        self.on(Event::Fold, tx);
    }

    pub(super) fn close_browser(&mut self, tx: &mut Tx) {
        self.web_on(browser::Event::Close, tx);
    }

    fn web_on(&mut self, event: browser::Event, tx: &mut Tx) {
        let fx = browser::step(&mut self.web.state, event);
        for effect in fx {
            match effect {
                Effect::Start => match browser::start(self.web.waker.clone()) {
                    Ok(link) => {
                        let more = browser::step(&mut self.web.state, browser::Event::Started(link));
                        debug_assert!(more.is_empty());
                    }
                    Err(why) => crate::problems::report(why),
                },
                Effect::Say(line) => self.web.state.say(&line),
                Effect::AskAddress => {
                    if !matches!(self.island, Island::Open { .. }) {
                        self.on(Event::Press, tx);
                    }
                    self.input.replace_text("/browse ");
                    tx.focus("input", false);
                }
            }
        }
    }

    /// Takes in what the browser said. Returns whether anything changed.
    pub(super) fn poll_web(&mut self, tx: &mut Tx) -> bool {
        // Agents' asks (the browser_* tools) first, so a page they open shows up.
        for ask in browser::take_asks() {
            let event = match ask {
                browser::Ask::Open { url, size } => browser::Event::Open { url, size },
                browser::Ask::Size(size) => browser::Event::Size(size),
                browser::Ask::Close => browser::Event::Close,
            };
            self.web_on(event, tx);
        }
        let heard = self.web.state.drain();
        let changed = !heard.is_empty();
        for said in heard {
            self.web_on(browser::Event::Heard(said), tx);
        }
        changed
    }
}
