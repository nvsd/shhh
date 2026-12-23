//! The button, and so Enter: it always says what it will do, and one press does it and moves on
//! to the next thing that needs the person. Money is the exception: that takes ⌘↵.

use rune::{Key, KeyEvent, Tx};
use shhh_core::ThreadId;

use super::item::{Coordinator, Item, ItemId, Kind};
use super::mode::{self, Mode, Press};
use super::nav::Ends;
use super::{Event, Island, Notch, SignIn, Source, To, act, compose, demo, sign_in};
use crate::harness::asks::{self, Answer};

/// What the button says and does.
#[derive(Clone, Debug, PartialEq)]
pub struct Button {
    pub label: String,
    /// The key that presses it.
    pub key: &'static str,
    pub does: Does,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Does {
    /// Take the highlighted row of the `/` or `@` list.
    Pick,
    /// Give the sign-in what it asks for.
    Secret,
    /// Send what's written to Shhh, or somewhere `@` found.
    Ask,
    /// Send this reply.
    Send { thread: ThreadId, text: String, typed: bool },
    /// Answer one of Shhh's own jobs.
    Answer { id: u64, said: Answer, spends: bool },
    /// Send the message that couldn't be sent again.
    Retry(ThreadId),
    /// Start writing.
    Write,
    SignIn(ItemId),
    /// Connect Claude Projects, for a project whose chat isn't here.
    Connect,
    /// On to the next item that needs the person.
    Next,
    /// Fold the island.
    Leave,
    /// There's nothing written yet.
    Nothing,
}

impl Button {
    fn new(label: impl Into<String>, does: Does) -> Button {
        Button { label: label.into(), key: "↵", does }
    }
}

impl Notch {
    /// What the button is now.
    pub(super) fn button(&self) -> Button {
        match self.writing_to() {
            Some(to) => self.button_writing(to),
            None => match self.page() {
                Some(page) => match self.item(&page.id) {
                    Some(it) => self.button_on(&it),
                    // A project's thread, or something that has since left the feed.
                    None => match &page.thread {
                        Some(t) => self.button_draft(t).unwrap_or_else(|| Button::new("Reply", Does::Write)),
                        None => Button::new("Next", Does::Next),
                    },
                },
                None if self.needing() > 0 => Button::new("Next", Does::Next),
                None => Button::new("Close", Does::Leave),
            },
        }
    }

    fn button_writing(&self, to: &To) -> Button {
        if compose::menu(&self.input.text).is_some() {
            return Button::new("Choose", Does::Pick);
        }
        if *to == To::Shhh && self.sign_in.secret_label().is_some() {
            return Button::new("Continue", if self.typing() { Does::Secret } else { Does::Nothing });
        }
        let text = self.input.text.trim();
        let does = match to {
            _ if text.is_empty() => Does::Nothing,
            To::Shhh | To::New { .. } => Does::Ask,
            To::Person { thread, .. } => Does::Send { thread: thread.clone(), text: text.to_owned(), typed: self.typed(thread, text) },
            To::Job { id } => Does::Answer { id: *id, said: Answer::Words(text.into()), spends: false },
        };
        Button::new(if *to == To::Shhh { "Ask" } else { "Send" }, does)
    }

    fn button_draft(&self, thread: &ThreadId) -> Option<Button> {
        let text = self.drafts.get(thread)?.clone();
        Some(Button::new("Send", Does::Send { thread: thread.clone(), text, typed: true }))
    }

