//! Shhh's window: a sidebar of threads from every channel, and a panel for the open
//! conversation.
//!
//! `cargo run -p shhh-app` opens the window.
//! `cargo run -p shhh-app -- --snap target/shhh.png --scene discord --theme dark` renders headless.

#![forbid(unsafe_code)]

use rune::tok::{self, Theme, radius, type_};
use rune::{
    Align, AppSpec, Color, Cursor, Cx, El, ScrollSpec, TextEdit, Tx, col, el, hairline, memo, row,
    spacer, text, text_input,
};
use shhh_core::{Channel, Filter, Inbox, Thread, ThreadId, mock, now_unix, relative_label};

pub mod backend;
pub mod logs;
pub mod mcp;
pub mod mini;
pub mod ops;
pub mod sandbox;

pub const SIDEBAR_W: f32 = 340.0;

pub struct State {
    pub inbox: Inbox,
    pub filter: Filter,
    pub search: TextEdit,
    pub selected: Option<ThreadId>,
    pub draft: TextEdit,
    pub now: u64,
    pub error: Option<String>,
}

impl State {
    /// The app with sample data from every channel, timed relative to `now`.
    pub fn sample(now: u64) -> Self {
        let inbox = Inbox::new(mock::sources(now));
        let selected = inbox.threads().first().map(|t| t.id.clone());
        let mut s = State {
            inbox,
            filter: Filter::All,
            search: TextEdit::default(),
            selected: None,
            draft: TextEdit::default(),
            now,
            error: None,
        };
        if let Some(id) = selected {
            s.open(id);
        }
        s
    }

    pub fn visible(&self) -> Vec<&Thread> {
        self.inbox.visible(self.filter, &self.search.text)
    }

    pub fn current(&self) -> Option<&Thread> {
        self.selected.as_ref().and_then(|id| self.inbox.thread(id))
    }

    pub fn open(&mut self, id: ThreadId) {
        self.inbox.mark_read(&id);
        if self.selected.as_ref() != Some(&id) {
            self.draft.replace_text("");
        }
        self.selected = Some(id);
        self.error = None;
    }

    pub fn send(&mut self, tx: &mut Tx) {
        let Some(id) = self.selected.clone() else {
            return;
        };
        let body = self.draft.text.trim().to_owned();
        if body.is_empty() {
            return;
        }
        self.now = self.now.max(now_unix());
        match self.inbox.send(&id, &body, self.now) {
            Ok(()) => {
                self.draft.clear();
                self.error = None;
                tx.scroll_to_bottom("conversation/scroll");
            }
            Err(e) => self.error = Some(format!("Couldn't send: {e}")),
        }
    }
}

impl Default for State {
    fn default() -> Self {
        State::sample(now_unix())
    }
}

fn channel_color(c: Channel) -> Color {
    Color::srgb(c.color())
}

/// Round avatar with initials, and a small channel badge on its corner.
fn avatar(thread: &Thread, size: f32, t: &Theme) -> El {
    let c = channel_color(thread.channel);
    let badge = 16.0;
    let face = el()
        .size(size, size)
        .radius(size / 2.0)
        .fill(c.alpha(0.18))
        .center()
        .child(text(thread.initials()).font(type_::TITLE).color(c));
    let mark = el()
        .size(badge, badge)
        .radius(badge / 2.0)
        .fill(c)
        .border(2.0, t.bg)
        .center()
        .absolute(size - badge + 3.0, size - badge + 3.0)
        .child(
            text(thread.channel.glyph())
                .font(tok::TextStyle::new(7.5, 700.0))
                .color(Color::WHITE),
        );
    el().size(size, size).child(face).child(mark)
}

