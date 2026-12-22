//! What the bar can do besides send: `/` commands and `@` people, listed over it while you type,
//! and the commands themselves.

use rune::{Cursor, El, ScrollSpec, Tx, col, row, spacer, text};

use super::item::ItemId;
use super::look::{BODY, INK, LABEL, hover, key_cap, mark, muted, raised};
use super::{Event, Notch, Source, To};
use crate::directory::Entry;
use crate::connectors::{self, ConnectorSpec};
use crate::ui::icons::Brand;

#[derive(Clone, Copy, Debug)]
pub enum Command {
    Talk,
    Hold,
    CatchUp,
    Draft,
    /// Keep the conversation on screen away from every AI, or let it back.
    Private(bool),
    New,
    Connect(&'static ConnectorSpec),
    /// Talk with this one of [`crate::choices::VOICE_MODELS`].
    Voice(usize),
    /// Answer typed questions with this one of the feed's AI accounts.
    Ask(usize),
    /// Make the path after `/folder` the coding agents' working folder (or say what it is).
    Folder,
    /// Drop the browser out of the notch, going where `/browse` is followed by.
    Browse,
    BrowserSize(crate::browser::Size),
    CloseBrowser,
}

#[derive(Clone, Debug)]
pub enum Pick {
    Run(Command),
    /// Somewhere from the `@` list.
    Go(Entry),
    /// Out of a Discord server, back to everything.
    Back,
}

/// A row in the list over the bar.
pub struct Opt {
    pub label: String,
    pub sub: String,
    pub brand: Option<Brand>,
    pub pick: Pick,
}

/// Which list the text asks for: `/` at the start, or an `@word` at the end.
pub enum Menu<'a> {
    Slash(&'a str),
    At(&'a str),
}

pub fn menu(text: &str) -> Option<Menu<'_>> {
    if let Some(rest) = text.strip_prefix('/') {
        return Some(Menu::Slash(rest));
    }
    let at = text.rfind('@')?;
    let before_ok = text[..at].chars().next_back().is_none_or(char::is_whitespace);
    let rest = &text[at + 1..];
    (before_ok && !rest.contains(char::is_whitespace)).then_some(Menu::At(rest))
}

impl Notch {
    /// The rows the open list shows, filtered by what follows `/` or `@`.
    pub(super) fn options(&self) -> Vec<Opt> {
        let Some(menu) = menu(&self.input.text) else { return Vec::new() };
        match menu {
            Menu::Slash(_) if super::web::typed(&self.input.text).is_some() => self
                .web_options()
                .into_iter()
                .map(|(label, sub, cmd)| Opt { label, sub, brand: None, pick: Pick::Run(cmd) })
                .collect(),
            Menu::Slash(q) if q.starts_with("folder") => {
                let path = q["folder".len()..].trim();
                let (label, sub) = if path.is_empty() {
                    (format!("Folder: {}", crate::choices::folder().display()), "Coding agents work here. Type a path after /folder to change it.".to_owned())
                } else {
                    (format!("Work in {path}"), "Coding agents work in this folder from now on".to_owned())
                };
                vec![Opt { label, sub, brand: None, pick: Pick::Run(Command::Folder) }]
            }
            Menu::Slash(q) => {
                let q = q.to_lowercase();
                let hold = if self.hold == super::Hold::Holding { ("Resume", "Let new messages drop down again") } else { ("Hold", "New messages wait in the feed, quietly") };
                let talk = if self.talk.talking() { ("Hang up", "End the conversation") } else { ("Talk", "Talk out loud with Shhh") };
                let mut all = vec![
                    (talk.0.to_owned(), talk.1.to_owned(), None, Command::Talk),
                    (hold.0.to_owned(), hold.1.to_owned(), None, Command::Hold),
                    ("Catch up".into(), "Sum up what you haven't read".into(), None, Command::CatchUp),
                    ("Draft a reply".into(), "AI writes it, you send it".into(), None, Command::Draft),
                    ("New message".into(), "Pick who it goes to".into(), None, Command::New),
                ];
                all.extend(self.private_option());
                all.extend(self.web_options().into_iter().map(|(label, sub, cmd)| (label, sub, None, cmd)));
                all.extend(self.model_options());
                for spec in connectors::prompt_specs() {
                    all.push((format!("Connect {}", spec.name), spec.summary.to_owned(), Some(spec.brand), Command::Connect(spec)));
                }
                all.into_iter()
                    .filter(|(label, ..)| q.is_empty() || label.to_lowercase().contains(&q))
                    .map(|(label, sub, brand, cmd)| Opt { label, sub, brand, pick: Pick::Run(cmd) })
                    .collect()
            }
            Menu::At(q) => {
                let back = self.server_name().map(|name| Opt {
                    label: format!("‹ {name}"),
                    sub: "Back to everything".into(),
                    brand: None,
                    pick: Pick::Back,
                });
                let found = self.at_entries(q).into_iter().map(|e| Opt {
                    label: e.name.to_string(),
                    sub: e.sub.to_string(),
                    brand: Some(e.brand),
                    pick: Pick::Go(e.clone()),
                });
                found.chain(back).collect()
            }
        }
    }

