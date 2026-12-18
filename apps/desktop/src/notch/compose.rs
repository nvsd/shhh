//! What the composer can do besides send: `/` commands and `@` people, listed under it while
//! you type, and the commands themselves.

use rune::{Cursor, El, Tx, col, el, icon, row, text};
use shhh_core::{Channel, ThreadId};

use super::view::{BODY, INK, META, TITLE, hover, ink2, ink3, scrolling_list, well};
use super::{Event, Notch, ROW, Source, To};
use crate::connectors::{self, ConnectorSpec};
use crate::ui::icons::Brand;

/// Someone the composer can send to.
#[derive(Clone, Debug, PartialEq)]
pub struct Person {
    pub brand: Brand,
    pub name: String,
    /// Where: "Google Messages", "Discord · Rune".
    pub sub: String,
    pub thread: Option<ThreadId>,
}

#[derive(Clone, Copy, Debug)]
pub enum Command {
    Talk,
    Hold,
    CatchUp,
    Draft,
    New,
    Connect(&'static ConnectorSpec),
}

#[derive(Clone, Debug)]
pub enum Pick {
    Run(Command),
    To(Person),
}

/// A row in the list under the composer.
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

/// Sample people for the demo's `@` list.
pub fn sample_people() -> Vec<Person> {
    let p = |channel, name: &str, sub: &str| Person { brand: Brand::of(channel, ""), name: name.into(), sub: sub.into(), thread: None };
    vec![
        p(Channel::GoogleMessages, "Priya", "Google Messages"),
        p(Channel::GoogleMessages, "Jordan Ellis", "Google Messages"),
        p(Channel::Discord, "#help", "Discord · Rune"),
        p(Channel::Email, "GitHub", "Gmail"),
    ]
}

impl Notch {
    /// The rows the open list shows, filtered by what follows `/` or `@`.
    pub(super) fn options(&self) -> Vec<Opt> {
        let Some(menu) = menu(&self.input.text) else { return Vec::new() };
        match menu {
            Menu::Slash(q) => {
                let q = q.to_lowercase();
                let hold = if self.hold == super::Hold::Holding { ("Resume", "Let new messages drop down again") } else { ("Hold", "New messages wait in the inbox, quietly") };
                let talk = if self.talk.talking() { ("Hang up", "End the conversation") } else { ("Talk", "Talk with Shhh out loud (Gemini Live)") };
                let mut all = vec![
                    (talk.0.to_owned(), talk.1.to_owned(), None, Command::Talk),
                    (hold.0.to_owned(), hold.1.to_owned(), None, Command::Hold),
                    ("Catch up".into(), "Shhh sums up what you haven't read".into(), None, Command::CatchUp),
                    ("Draft a reply".into(), "Shhh writes it, you send it".into(), None, Command::Draft),
                    ("New message".into(), "Pick who it goes to".into(), None, Command::New),
                ];
                for spec in connectors::prompt_specs() {
                    all.push((format!("Connect {}", spec.name), spec.summary.to_owned(), Some(spec.brand), Command::Connect(spec)));
                }
                all.into_iter()
                    .filter(|(label, ..)| q.is_empty() || label.to_lowercase().contains(&q))
                    .map(|(label, sub, brand, cmd)| Opt { label, sub, brand, pick: Pick::Run(cmd) })
                    .collect()
            }
            Menu::At(q) => {
                let q = q.to_lowercase();
                self.people
                    .iter()
                    .filter(|p| q.is_empty() || p.name.to_lowercase().contains(&q) || p.sub.to_lowercase().contains(&q))
                    .map(|p| Opt { label: p.name.clone(), sub: p.sub.clone(), brand: Some(p.brand), pick: Pick::To(p.clone()) })
                    .collect()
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
            Pick::Run(cmd) => {
                self.input.replace_text("");
                self.run(cmd, tx);
            }
            Pick::To(person) => {
                let kept = self.input.text.rfind('@').map_or(String::new(), |at| self.input.text[..at].to_owned());
                self.input.replace_text(&kept);
                self.to = To::Person { name: person.name, thread: person.thread };
                tx.focus("input", false);
            }
        }
    }

    /// Escape on an open list: drop the `/command` or the `@word` being typed.
    pub(super) fn close_menu(&mut self) -> bool {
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
            Command::Talk if self.talk.talking() => self.on(Event::Escape, tx),
            Command::Talk => self.on(Event::Talk, tx),
            Command::Hold => {
                self.hold = match self.hold {
                    super::Hold::Off => super::Hold::Holding,
                    super::Hold::Holding => super::Hold::Off,
                };
                let says = if self.hold == super::Hold::Holding { "Holding. New messages wait in the inbox until you resume." } else { "Hold is off." };
                self.note(false, says.into());
                self.show(super::Drawer::Chat, tx);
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
                self.on(Event::Sent, tx);
            }
            Command::Draft => match &self.to {
                To::Person { thread, .. } => {
                    match (&mut self.source, thread) {
                        (Source::Demo { .. }, _) => self.input.replace_text(super::demo::DEMO_DRAFT),
                        (Source::Live(feed), Some(thread)) => feed.cmd(crate::live::Cmd::AiDraft(thread.clone())),
                        (Source::Live(_), None) => {}
                    }
                    tx.focus("input", false);
                }
                To::Shhh => {
                    self.note(false, "Pick who to reply to first: click a message in the inbox, or type @.".into());
                    self.show(super::Drawer::Chat, tx);
                }
            },
            Command::New => {
                self.input.replace_text("@");
                tx.focus("input", false);
            }
            Command::Connect(spec) => self.start_sign_in(spec, tx),
        }
    }
}

/// The open list, in place of the drawer.
pub fn list(s: &Notch) -> El {
    let opts = s.options();
    let mut list = scrolling_list("menu", opts.len());
    if opts.is_empty() {
        return list.child(row().h(ROW - 6.0).px(8.0).center_y().child(text("Nothing matches.").font(BODY).color(ink3())));
    }
    let sel = s.sel % opts.len();
    for (i, opt) in opts.iter().enumerate() {
        let lead = match opt.brand {
            Some(brand) => icon(brand.mark(), 16.0),
            None => icon(Brand::of(Channel::Ai, "").mark_mono(), 16.0).color(INK),
        };
        let item = row()
            .key(format!("opt-{i}"))
            .role("option")
            .label(opt.label.clone())
            .w_full()
            .h(ROW)
            .px(8.0)
            .gap(12.0)
            .center_y()
            .radius(14.0)
            .hover_fill(hover())
            .cursor(Cursor::Pointer)
            .child(el().size(32.0, 32.0).radius(16.0).center().fill(well()).child(lead))
            .child(
                col()
                    .grow(1.0)
                    .shrink()
                    .child(text(opt.label.clone()).font(TITLE).color(INK).truncate())
                    .child(text(opt.sub.clone()).font(BODY).color(ink2()).truncate()),
            )
            .child(text(if i == sel { "return" } else { "" }).font(META).color(ink3()))
            .on_press(move |s: &mut Notch, tx: &mut Tx| s.pick(i, tx));
        list = list.child(if i == sel { item.fill(well()) } else { item });
    }
    list
}