fn thread_row(thread: &Thread, selected: bool, now: u64, dark: bool) -> El {
    let id = thread.id.clone();
    let key = format!("thread/{}", id.as_str());
    let preview = thread.preview();
    let stamp = relative_label(thread.last_activity(), now);
    memo(
        key.clone(),
        (
            thread.title.as_str(),
            preview.as_str(),
            stamp.as_str(),
            thread.unread,
            thread.pinned,
            selected,
            dark,
        ),
        || {
            let t = tok::theme(dark);
            let accent = tok::accent(0, dark);
            let unread = thread.unread > 0;
            let title = text(thread.title.clone())
                .font(if unread {
                    type_::TITLE
                } else {
                    tok::TextStyle::new(13.0, 500.0)
                })
                .color(t.text)
                .grow(1.0)
                .shrink()
                .truncate();
            let time = text(if thread.pinned {
                format!("📌 {stamp}")
            } else {
                stamp.clone()
            })
            .font(type_::LABEL)
            .color(if unread { accent } else { t.text_secondary });
            let mut bottom = row().w_full().gap(8.0).center_y().child(
                text(preview.clone())
                    .font(type_::BODY)
                    .color(if unread { t.text } else { t.text_secondary })
                    .grow(1.0)
                    .shrink()
                    .truncate(),
            );
            if unread {
                bottom = bottom.child(
                    el().h(18.0)
                        .px(6.0)
                        .radius(9.0)
                        .fill(accent)
                        .center()
                        .child(
                            text(thread.unread.to_string())
                                .font(tok::TextStyle::new(11.0, 700.0))
                                .color(Color::WHITE),
                        ),
                );
            }
            row()
                .key(key.clone())
                .role("option")
                .label(format!("{} on {}", thread.title, thread.channel.name()))
                .focusable(true)
                .focus_selected(selected)
                .cursor(Cursor::Pointer)
                .w_full()
                .px(10.0)
                .py(10.0)
                .gap(12.0)
                .center_y()
                .radius(radius::LG)
                .fill(if selected {
                    accent.alpha(0.16)
                } else {
                    Color::TRANSPARENT
                })
                .hover_fill(if selected {
                    accent.alpha(0.20)
                } else {
                    t.hover
                })
                .press_fill(t.press)
                .on_press(move |s: &mut State| s.open(id.clone()))
                .child(avatar(thread, 40.0, &t))
                .child(
                    col()
                        .grow(1.0)
                        .shrink()
                        .gap(3.0)
                        .child(row().w_full().gap(8.0).center_y().child(title).child(time))
                        .child(bottom),
                )
        },
    )
}

fn chip(
    key: String,
    label: String,
    count: u32,
    active: bool,
    color: Option<Color>,
    t: &Theme,
    dark: bool,
) -> El {
    let accent = color.unwrap_or_else(|| tok::accent(0, dark));
    let mut chip = row()
        .key(key)
        .role("tab")
        .label(label.clone())
        .checked(active)
        .focusable(true)
        .cursor(Cursor::Pointer)
        .h(28.0)
        .px(10.0)
        .gap(6.0)
        .center_y()
        .radius(14.0)
        .fill(if active {
            accent.alpha(0.18)
        } else {
            t.control_off
        })
        .hover_fill(if active { accent.alpha(0.24) } else { t.hover })
        .border(
            1.0,
            if active {
                accent.alpha(0.6)
            } else {
                Color::TRANSPARENT
            },
        );
    if let Some(c) = color {
        chip = chip.child(el().size(8.0, 8.0).radius(4.0).fill(c));
    }
    chip = chip.child(text(label).font(type_::LABEL).color(if active {
        t.text
    } else {
        t.text_secondary
    }));
    if count > 0 {
        chip = chip.child(
            text(count.to_string())
                .font(type_::LABEL)
                .color(t.text_secondary),
        );
    }
    chip
}

fn filters(s: &State, t: &Theme, dark: bool) -> El {
    let mut chips = vec![
        chip(
            "filter/all".into(),
            "All".into(),
            0,
            s.filter == Filter::All,
            None,
            t,
            dark,
        )
        .on_press(|s: &mut State| s.filter = Filter::All),
        chip(
            "filter/unread".into(),
            "Unread".into(),
            s.inbox.unread_count(Filter::Unread),
            s.filter == Filter::Unread,
            None,
            t,
            dark,
        )
        .on_press(|s: &mut State| s.filter = Filter::Unread),
    ];
    for c in s.inbox.channels() {
        let f = Filter::Channel(c);
        chips.push(
            chip(
                format!("filter/{}", c.short_name().to_lowercase()),
                c.short_name().into(),
                s.inbox.unread_count(f),
                s.filter == f,
                Some(channel_color(c)),
                t,
                dark,
            )
            .on_press(move |s: &mut State| s.filter = if s.filter == f { Filter::All } else { f }),
        );
    }
    row()
        .key("filters")
        .role("tablist")
        .label("Filter threads")
        .w_full()
        .gap(6.0)
        .flex_wrap()
        .gaps(6.0, 6.0)
        .children(chips)
}