    pub(super) fn move_sel(&mut self, by: isize, tx: &mut Tx) {
        let n = self.options().len();
        if n > 0 {
            self.sel = (self.sel % n).wrapping_add_signed(by + n as isize) % n;
            tx.scroll_into_view(format!("opt-{}", self.sel));
        }
    }

    pub(super) fn pick(&mut self, index: usize, tx: &mut Tx) {
        let Some(opt) = self.options().into_iter().nth(index) else { return };
        self.sel = 0;
        match opt.pick {
            Pick::Run(Command::Browse) => {
                let to = super::web::typed(&self.input.text).map(str::to_owned);
                self.input.replace_text("");
                self.browse(to, tx);
            }
            Pick::Run(Command::Folder) => {
                let path = self.input.text.trim_start_matches('/').get("folder".len()..).unwrap_or_default().trim().to_owned();
                self.input.replace_text("");
                self.pick_folder(&path, tx);
            }
            Pick::Run(cmd) => {
                self.input.replace_text("");
                self.run(cmd, tx);
            }
            Pick::Go(entry) => self.go(entry, tx),
            Pick::Back => {
                self.leave_server();
                tx.focus("input", false);
            }
        }
    }

    /// Escape on an open list: drop the `/command` or the `@word` being typed.
    pub(super) fn close_menu(&mut self) -> bool {
        if matches!(menu(&self.input.text), Some(Menu::At(_))) && self.leave_server() {
            return true;
        }
        let Some(menu) = menu(&self.input.text) else { return false };
        let kept = match menu {
            Menu::Slash(_) => String::new(),
            Menu::At(_) => self.input.text.rfind('@').map_or(String::new(), |at| self.input.text[..at].to_owned()),
        };
        self.input.replace_text(&kept);
        self.sel = 0;
        true
    }

    pub(super) fn run(&mut self, cmd: Command, tx: &mut Tx) {
        match cmd {
            // Hanging up goes through the island like the mic does.
            Command::Talk => {
                self.stop_writing(tx);
                self.on(if self.talk.talking() { Event::Hangup } else { Event::Talk }, tx);
            }
            Command::Hold => {
                self.hold = match self.hold {
                    super::Hold::Off => super::Hold::Holding,
                    super::Hold::Holding => super::Hold::Off,
                };
                let says = if self.hold == super::Hold::Holding { "Holding new messages" } else { "Hold is off" };
                self.stop_writing(tx);
                self.say(says, tx);
            }
            Command::CatchUp => {
                self.note(true, "Catch up".into());
                match &mut self.source {
                    Source::Demo { answers, .. } => {
                        answers.push((tx.clock() + 1.2, super::demo::CATCH_UP.into()));
                        tx.wake_after(std::time::Duration::from_millis(1200));
                    }
                    Source::Live(feed) => feed.cmd(crate::live::Cmd::CatchUp),
                }
                self.show_shhh(tx);
            }
            Command::Draft => match self.page().and_then(|p| Some((p.who.clone(), p.thread.clone()?))) {
                Some((name, thread)) => {
                    let text = match &self.source {
                        Source::Demo { .. } => super::demo::DEMO_DRAFT,
                        Source::Live(feed) => {
                            feed.cmd(crate::live::Cmd::AiDraft(thread.clone()));
                            ""
                        }
                    };
                    self.write_to(To::Person { name, thread }, text, tx);
                }
                None => {
                    self.stop_writing(tx);
                    self.warn("Select a conversation to draft a reply to first", tx);
                }
            },
            Command::Private(on) => {
                let Some(thread) = self.page().and_then(|p| p.thread.clone()) else { return };
                self.stop_writing(tx);
                self.set_private(&thread, on);
                self.say(if on { "Private: no AI reads this one" } else { "Not private anymore" }, tx);
            }
            Command::New => {
                self.input.replace_text("@");
                tx.focus("input", false);
            }
            Command::Connect(spec) => self.start_sign_in(spec, tx),
            Command::Voice(i) => self.pick_voice(i, tx),
            Command::Ask(i) => self.pick_ask(i, tx),
            Command::Folder => self.pick_folder("", tx),
            Command::Browse => self.browse(None, tx),
            Command::BrowserSize(size) => self.browser_size(size, tx),
            Command::CloseBrowser => self.close_browser(tx),
        }
    }