    fn button_on(&self, it: &Item) -> Button {
        let next = || Button::new(if self.next_needing(None).is_some() { "Next" } else { "Done" }, Does::Next);
        if let Some(thread) = it.thread.as_ref().filter(|_| it.failed()) {
            return Button::new("Try again", Does::Retry(thread.clone()));
        }
        match &it.kind {
            Kind::Alert { .. } => Button::new("Sign in again", Does::SignIn(it.id.clone())),
            Kind::Ask(ask) => {
                let picked = ask.options.get(self.choice);
                let said = picked.map_or_else(|| ask.verb.clone(), |o| if o.reply.is_empty() { o.title.clone() } else { o.reply.clone() });
                let label = if ask.verb.is_empty() { "Answer" } else { &ask.verb };
                let button = Button::new(label, Does::Answer { id: ask.id, said: Answer::Yes(said), spends: ask.spends });
                if ask.spends { Button { key: "⌘↵", ..button } } else { button }
            }
            Kind::Shhh => match &self.sign_in {
                SignIn::Active { .. } if self.sign_in.secret_label().is_some() => Button::new("Continue", Does::Write),
                _ => next(),
            },
            Kind::Project(p) if p.coordinator == Coordinator::SignIn => Button::new("Connect", Does::Connect),
            Kind::Conversation { .. } | Kind::Session { .. } | Kind::Project(_) => {
                let Some(thread) = &it.thread else { return next() };
                if let Some(button) = self.button_draft(thread) {
                    return button;
                }
                let verb = it.prepared.as_ref().map_or("", |p| p.verb.trim());
                let send = |label: &str, text: &str| {
                    let label = if verb.is_empty() { label } else { verb };
                    Button::new(label, Does::Send { thread: thread.clone(), text: text.to_owned(), typed: false })
                };
                match (it.options().get(self.choice), it.ready()) {
                    (Some(o), _) => send("Answer", if o.reply.is_empty() { &o.title } else { &o.reply }),
                    (None, Some(reply)) => send("Send", reply),
                    (None, None) if it.needs => Button::new("Reply", Does::Write),
                    (None, None) => next(),
                }
            }
        }
    }

    /// Whether the person wrote `text`, or changed what was ready.
    fn typed(&self, thread: &ThreadId, text: &str) -> bool {
        self.ready(thread) != Some(text)
    }

    /// The reply that's ready for `thread`.
    pub(super) fn ready(&self, thread: &ThreadId) -> Option<&str> {
        self.items.iter().find(|it| it.thread.as_ref() == Some(thread)).and_then(Item::ready)
    }

    /// Press the button. `spend`: with ⌘, which is what spending money takes.
    pub(super) fn enter(&mut self, spend: bool, tx: &mut Tx) {
        match self.button().does {
            Does::Pick => self.pick(self.sel, tx),
            Does::Secret => self.give_secret(tx),
            Does::Ask => self.ask(tx),
            Does::Send { thread, text, typed } => {
                self.leave_bar(tx);
                self.reply(thread, text, typed, tx);
            }
            Does::Answer { spends: true, .. } if !spend => self.warn("Spending takes ⌘↵", tx),
            Does::Answer { id, said, .. } => {
                self.leave_bar(tx);
                self.answer(id, said, tx);
            }
            Does::Retry(thread) => {
                if let Source::Live(feed) = &self.source {
                    feed.cmd(crate::live::Cmd::RetryLast(thread));
                }
                self.say("Trying again", tx);
            }
            Does::Write => self.write(tx),
            Does::SignIn(id) => self.fix_alert(&id, tx),
            Does::Connect => {
                if let Some(spec) = crate::connectors::by_id("claude-projects") {
                    self.start_sign_in(spec, tx);
                }
            }
            Does::Next => self.go_next(tx),
            Does::Leave => self.on(Event::Fold, tx),
            Does::Nothing => {}
        }
    }

    /// Answer one of Shhh's jobs; its question leaves the feed.
    pub(super) fn answer(&mut self, id: u64, said: Answer, tx: &mut Tx) {
        let gone = ItemId::Ask(id);
        let selected = self.marked.as_ref() == Some(&gone);
        let what = match &said {
            Answer::No => "Declined",
            Answer::Yes(_) | Answer::Words(_) => "Answered",
        };
        let live = matches!(self.source, Source::Live(_));
        if live && !asks::answer(id, said) {
            return self.warn("That job has stopped", tx);
        }
        if selected {
            self.go_next(tx);
        }
        self.items.retain(|it| it.id != gone);
        self.say(what, tx);
    }

    // ── Writing ──────────────────────────────────────────────────────────────────────────

    /// Write on what's on screen: a reply, starting from the one that's ready, or to Shhh when
    /// there's no one else to write to.
    pub(super) fn write(&mut self, tx: &mut Tx) {
        let (to, text) = match self.page() {
            Some(p) => match (&p.thread, &p.id) {
                (Some(t), _) => {
                    let text = self.drafts.get(t).map(String::as_str).or(self.ready(t)).unwrap_or_default().to_owned();
                    (To::Person { name: p.who.clone(), thread: t.clone() }, text)
                }
                (None, ItemId::Ask(id)) => (To::Job { id: *id }, String::new()),
                (None, _) => (To::Shhh, String::new()),
            },
            None => (To::Shhh, String::new()),
        };
        self.write_to(to, &text, tx);
    }