fn sidebar(s: &State, t: &Theme, dark: bool) -> El {
    let accent = tok::accent(0, dark);
    let header = row()
        .w_full()
        .center_y()
        .gap(8.0)
        .child(
            text("Shhh")
                .role("heading")
                .level(1)
                .font(tok::TextStyle::new(20.0, 700.0))
                .color(t.text),
        )
        .child(spacer())
        .child(
            text(match s.inbox.unread_count(Filter::All) {
                0 => "All caught up".to_owned(),
                n => format!("{n} unread"),
            })
            .font(type_::LABEL)
            .color(t.text_secondary),
        );
    let search = text_input(&s.search, type_::BODY)
        .key("search")
        .label("Search conversations")
        .placeholder("Search people, messages, channels", t.text_secondary)
        .color(t.text)
        .single_line()
        .align_y(Align::Center)
        .w_full()
        .h(36.0)
        .px(12.0)
        .radius(radius::LG)
        .fill(t.card)
        .border(1.0, t.card_border)
        .focus_border(accent)
        .on_edit(|s: &mut State| &mut s.search);

    let visible = s.visible();
    let list = if visible.is_empty() {
        col()
            .key("threads/empty")
            .w_full()
            .grow(1.0)
            .center()
            .child(
                text("No conversations match.")
                    .font(type_::BODY)
                    .color(t.text_secondary),
            )
    } else {
        let mut list = col()
            .key("threads")
            .role("listbox")
            .label("Conversations")
            .focus_group()
            .focus_follows()
            .w_full()
            .gap(2.0);
        for thread in visible {
            let selected = s.selected.as_ref() == Some(&thread.id);
            list = list.child(thread_row(thread, selected, s.now, dark));
        }
        col()
            .key("threads/scroll")
            .w_full()
            .grow(1.0)
            .min_h(0.0)
            .scroll(ScrollSpec {
                stick_bottom: false,
            })
            .scroll_edge_fade(12.0)
            .child(list)
    };

    col()
        .key("sidebar")
        .role("navigation")
        .label("Conversations")
        .w(SIDEBAR_W)
        .h_full()
        .min_h(0.0)
        .pt(18.0)
        .px(12.0)
        .pb(12.0)
        .gap(12.0)
        .fill(t.bg)
        .child(row().w_full().px(4.0).child(header))
        .child(search)
        .child(filters(s, t, dark))
        .child(list)
}

fn bubble(
    author: Option<&str>,
    body: &str,
    stamp: String,
    mine: bool,
    channel: Channel,
    t: &Theme,
    dark: bool,
) -> El {
    let fill = if mine { tok::accent(0, dark) } else { t.card };
    let ink = if mine { Color::WHITE } else { t.text };
    let mut inner = col()
        .gap(4.0)
        .max_w(520.0)
        .px(14.0)
        .py(10.0)
        .radius(18.0)
        .fill(fill);
    if !mine {
        inner = inner.border(1.0, t.card_border);
    }
    if let Some(a) = author {
        inner = inner.child(
            text(a.to_owned())
                .font(type_::LABEL)
                .color(channel_color(channel)),
        );
    }
    inner = inner.child(
        text(body.to_owned())
            .font(tok::TextStyle::new(14.0, 400.0))
            .color(ink)
            .wrap()
            .selectable(true),
    );
    let meta = text(stamp).font(type_::LABEL).color(t.text_secondary);
    let column = col().gap(3.0).shrink().child(inner).child(if mine {
        row().w_full().justify_end().child(meta)
    } else {
        meta.px(4.0)
    });
    if mine {
        row().w_full().justify_end().child(column)
    } else {
        row().w_full().child(column)
    }
}