    /// Making the conversation on screen private, or not.
    fn private_option(&self) -> Option<(String, String, Option<Brand>, Command)> {
        let page = self.page()?;
        let it = self.item(&page.id)?;
        if !matches!(it.id, ItemId::Thread(_)) {
            return None;
        }
        Some(if it.private() {
            (format!("Make {} not private", page.who), "Shhh can read it and get replies ready again".into(), None, Command::Private(false))
        } else {
            (format!("Make {} private", page.who), "No AI reads it, and nothing is got ready for it".into(), None, Command::Private(true))
        })
    }

    fn set_private(&mut self, thread: &shhh_core::ThreadId, on: bool) {
        use super::item::Kind;
        if let Source::Live(feed) = &self.source {
            feed.cmd(crate::live::Cmd::Private(thread.clone(), on));
        }
        for it in self.items.iter_mut().filter(|it| it.thread.as_ref() == Some(thread)) {
            if let Kind::Conversation { private, .. } | Kind::Session { private, .. } = &mut it.kind {
                *private = on;
            }
            if on {
                it.prepared = None;
            }
        }
    }

    /// Open the `/` list on one of its commands.
    pub(super) fn open_menu(&mut self, command: &str, tx: &mut Tx) {
        self.input.replace_text(command);
        self.sel = 0;
        self.focus(tx);
    }

    /// The model pickers' rows: `/voice` lists voice models, `/ask` the AI accounts.
    fn model_options(&self) -> Vec<(String, String, Option<Brand>, Command)> {
        let (voice, ..) = crate::choices::voice();
        let mut all: Vec<_> = crate::choices::VOICE_MODELS
            .iter()
            .enumerate()
            .map(|(i, (model, name, _))| {
                let sub = if *model == voice { "Voice model, in use" } else { "Voice model for talking" };
                (format!("Voice: {name}"), sub.to_owned(), None, Command::Voice(i))
            })
            .collect();
        if let Source::Live(feed) = &self.source {
            let (answerers, current) = feed.answerers();
            for (i, (id, name, detail)) in answerers.iter().enumerate() {
                let sub = if current == Some(id) { format!("{detail} · answers now") } else { detail.clone() };
                all.push((format!("Ask {name}"), sub, None, Command::Ask(i)));
            }
        }
        all
    }

    /// The voice picker's label: the model `/talk` uses.
    pub(super) fn voice_chip(&self) -> String {
        format!("Voice: {}", crate::choices::voice().2)
    }

    /// The answer picker's label: who answers typed questions.
    pub(super) fn ask_chip(&self) -> String {
        let who = match &self.source {
            Source::Live(feed) => {
                let (answerers, current) = feed.answerers();
                answerers.iter().find(|(id, ..)| Some(id) == current).map(|(_, name, _)| name.clone())
            }
            Source::Demo { .. } => None,
        };
        format!("Ask: {}", who.as_deref().unwrap_or("none"))
    }

    /// `/folder <path>`: where coding agents work. With no path, says where that is now.
    fn pick_folder(&mut self, path: &str, tx: &mut Tx) {
        let note = match path {
            "" => format!("Coding agents work in {}.", crate::choices::folder().display()),
            path => match crate::choices::set_folder(path) {
                Ok(folder) => format!("Coding agents work in {} now.", folder.display()),
                Err(why) => why,
            },
        };
        self.note(false, note);
        self.show_shhh(tx);
    }