    /// Put the keyboard in the bar, writing `text` to `to`.
    pub(super) fn write_to(&mut self, to: To, text: &str, tx: &mut Tx) {
        self.stop_writing(tx);
        self.act(act::Event::Cancel, tx);
        self.input.replace_text(text);
        self.set_mode(mode::Event::Write(to), tx);
    }

    /// Back to commands. A reply is kept as a draft; what was being asked goes.
    pub(super) fn stop_writing(&mut self, tx: &mut Tx) {
        let Some(to) = self.writing_to() else { return };
        if let To::Person { thread, .. } = to {
            let (thread, text) = (thread.clone(), self.input.text.trim().to_owned());
            // What was ready, unchanged, isn't a draft.
            let text = if self.typed(&thread, &text) { text } else { String::new() };
            self.keep_draft(&thread, text);
        }
        self.leave_bar(tx);
    }

    /// Empty the bar and give the keyboard back to the commands.
    fn leave_bar(&mut self, tx: &mut Tx) {
        if self.writing_to().is_some() {
            self.input.replace_text("");
            self.sel = 0;
            self.set_mode(mode::Event::Stop, tx);
        }
    }

    /// Keep `text` as what's written and not sent to `thread` (empty: nothing is).
    pub(super) fn keep_draft(&mut self, thread: &ThreadId, text: String) {
        let changed = match self.drafts.get(thread) {
            Some(was) => *was != text,
            None => !text.is_empty(),
        };
        if !changed {
            return;
        }
        if let Source::Live(feed) = &self.source {
            feed.cmd(crate::live::Cmd::Draft(thread.clone(), text.clone(), false));
        }
        if text.is_empty() {
            self.drafts.remove(thread);
        } else {
            self.drafts.insert(thread.clone(), text);
        }
    }

    pub(super) fn set_mode(&mut self, event: mode::Event, tx: &mut Tx) {
        if let Some(mode::Effect::Focus) = mode::step(&mut self.mode, event) {
            self.focus(tx);
        }
    }

    /// The keyboard goes to what it's for.
    pub(super) fn focus(&self, tx: &mut Tx) {
        tx.focus(if self.writing_to().is_some() { "input" } else { "keys" }, false);
    }

    fn give_secret(&mut self, tx: &mut Tx) {
        let secret = std::mem::take(&mut self.input.text);
        self.leave_bar(tx);
        if let Source::Live(feed) = &self.source {
            feed.cmd(crate::live::Cmd::LoginSecret(secret));
        }
    }

    /// Send what's written to Shhh, or to somewhere new.
    fn ask(&mut self, tx: &mut Tx) {
        match compose::pasted_key(&self.input.text) {
            Some(compose::Pasted::Key { provider, name, key }) => {
                self.leave_bar(tx);
                return self.save_key(provider, name, key, tx);
            }
            Some(compose::Pasted::Unknown) => {
                // Left in the bar, unsent: the person adds whose it is in front.
                return self.warn("Whose key is that? Put claude, openai or gemini in front", tx);
            }
            None => {}
        }
        let Some(to) = self.writing_to().cloned() else { return };
        let said = self.input.text.trim().to_owned();
        self.leave_bar(tx);
        match &to {
            To::New { name, .. } => self.note(true, format!("To {name}: {said}")),
            _ => self.note(true, said.clone()),
        }
        let note = match &mut self.source {
            Source::Demo { answers, .. } => {
                if to == To::Shhh {
                    answers.push((tx.clock() + 0.9, demo::answer(&said)));
                    tx.wake_after(std::time::Duration::from_millis(900));
                }
                None
            }
            Source::Live(feed) => feed.send(&to, said),
        };
        if let Some(note) = note {
            self.note(false, note.into());
        }
        self.show_shhh(tx);
    }

    // ── Keys ─────────────────────────────────────────────────────────────────────────────

    /// A key while letters are commands. Returns whether it was one.
    pub(super) fn press_key(&mut self, ev: &KeyEvent, tx: &mut Tx) -> bool {
        if self.writing_to().is_some() || !matches!(self.island, Island::Open { .. }) {
            return false;
        }
        let Some(press) = mode::press(ev) else { return false };
        if tx.key_repeat() && !press.repeats() {
            return true;
        }
        self.on(Event::Key, tx);
        self.command(press, tx);
        true
    }