fn conversation(s: &State, t: &Theme, dark: bool) -> El {
    let Some(thread) = s.current() else {
        return col()
            .key("conversation")
            .role("main")
            .grow(1.0)
            .shrink()
            .h_full()
            .center()
            .fill(t.card)
            .child(
                text("Pick a conversation")
                    .font(type_::TITLE)
                    .color(t.text_secondary),
            );
    };
    let accent = tok::accent(0, dark);
    let header = row()
        .key("conversation/header")
        .role("toolbar")
        .w_full()
        .h(68.0)
        .px(20.0)
        .gap(12.0)
        .center_y()
        .child(avatar(thread, 36.0, t))
        .child(
            col()
                .grow(1.0)
                .shrink()
                .gap(2.0)
                .child(
                    text(thread.title.clone())
                        .role("heading")
                        .level(2)
                        .font(tok::TextStyle::new(15.0, 600.0))
                        .color(t.text)
                        .truncate(),
                )
                .child(
                    text(format!("{} · {}", thread.channel.name(), thread.subtitle))
                        .font(type_::LABEL)
                        .color(t.text_secondary)
                        .truncate(),
                ),
        );

    // Name senders only where more than one other person talks (group texts, Discord channels,
    // email threads); in one-to-one threads the header already says who it is.
    let mut others: Vec<&str> = thread
        .messages
        .iter()
        .filter(|m| !m.from_me)
        .map(|m| m.author.as_str())
        .collect();
    others.sort_unstable();
    others.dedup();
    let group = others.len() > 1;
    let mut messages = col()
        .key("conversation/messages")
        .w_full()
        .gap(10.0)
        .px(24.0)
        .py(20.0);
    for (i, m) in thread.messages.iter().enumerate() {
        let prev = i.checked_sub(1).and_then(|p| thread.messages.get(p));
        let show_author =
            group && !m.from_me && prev.is_none_or(|p| p.from_me || p.author != m.author);
        messages = messages.child(
            bubble(
                show_author.then_some(m.author.as_str()),
                &m.body,
                relative_label(m.sent_at, s.now),
                m.from_me,
                thread.channel,
                t,
                dark,
            )
            .key(format!("msg/{}", m.id)),
        );
    }

    let can_send = !s.draft.text.trim().is_empty();
    let composer = text_input(&s.draft, tok::TextStyle::new(14.0, 400.0))
        .key("composer")
        .label(format!("Message {}", thread.title))
        .placeholder(
            format!("{} · {}", thread.channel.reply_hint(), thread.title),
            t.text_secondary,
        )
        .color(t.text)
        .single_line()
        .align_y(Align::Center)
        .grow(1.0)
        .shrink()
        .h(44.0)
        .px(16.0)
        .radius(22.0)
        .fill(t.bg)
        .border(1.0, t.card_border)
        .focus_border(accent)
        .on_edit(|s: &mut State| &mut s.draft)
        .on_submit(|s: &mut State, tx: &mut Tx| s.send(tx));
    let send = el()
        .key("send")
        .role("button")
        .label("Send")
        .disabled(!can_send)
        .focusable(true)
        .cursor(Cursor::Pointer)
        .h(44.0)
        .px(18.0)
        .radius(22.0)
        .center()
        .fill(if can_send { accent } else { t.control_off })
        .hover_fill(if can_send {
            accent.brightness(1.08)
        } else {
            t.control_off
        })
        .child(text("Send").font(type_::TITLE).color(if can_send {
            Color::WHITE
        } else {
            t.text_secondary
        }))
        .on_press(|s: &mut State, tx: &mut Tx| s.send(tx));
    let mut footer = col().w_full().px(20.0).pb(16.0).pt(10.0).gap(6.0);
    if let Some(err) = &s.error {
        footer = footer.child(
            text(err.clone())
                .role("alert")
                .font(type_::LABEL)
                .color(Color::srgb(0xEA4335)),
        );
    }
    footer = footer.child(
        row()
            .w_full()
            .gap(10.0)
            .center_y()
            .child(composer)
            .child(send),
    );

    col()
        .key("conversation")
        .role("main")
        .label(format!("Conversation with {}", thread.title))
        .grow(1.0)
        .shrink()
        .h_full()
        .min_h(0.0)
        .fill(t.card)
        .child(header)
        .child(hairline(t.separator).w_full())
        .child(
            col()
                .key("conversation/scroll")
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .scroll(ScrollSpec { stick_bottom: true })
                .scroll_edge_fade(16.0)
                .child(messages),
        )
        .child(footer)
}