    fn pick_voice(&mut self, i: usize, tx: &mut Tx) {
        let Some((model, name, _)) = crate::choices::VOICE_MODELS.get(i) else { return };
        let mut choices = crate::choices::load();
        choices.voice = Some((*model).into());
        crate::choices::save(&choices);
        let when = if self.talk.talking() { "from your next conversation" } else { "when you talk" };
        self.note(false, format!("Shhh uses {name} {when}."));
        self.show_shhh(tx);
    }

    fn pick_ask(&mut self, i: usize, tx: &mut Tx) {
        let Source::Live(feed) = &mut self.source else { return };
        let Some((id, name, _)) = feed.answerers().0.get(i).cloned() else { return };
        feed.ask_with(id);
        self.note(false, format!("{name} answers what you type to Shhh now, in a new chat."));
        self.show_shhh(tx);
    }
}

/// The open list, in place of the item.
pub fn list(s: &Notch) -> El {
    let opts = s.options();
    let list = col().key("menu").role("listbox").label("Choose").w_full().grow(1.0).shrink().px(10.0).py(10.0).gap(2.0).scroll(ScrollSpec::default());
    if opts.is_empty() {
        return list.child(row().px(12.0).py(8.0).child(text("Nothing matches.").font(BODY).color(muted())));
    }
    let sel = s.sel % opts.len();
    opts.iter().enumerate().fold(list, |list, (i, opt)| {
        let item = row()
            .key(format!("opt-{i}"))
            .role("option")
            .label(opt.label.clone())
            .w_full()
            .h(38.0)
            .px(12.0)
            .gap(10.0)
            .center_y()
            .radius(10.0)
            .cursor(Cursor::Pointer)
            .child(mark(opt.brand.unwrap_or(Brand::Other), false))
            .child(text(opt.label.clone()).font(LABEL).color(INK).max_w(260.0).truncate())
            .child(text(opt.sub.clone()).font(BODY).color(muted()).shrink().truncate())
            .child(spacer())
            .on_press(move |s: &mut Notch, tx: &mut Tx| s.pick(i, tx));
        list.child(if i == sel { item.fill(raised()).child(key_cap("↵")) } else { item.hover_fill(hover()) })
    })
}

/// What an API key pasted on its own into the bar is for. A pasted key is saved, never
/// sent anywhere as a message.
pub enum Pasted {
    /// A key for this provider (`claude`, `openai`, `gemini`), named for people.
    Key { provider: &'static str, name: &'static str, key: String },
    /// It looks like a key, but its shape doesn't say whose.
    Unknown,
}

const PROVIDERS: [(&str, &str); 3] = [("claude", "Claude"), ("openai", "OpenAI"), ("gemini", "Gemini")];

/// Reads the bar as a pasted key: the key alone, told apart by its shape, or a service
/// name and the key (`gemini AQ.…`) when the shape doesn't say.
pub fn pasted_key(text: &str) -> Option<Pasted> {
    let mut words = text.split_whitespace();
    let (first, second, rest) = (words.next()?, words.next(), words.next());
    if rest.is_some() {
        return None;
    }
    if let Some(key) = second {
        let named = first.to_ascii_lowercase();
        let (provider, name) = PROVIDERS.into_iter().find(|(p, n)| named == *p || named == n.to_ascii_lowercase())?;
        return looks_like_key(key).then(|| Pasted::Key { provider, name, key: key.to_owned() });
    }
    if !looks_like_key(first) {
        return None;
    }
    let (provider, name) = if first.starts_with("sk-ant-") {
        PROVIDERS[0]
    } else if first.starts_with("sk-") {
        PROVIDERS[1]
    } else if first.starts_with("AIza") || first.starts_with("AQ.") {
        // AI Studio's older keys, and its newer authentication keys.
        PROVIDERS[2]
    } else {
        return Some(Pasted::Unknown);
    };
    Some(Pasted::Key { provider, name, key: first.to_owned() })
}

/// One long token of key characters, with letters and digits, that isn't a link or an address.
fn looks_like_key(t: &str) -> bool {
    t.len() >= 30
        && t.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
        && t.bytes().any(|b| b.is_ascii_digit())
        && t.bytes().any(|b| b.is_ascii_alphabetic())
}