    /// Run a command: a key, or its hint clicked.
    pub(super) fn command(&mut self, press: Press, tx: &mut Tx) {
        // The list of keys stays while you try it with ?, and gets out of the way of anything else.
        if self.mode == Mode::Sheet && !matches!(press, Press::Sheet | Press::Escape | Press::Close) {
            self.set_mode(mode::Event::Stop, tx);
        }
        match press {
            Press::Move(by) => self.go_by(by, Ends::Stop, tx),
            Press::Cycle(by) => self.go_by(by, Ends::Round, tx),
            Press::In => self.go_in(tx),
            Press::Out => {
                self.go_out();
            }
            Press::Enter => self.enter(false, tx),
            Press::Spend => self.enter(true, tx),
            Press::Write => self.write(tx),
            Press::Ask => self.write_to(To::Shhh, "", tx),
            Press::Later => self.later(tx),
            Press::Archive => match self.page().map(|p| p.id.clone()) {
                // Turning a question down is how it leaves.
                Some(ItemId::Ask(id)) => self.answer(id, Answer::No, tx),
                _ => self.archive(tx),
            },
            Press::Undo => self.undo(tx),
            Press::Talk => self.on(Event::Talk, tx),
            Press::Close => self.on(Event::Fold, tx),
            Press::Sheet => self.set_mode(mode::Event::Sheet, tx),
            Press::Pick(n) => self.choose(n),
            Press::Escape => self.escape(tx),
        }
    }

    /// Pick the `n`th answer.
    pub(super) fn choose(&mut self, n: usize) {
        let options = self.page().and_then(|p| self.item(&p.id)).map_or(0, |it| it.options().len());
        if n < options {
            self.choice = n;
        }
    }

    /// Escape backs out one step at a time: the times for Later, the list of keys, a thread or
    /// the full page, then the island.
    fn escape(&mut self, tx: &mut Tx) {
        if matches!(self.acting, act::Acting::Picking { .. }) {
            self.act(act::Event::Cancel, tx);
        } else if self.mode == Mode::Sheet {
            self.set_mode(mode::Event::Sheet, tx);
        } else if !self.go_out() {
            self.on(Event::Fold, tx);
        }
    }

    /// A key while writing. Returns whether the bar shouldn't have it.
    pub(super) fn bar_key(&mut self, ev: &KeyEvent, tx: &mut Tx) -> bool {
        self.on(Event::Key, tx);
        if self.at_key(ev) {
            return true;
        }
        let listing = compose::menu(&self.input.text).is_some();
        if listing {
            if let Some(by) = crate::ctrl_np(ev) {
                self.move_sel(by as isize, tx);
                return true;
            }
            match ev.key {
                Key::Down => self.move_sel(1, tx),
                Key::Up => self.move_sel(-1, tx),
                Key::Tab => self.pick(self.sel, tx),
                Key::Escape => {
                    self.close_menu();
                }
                _ => return false,
            }
            return true;
        }
        match ev.key {
            Key::Escape if self.sign_in.secret_label().is_some() && self.writing_to() == Some(&To::Shhh) => self.cancel_sign_in(tx),
            Key::Escape => self.stop_writing(tx),
            _ => return false,
        }
        true
    }

    /// Sign an account in again from its alert.
    fn fix_alert(&mut self, id: &ItemId, tx: &mut Tx) {
        let spec = match self.item(id).as_deref() {
            Some(Item { kind: Kind::Alert { spec, .. }, .. }) => *spec,
            _ => return,
        };
        match spec {
            Some(spec) => self.start_sign_in(spec, tx),
            None => self.warn("Signing in needs your real accounts", tx),
        }
    }

    /// Keep an API key pasted into the bar: it's checked with the provider and saved to the
    /// keychain as that provider's AI account. It never shows in the conversation.
    fn save_key(&mut self, provider: &'static str, name: &'static str, key: String, tx: &mut Tx) {
        match &self.source {
            Source::Demo { .. } => self.note(false, format!("Saving a {name} key needs your real accounts: run without --demo.")),
            Source::Live(feed) => {
                feed.cmd(crate::live::Cmd::LoginKey(provider, key));
                let fx = sign_in::advance(&mut self.sign_in, sign_in::Event::Start { who: name });
                self.sign_in_effects(fx);
            }
        }
        self.show_shhh(tx);
    }
}