pub fn view(s: &State, cx: &mut Cx<State>) -> El {
    let dark = cx.system_dark();
    let t = tok::theme(dark);
    row()
        .w_full()
        .h_full()
        .fill(t.bg)
        .child(sidebar(s, &t, dark))
        .child(el().w(1.0).h_full().fill(t.separator))
        .child(conversation(s, &t, dark))
}

fn select_channel(s: &mut State, c: Channel) {
    s.filter = Filter::Channel(c);
    if let Some(id) = s.visible().first().map(|t| t.id.clone()) {
        s.open(id);
    }
}

pub fn app_spec() -> AppSpec<State> {
    AppSpec {
        scenes: &[
            ("discord", |s| select_channel(s, Channel::Discord)),
            ("email", |s| select_channel(s, Channel::Email)),
            ("ai", |s| select_channel(s, Channel::Ai)),
            ("unread", |s| s.filter = Filter::Unread),
            ("search", |s| s.search.replace_text("invoice")),
            ("draft", |s| s.draft.replace_text("See you at 7!")),
        ],
        ..AppSpec::new("Shhh", (1100.0, 720.0), State::default, view)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rune::{Env, Runtime};

    const NOW: u64 = 1_800_000_000;

    fn runtime() -> Runtime<State> {
        let env = Env {
            system_dark: true,
            scale: 1.0,
        };
        let mut rt = Runtime::new(State::sample(NOW), view, (1100.0, 720.0), env);
        rt.frame(0.0);
        rt
    }

    fn click(rt: &mut Runtime<State>, key: &str) {
        let (x, y) = rt.find(key).unwrap_or_else(|| panic!("{key} is on screen"));
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        for _ in 0..4 {
            rt.frame(1.0 / 60.0);
        }
    }

    #[test]
    fn sidebar_lists_threads_from_every_channel_and_opens_the_first() {
        let rt = runtime();
        for id in [
            "gm-jordan",
            "fi-pharmacy",
            "dc-rust",
            "em-invoice",
            "ai-claude",
        ] {
            assert!(rt.find(&format!("thread/{id}")).is_some(), "{id} is listed");
        }
        assert_eq!(
            rt.state.selected.as_ref().map(ThreadId::as_str),
            Some("gm-jordan")
        );
    }

    #[test]
    fn clicking_a_thread_opens_it_and_marks_it_read() {
        let mut rt = runtime();
        assert!(
            rt.state
                .inbox
                .thread(&ThreadId("em-invoice".into()))
                .unwrap()
                .unread
                > 0
        );
        click(&mut rt, "thread/em-invoice");
        assert_eq!(
            rt.state.selected.as_ref().map(ThreadId::as_str),
            Some("em-invoice")
        );
        assert_eq!(
            rt.state
                .inbox
                .thread(&ThreadId("em-invoice".into()))
                .unwrap()
                .unread,
            0
        );
        assert!(
            rt.find("msg/em-invoice-0").is_some(),
            "the email shows in the conversation panel"
        );
    }

    #[test]
    fn channel_chip_filters_the_sidebar() {
        let mut rt = runtime();
        click(&mut rt, "filter/discord");
        assert_eq!(rt.state.filter, Filter::Channel(Channel::Discord));
        assert!(rt.find("thread/dc-rust").is_some());
        assert!(rt.find("thread/gm-jordan").is_none());
        click(&mut rt, "filter/discord");
        assert_eq!(
            rt.state.filter,
            Filter::All,
            "pressing the active chip clears it"
        );
    }

    #[test]
    fn send_appends_to_the_open_thread() {
        let mut rt = runtime();
        click(&mut rt, "thread/dc-alex");
        let before = rt.state.current().unwrap().messages.len();
        rt.update(|s, _| s.draft.replace_text("omw"));
        rt.frame(1.0 / 60.0);
        click(&mut rt, "send");
        let thread = rt.state.current().unwrap();
        assert_eq!(thread.messages.len(), before + 1);
        assert_eq!(thread.last().unwrap().body, "omw");
        assert!(thread.last().unwrap().from_me);
        assert!(rt.state.draft.text.is_empty());
    }
}
