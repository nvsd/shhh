//! The 13 shared components from the design canvas, one function each: Icon, Channel, Button,
//! Option, Row, ListHeader, Notice, HoldBar, InboxList, ConvHeader, Message, Thread, Composer.
//!
//! Every screen is built from these, so perfecting one perfects every place it appears. Sizes,
//! weights and colours are the canvas's; see `tokens.css` there and `theme.rs` here.

use rune::{Align, Color, Cursor, El, Span, Tx, col, el, icon as rune_icon, rich, row, spacer, text, text_input};
use shhh_core::{Channel, MessageStatus, ThreadId};

use super::icons::{Glyph, mark};
use super::theme::{Theme, ty};
use super::time;
use crate::State;
use crate::model::{Action, Convo, Msg, MsgKind};

// ── Icon ────────────────────────────────────────────────────────────────────────────────────

/// A Lucide glyph, 16 px for actions or 12 px inside a line of text.
pub fn icon(g: Glyph, size: f32, color: Color) -> El {
    rune_icon(g.icon(size > 12.0), size).color(color)
}

// ── Channel ─────────────────────────────────────────────────────────────────────────────────

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    /// The channel's own colour.
    Color,
    /// Muted rows: ink3.
    Muted,
    Ink,
}

/// A channel's mark in its colour (or muted), with its name for assistive technology.
pub fn channel(c: Channel, tone: Tone, size: f32, t: &Theme) -> El {
    let color = match tone {
        Tone::Color => t.channel(c),
        Tone::Muted => t.ink3,
        Tone::Ink => t.ink,
    };
    rune_icon(mark(c), size).color(color).role("img").label(c.name())
}

// ── Small shared pieces ─────────────────────────────────────────────────────────────────────

/// A keyboard shortcut in a hairline box: ⌘K, esc, ↵.
pub fn key_chip(label: &str, t: &Theme) -> El {
    el().h(18.0)
        .min_w(20.0)
        .px(5.0)
        .radius(4.0)
        .border(1.0, t.line)
        .center()
        .child(text(label.to_owned()).font(ty::KEY).color(t.ink2))
}

/// A 28 px square icon button, 16 px glyph, ink2 at rest.
pub fn icon_button(key: impl Into<String>, label: &str, g: Glyph, color: Color, t: &Theme) -> El {
    el().key(key.into())
        .role("button")
        .label(label.to_owned())
        .help(label.to_owned())
        .focusable(true)
        .cursor(Cursor::Pointer)
        .size(28.0, 28.0)
        .radius(6.0)
        .center()
        .hover_fill(t.hov)
        .press_fill(t.rise)
        .focus_ring(2.0, 0.0, t.sig)
        .child(icon(g, 16.0, color))
}

/// A text link-button in signal colour: "Sign in again", "Retry".
pub fn link(key: impl Into<String>, label: &str, font: rune::tok::TextStyle, color: Color, t: &Theme) -> El {
    el().key(key.into())
        .role("button")
        .label(label.to_owned())
        .focusable(true)
        .cursor(Cursor::Pointer)
        .radius(4.0)
        .focus_ring(2.0, 2.0, t.sig)
        .child(text(label.to_owned()).font(font).color(color).group_color(color.brightness(1.12)))
        .hover_group()
}

/// A 32×20 switch.
pub fn switch(key: impl Into<String>, label: &str, on: bool, t: &Theme) -> El {
    el().key(key.into())
        .role("switch")
        .label(label.to_owned())
        .checked(on)
        .focusable(true)
        .cursor(Cursor::Pointer)
        .size(32.0, 20.0)
        .radius(10.0)
        .fill(if on { t.sig } else { t.line })
        .focus_ring(2.0, 2.0, t.sig)
        .child(
            el().size(16.0, 16.0)
                .radius(8.0)
                .fill(if on { t.on_sig } else { t.ink2 })
                .absolute(if on { 14.0 } else { 2.0 }, 2.0),
        )
}

/// The overlay card: palette, settings, sheets.
pub fn card(t: &Theme) -> El {
    col().fill(t.over).border(1.0, t.line).radius(12.0).shadow(24.0, 60.0, t.shadow).clip_rounded(12.0)
}

/// Three signal dots: something is in progress.
pub fn waiting_dots(t: &Theme) -> El {
    row().gap(4.0).center_y().children(
        [1.0, 0.6, 0.3].map(|o| el().size(4.0, 4.0).radius(2.0).fill(t.sig.alpha(o))),
    )
}

// ── Button ──────────────────────────────────────────────────────────────────────────────────

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Primary,
    Secondary,
    Danger,
}

/// A 32 px button: primary (ink on ground), secondary (hairline) or danger (red).
pub fn button(key: impl Into<String>, label: &str, kind: Kind, t: &Theme) -> El {
    let (bg, fg) = match kind {
        Kind::Primary => (t.ink, t.bg),
        Kind::Danger => (t.bad, t.bg),
        Kind::Secondary => (Color::TRANSPARENT, t.ink),
    };
    let mut b = el()
        .key(key.into())
        .role("button")
        .label(label.to_owned())
        .focusable(true)
        .cursor(Cursor::Pointer)
        .h(32.0)
        .px(14.0)
        .radius(8.0)
        .center()
        .fill(bg)
        .focus_ring(2.0, 2.0, t.sig)
        .child(text(label.to_owned()).font(ty::UI_500).color(fg));
    b = match kind {
        Kind::Secondary => b.border(1.0, t.line).hover_fill(t.hov).press_fill(t.rise),
        _ => b.hover_brightness(1.08).press_brightness(0.94),
    };
    b
}

// ── Option ──────────────────────────────────────────────────────────────────────────────────

/// One choice in a list: the scope control, the palette.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct OptionItem {
    pub label: String,
    pub channel: Option<Channel>,
    pub glyph: Option<Glyph>,
    pub count: String,
    pub sub: String,
    pub key: String,
    pub selected: bool,
    pub tall: bool,
    pub indent: bool,
}

pub fn option(key: impl Into<String>, it: &OptionItem, t: &Theme) -> El {
    let mut r = row()
        .key(key.into())
        .role("option")
        .label(it.label.clone())
        .checked(it.selected)
        .focusable(true)
        .cursor(Cursor::Pointer)
        .w_full()
        .h(if it.tall { 36.0 } else { 32.0 })
        .pl(if it.indent { 36.0 } else { 10.0 })
        .pr(10.0)
        .gap(10.0)
        .center_y()
        .radius(6.0)
        .fill(if it.selected { t.osel } else { Color::TRANSPARENT })
        .hover_fill(t.osel);
    if let Some(c) = it.channel {
        r = r.child(channel(c, Tone::Color, 16.0, t));
    }
    if let Some(g) = it.glyph {
        r = r.child(icon(g, 16.0, t.ink3));
    }
    r = r.child(
        text(it.label.clone())
            .font(if it.selected { ty::UI_600 } else { ty::UI })
            .color(if it.indent { t.ink2 } else { t.ink })
            .shrink()
            .truncate(),
    );
    if !it.count.is_empty() {
        r = r.child(text(it.count.clone()).font(ty::META_600.features("'tnum' 1")).color(t.sig));
    }
    if !it.sub.is_empty() {
        r = r.child(text(it.sub.clone()).font(ty::META_NUM).color(t.ink3).shrink().truncate());
    }
    r = r.child(spacer());
    if !it.key.is_empty() {
        r = r.child(key_chip(&it.key, t));
    }
    r
}

/// A small group label above options or rows: "Recent", "Conversations".
pub fn group_label(label: &str, t: &Theme) -> El {
    el().w_full().pt(10.0).pb(4.0).px(10.0).child(text(label.to_owned()).font(ty::META_500).color(t.ink3))
}

// ── Row ─────────────────────────────────────────────────────────────────────────────────────

/// What a conversation row shows.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RowItem {
    pub id: Option<ThreadId>,
    pub name: String,
    pub channel: Option<Channel>,
    /// The mailbox label, only when the channel has several accounts.
    pub account: String,
    pub pinned: bool,
    pub muted: bool,
    pub failed: bool,
    pub draft: bool,
    pub time: String,
    pub who: String,
    pub subject: String,
    pub preview: String,
    /// A search match inside the preview: the text before it, the match, the text after.
    pub hit: Option<(String, String, String)>,
    pub unread: u32,
    /// Unread without a count (email).
    pub dot: bool,
    pub selected: bool,
}

impl RowItem {
    pub fn from_convo(c: &Convo, now: u64, account: &str, selected: bool) -> RowItem {
        let draft = c.draft.is_some();
        RowItem {
            id: Some(c.id.clone()),
            name: c.title.clone(),
            channel: Some(c.channel),
            account: account.to_owned(),
            pinned: c.pinned,
            muted: c.muted,
            failed: c.failed,
            draft,
            time: time::age(c.last_activity, now),
            who: if draft || c.failed {
                String::new()
            } else if c.preview_from_me {
                "You".into()
            } else {
                c.preview_who.clone()
            },
            subject: c.subject.clone(),
            preview: c.draft.clone().unwrap_or_else(|| c.preview.clone()).split_whitespace().collect::<Vec<_>>().join(" "),
            hit: None,
            unread: if c.is_email() { 0 } else { c.unread },
            dot: c.is_email() && c.unread > 0,
            selected,
        }
    }

    fn hot(&self) -> bool {
        (self.unread > 0 || self.dot) && !self.muted
    }

    /// The row as one sentence, for screen readers: who, which channel, unread, preview, time.
    pub fn sentence(&self) -> String {
        let mut s = self.name.clone();
        if let Some(c) = self.channel {
            s.push_str(&format!(", {}", c.name()));
        }
        if self.unread > 0 {
            s.push_str(&format!(", {} unread", self.unread));
        } else if self.dot {
            s.push_str(", unread");
        }
        if self.pinned {
            s.push_str(", pinned");
        }
        if self.muted {
            s.push_str(", muted");
        }
        if self.failed {
            s.push_str(", not sent");
        }
        s.push_str(&format!(", {}{}, {}", if self.draft { "draft: " } else { "" }, self.preview, self.time));
        s
    }
}

/// A conversation in the list: mark, name, state marks and age on one line; the preview and the
/// unread count on the next. Pin, mute, mark unread and archive appear on hover or focus.
pub fn row_view(it: &RowItem, key: String, t: &Theme) -> El {
    let hot = it.hot();
    let mark_tone = if it.muted { Tone::Muted } else { Tone::Color };
    let mut line1 = row().w_full().h(20.0).gap(6.0).center_y().child(
        text(it.name.clone())
            .font(if hot { ty::UI_600 } else { ty::UI_500 })
            .color(if it.muted { t.ink2 } else { t.ink })
            .shrink()
            .truncate(),
    );
    if !it.account.is_empty() {
        line1 = line1.child(text(it.account.clone()).font(ty::META).color(t.ink3));
    }
    if it.pinned {
        line1 = line1.child(icon(Glyph::Pin, 12.0, t.ink3).role("img").label("Pinned"));
    }
    if it.muted {
        line1 = line1.child(icon(Glyph::Mute, 12.0, t.ink3).role("img").label("Muted"));
    }
    if it.failed {
        line1 = line1.child(icon(Glyph::Alert, 12.0, t.bad).role("img").label("Not sent"));
    }
    line1 = line1.child(spacer());
    if !it.time.is_empty() {
        line1 = line1.child(
            text(it.time.clone())
                .font(if hot { ty::META_NUM_500 } else { ty::META_NUM })
                .color(if hot { t.sig } else { t.ink3 })
                .group_opacity(1.0, if it.id.is_some() { 0.0 } else { 1.0 }),
        );
    }

    // The preview: "Not sent · " or "Draft: ", the subject, who, then the snippet with any match.
    let mut content = String::new();
    let mut spans: Vec<Span> = Vec::new();
    let base = if hot {
        t.ink
    } else if it.muted {
        t.ink3
    } else {
        t.ink2
    };
    let push = |content: &mut String, spans: &mut Vec<Span>, s: &str, f: &dyn Fn(Span) -> Span| {
        let start = content.len();
        content.push_str(s);
        spans.push(f(Span::new(start, content.len())));
    };
    if it.failed {
        push(&mut content, &mut spans, "Not sent · ", &|s| s.weight(500.0).color(t.bad));
    } else if it.draft {
        push(&mut content, &mut spans, "Draft: ", &|s| s.weight(500.0).color(t.sig));
    }
    if !it.subject.is_empty() {
        push(&mut content, &mut spans, &format!("{}  ", it.subject), &|s| s.weight(500.0).color(base));
    }
    let snippet = if it.subject.is_empty() { base } else if hot { t.ink2 } else { t.ink3 };
    let who = if it.who.is_empty() { String::new() } else { format!("{}: ", it.who) };
    match &it.hit {
        Some((pre, hit, post)) => {
            push(&mut content, &mut spans, &format!("{who}{pre}"), &|s| s.color(snippet));
            push(&mut content, &mut spans, hit, &|s| s.weight(600.0).color(t.ink));
            push(&mut content, &mut spans, post, &|s| s.color(snippet));
        }
        None => push(&mut content, &mut spans, &format!("{who}{}", it.preview), &|s| s.color(snippet)),
    }
    let mut line2 = row()
        .w_full()
        .h(18.0)
        .gap(8.0)
        .center_y()
        .child(rich(content, spans).font(ty::SM).color(base).max_lines(1).truncate().grow(1.0).shrink());
    if hot && it.unread > 0 {
        line2 = line2.child(
            el().h(18.0)
                .min_w(18.0)
                .px(5.0)
                .radius(9.0)
                .fill(t.sig)
                .center()
                .child(text(it.unread.to_string()).font(ty::COUNT).color(t.on_sig)),
        );
    } else if hot && it.dot {
        line2 = line2.child(el().size(18.0, 18.0).center().role("img").label("Unread").child(el().size(8.0, 8.0).radius(4.0).fill(t.sig)));
    } else if it.muted && it.unread > 0 {
        line2 = line2.child(el().min_w(18.0).center().child(text(it.unread.to_string()).font(ty::META_NUM).color(t.ink3)));
    }

    let body = row()
        .w_full()
        .px(12.0)
        .py(10.0)
        .gap(12.0)
        .child(
            el().h(20.0)
                .center_y()
                .child(match it.channel {
                    Some(c) => channel(c, mark_tone, 16.0, t),
                    None => el().size(16.0, 16.0),
                }),
        )
        .child(col().grow(1.0).shrink().min_w(0.0).gap(2.0).child(line1).child(line2));

    let mut r = el()
        .key(key)
        .role("option")
        .label(it.sentence())
        .checked(it.selected)
        .focus_selected(it.selected)
        .focusable(true)
        .cursor(Cursor::Pointer)
        .w_full()
        .radius(8.0)
        .fill(if it.selected { t.rise } else { Color::TRANSPARENT })
        .hover_fill(if it.selected { t.rise } else { t.hov })
        .focus_ring(2.0, -2.0, t.sig)
        .hover_group()
        .child(body);

    if let Some(id) = &it.id {
        let actions = [
            (Glyph::Pin, if it.pinned { "Unpin" } else { "Pin" }, Action::Pin),
            (Glyph::Mute, if it.muted { "Unmute" } else { "Mute" }, Action::Mute),
            (Glyph::Unread, "Mark unread", Action::MarkUnread),
            (Glyph::Archive, "Archive", Action::Archive),
        ];
        let mut bar = row().gap(0.0).center_y().right_frac(0.0).top_frac(0.0).mt(6.0).mr(6.0).group_opacity(0.0, 1.0);
        for (g, label, action) in actions {
            let id = id.clone();
            bar = bar.child(
                icon_button(format!("{}/act/{:?}", id.as_str(), action), label, g, t.ink2, t)
                    .fill(if it.selected { t.rise } else { t.hov })
                    .on_press(move |s: &mut State, tx: &mut Tx| s.act(&id, action, tx)),
            );
        }
        r = r.child(bar);
    }
    r
}

// ── ListHeader ──────────────────────────────────────────────────────────────────────────────

/// The list's one line: the scope control (title, unread count, chevron) and search. While
/// searching it becomes the search field.
pub fn list_header(s: &State, title: &str, count: u32, lead: f32, t: &Theme) -> El {
    let r = row().key("list/header").w_full().h(56.0).pl(if lead > 0.0 { lead + 12.0 } else { 20.0 }).pr(14.0).gap(8.0).center_y();
    if s.searching {
        let field = text_input(&s.search, ty::UI)
            .key("search")
            .label("Search every conversation")
            .placeholder("Search every conversation", t.ink3)
            .color(t.ink)
            .caret_color(t.sig)
            .single_line()
            .align_y(Align::Center)
            .grow(1.0)
            .shrink()
            .on_edit(|s: &mut State| &mut s.search)
            .on_input_change(|s: &mut State, tx: &mut Tx| s.search_changed(tx));
        return r.child(
            row()
                .grow(1.0)
                .h(36.0)
                .ml(-8.0)
                .pl(10.0)
                .pr(8.0)
                .gap(8.0)
                .center_y()
                .radius(8.0)
                .fill(t.rise)
                .child(icon(Glyph::Search, 16.0, t.ink3))
                .child(field)
                .child(key_chip("esc", t)),
        );
    }
    let mut scope = row()
        .key("scope")
        .role("button")
        .label(format!("Showing {title}. Change what the list shows"))
        .focusable(true)
        .cursor(Cursor::Pointer)
        .h(28.0)
        .gap(8.0)
        .center_y()
        .radius(6.0)
        .focus_ring(2.0, 2.0, t.sig)
        .on_press(|s: &mut State| s.scope_open = !s.scope_open)
        .child(text(title.to_owned()).role("heading").level(1).font(ty::TITLE).color(t.ink));
    if count > 0 {
        scope = scope.child(text(count.to_string()).font(ty::SM_NUM_600).color(t.sig));
    }
    scope = scope.child(icon(Glyph::Chevron, 12.0, t.ink3));
    r.child(scope).child(spacer()).child(
        icon_button("search/open", "Search", Glyph::Search, t.ink2, t)
            .on_press(|s: &mut State, tx: &mut Tx| s.open_search(tx)),
    )
}

// ── Notice ──────────────────────────────────────────────────────────────────────────────────

/// One line at the top of the list while something is true: an account alert (red icon, ink
/// text, one action) or information (ink3, no icon).
#[derive(Clone, Debug, PartialEq)]
pub struct NoticeItem {
    pub key: String,
    pub alert: bool,
    pub text: String,
    pub action: Option<String>,
    pub dismiss: bool,
}

pub fn notice(it: &NoticeItem, t: &Theme) -> El {
    let mut body = row().grow(1.0).shrink().min_w(0.0).gap(4.0).flex_wrap();
    if !it.text.is_empty() {
        body = body.child(text(it.text.clone()).font(ty::SM).color(if it.alert { t.ink } else { t.ink3 }).wrap());
    }
    if let Some(a) = &it.action {
        let key = it.key.clone();
        body = body.child(
            link(format!("notice/{}/act", it.key), a, ty::SM_500, t.sig, t)
                .on_press(move |s: &mut State, tx: &mut Tx| s.notice_action(&key, tx)),
        );
    }
    let mut r = row()
        .key(format!("notice/{}", it.key))
        .role(if it.alert { "alert" } else { "status" })
        .w_full()
        .pt(8.0)
        .pb(8.0)
        .pl(12.0)
        .pr(6.0)
        .gap(12.0)
        .items_start()
        .child(
            el().size(16.0, 18.0)
                .center_y()
                .child(if it.alert { icon(Glyph::Alert, 16.0, t.bad) } else { el() }),
        )
        .child(body);
    if it.dismiss {
        let key = it.key.clone();
        r = r.child(
            el().my(-5.0).child(
                icon_button(format!("notice/{}/x", it.key), "Dismiss", Glyph::X, t.ink3, t)
                    .on_press(move |s: &mut State| s.dismiss_notice(&key)),
            ),
        );
    }
    r
}

// ── HoldBar ─────────────────────────────────────────────────────────────────────────────────

/// The one permanent status Shhh ever shows: notifications are held.
pub fn hold_bar(label: &str, t: &Theme) -> El {
    row()
        .key("hold")
        .role("status")
        .label(label.to_owned())
        .w_full()
        .h(44.0)
        .pl(20.0)
        .pr(14.0)
        .gap(12.0)
        .center_y()
        .border_sides([1.0, 0.0, 0.0, 0.0], t.line)
        .cursor(Cursor::Pointer)
        .on_press(|s: &mut State| s.hold = None)
        .child(icon(Glyph::Hold, 16.0, t.ink2))
        .child(text(label.to_owned()).font(ty::SM_NUM).color(t.ink2).grow(1.0).shrink().truncate())
        .child(key_chip("⌘⇧H", t))
}

// ── InboxList ───────────────────────────────────────────────────────────────────────────────

/// An entry in the list body: a group label, or a row.
#[allow(clippy::large_enum_variant)]
pub enum ListEntry {
    Group(String),
    Row(RowItem),
}

/// An empty state: a Newsreader sentence, an optional line under it and an optional action.
pub struct Empty {
    pub big: String,
    pub sub: String,
    pub action: Option<&'static str>,
}

/// The whole list region: header, notices, rows (or an empty state), and the hold bar.
pub fn inbox_list(
    s: &State,
    title: &str,
    count: u32,
    notices: &[NoticeItem],
    entries: Vec<ListEntry>,
    empty: Option<Empty>,
    lead: f32,
    t: &Theme,
) -> El {
    let mut c = col().key("list").role("navigation").label("Conversations").w_full().h_full().min_h(0.0);
    c = c.child(list_header(s, title, count, lead, t));
    if !notices.is_empty() {
        let mut n = col().key("notices").w_full().px(8.0).pb(8.0);
        for it in notices {
            n = n.child(notice(it, t));
        }
        c = c.child(n);
    }
    let mut body = col()
        .key("rows")
        .role("listbox")
        .label("Conversations")
        .focus_group()
        .w_full()
        .px(8.0)
        .pb(8.0)
        .gap(2.0);
    if let Some(e) = &empty {
        let mut box_ = col().key("list/empty").w_full().pt(48.0).px(12.0).gap(8.0).items_start();
        box_ = box_.child(text(e.big.clone()).font(ty::EMPTY).color(t.ink).wrap());
        if !e.sub.is_empty() {
            box_ = box_.child(text(e.sub.clone()).font(ty::SM).color(t.ink3).wrap());
        }
        if let Some(a) = e.action {
            box_ = box_.child(
                row()
                    .gap(8.0)
                    .center_y()
                    .child(
                        link("empty/action", a, ty::SM_500, t.sig, t)
                            .on_press(|s: &mut State, tx: &mut Tx| s.open_palette(true, tx)),
                    )
                    .child(key_chip("⌘N", t)),
            );
        }
        body = body.child(box_);
    } else {
        for e in entries {
            body = body.child(match e {
                ListEntry::Group(g) => el().w_full().pt(12.0).px(12.0).pb(4.0).child(text(g).font(ty::META_500).color(t.ink3)),
                ListEntry::Row(r) => {
                    let key = match &r.id {
                        Some(id) => format!("row/{}", id.as_str()),
                        None => format!("row/{}", r.name),
                    };
                    let id = r.id.clone();
                    let mut v = row_view(&r, key, t);
                    if let Some(id) = id {
                        v = v.on_press(move |s: &mut State, tx: &mut Tx| s.open(id.clone(), tx));
                    }
                    v
                }
            });
        }
    }
    c = c.child(
        col()
            .key("rows/scroll")
            .w_full()
            .grow(1.0)
            .min_h(0.0)
            .scroll(rune::ScrollSpec { stick_bottom: false })
            .scroll_edge_fade(12.0)
            .child(body),
    );
    if let Some(h) = &s.hold {
        c = c.child(hold_bar(h, t));
    }
    c
}

// ── ConvHeader ──────────────────────────────────────────────────────────────────────────────

/// What the conversation header shows.
pub struct HeadItem {
    pub title: String,
    pub channel: Channel,
    pub meta: String,
    pub back: bool,
    /// Ask AI, pin, mute, archive, open in the original app.
    pub actions: bool,
    pub ai: bool,
    pub pinned: bool,
    pub muted: bool,
    /// Room for the macOS window controls when the header is the window's top-left.
    pub lead: f32,
}

/// One 56 px line: channel mark, title, and where (channel, account, handle). Actions show on
/// hover or focus.
pub fn conv_header(h: &HeadItem, t: &Theme) -> El {
    let mut r = row().key("conv/header").role("toolbar").label("Conversation").w_full().h(56.0).pl(h.lead).gap(10.0).center_y().hover_group();
    if h.back {
        r = r.child(
            el().ml(-6.0).mr(-4.0).child(
                icon_button("back", "Back to list", Glyph::Back, t.ink2, t).on_press(|s: &mut State| s.back()),
            ),
        );
    }
    r = r.child(channel(h.channel, Tone::Color, 16.0, t)).child(
        row()
            .grow(1.0)
            .shrink()
            .min_w(0.0)
            .gap(10.0)
            .items_baseline()
            .child(text(h.title.clone()).role("heading").level(2).font(ty::TITLE).color(t.ink).shrink().truncate())
            .child(text(h.meta.clone()).font(ty::SM_NUM).color(t.ink3).grow(1.0).shrink().truncate()),
    );
    if h.actions {
        let mut acts = row().gap(2.0).center_y().mr(-6.0).group_opacity(0.0, 1.0).group_focus_within("conv/header");
        if h.ai {
            acts = acts.child(
                row()
                    .key("ask-ai")
                    .role("button")
                    .label("Ask AI")
                    .focusable(true)
                    .cursor(Cursor::Pointer)
                    .h(28.0)
                    .px(8.0)
                    .mr(4.0)
                    .gap(6.0)
                    .center_y()
                    .radius(6.0)
                    .hover_fill(t.hov)
                    .focus_ring(2.0, 0.0, t.sig)
                    .on_press(|s: &mut State, tx: &mut Tx| s.summarize(tx))
                    .child(icon(Glyph::Ai, 16.0, t.ai))
                    .child(text("Ask AI").font(ty::SM_500).color(t.ai)),
            );
        }
        for (g, label, action) in [
            (Glyph::Pin, if h.pinned { "Unpin" } else { "Pin" }, Some(Action::Pin)),
            (Glyph::Mute, if h.muted { "Unmute" } else { "Mute" }, Some(Action::Mute)),
            (Glyph::Archive, "Archive", Some(Action::Archive)),
            (Glyph::Open, "Open in original app", None),
        ] {
            let b = icon_button(format!("conv/{label}"), label, g, t.ink2, t);
            acts = acts.child(match action {
                Some(a) => b.on_press(move |s: &mut State, tx: &mut Tx| {
                    if let Some(id) = s.selected.clone() {
                        s.act(&id, a, tx);
                    }
                }),
                None => b.on_press(|s: &mut State, tx: &mut Tx| s.open_original(tx)),
            });
        }
        r = r.child(acts);
    }
    r
}

// ── Message ─────────────────────────────────────────────────────────────────────────────────

/// How a message is drawn in its conversation.
pub struct MsgView<'a> {
    pub msg: &'a Msg,
    /// Show the sender's name and time above (groups, first of a run).
    pub name: bool,
    /// The line under the run: time, delivery state, or "Not sent".
    pub meta: Option<String>,
    pub channel: Channel,
    /// Earlier text messages of the same run, drawn as lines above this one's.
    pub extra: Vec<&'a Msg>,
}

/// Mine sit right in a soft bubble; theirs are plain text on the ground. AI text is amber-tagged.
pub fn message(v: &MsgView, key: String, t: &Theme) -> El {
    let m = v.msg;
    let mine = m.from_me;
    let mut c = col().key(key).w_full().gap(if mine { 2.0 } else { 4.0 });
    c = if mine { c.items_end() } else { c.items_start() };

    if m.ai && !mine {
        c = c.child(row().gap(6.0).center_y().child(icon(Glyph::Ai, 12.0, t.ai)).child(text("AI").font(ty::META_600).color(t.ai)));
    }
    if v.name && !mine {
        c = c.child(
            row()
                .gap(8.0)
                .items_baseline()
                .child(text(m.sender.clone()).font(ty::SM_600).color(t.ink))
                .child(text(time::clock(m.sent_at)).font(ty::META_NUM).color(t.ink3)),
        );
    }
    if let Some(q) = &m.quote {
        c = c.child(
            el().max_w(520.0)
                .pl(8.0)
                .border_sides([0.0, 0.0, 0.0, 2.0], t.line)
                .child(text(q.clone()).font(ty::SM).color(t.ink3).truncate()),
        );
    }
    match &m.kind {
        MsgKind::MissedCall | MsgKind::Call(_) => {
            let missed = m.kind == MsgKind::MissedCall;
            let label = match &m.kind {
                MsgKind::Call(d) => format!("Call, {d}"),
                _ => "Missed call".into(),
            };
            c = c.child(
                row()
                    .gap(8.0)
                    .center_y()
                    .child(icon(if missed { Glyph::Missed } else { Glyph::Call }, 16.0, if missed { t.bad } else { t.ink2 }))
                    .child(text(label).font(ty::UI_500).color(t.ink))
                    .child(text(time::clock(m.sent_at)).font(ty::META_NUM).color(t.ink3)),
            );
            return c;
        }
        MsgKind::Voicemail(len) => {
            c = c.child(
                col()
                    .max_w(520.0)
                    .gap(8.0)
                    .child(
                        row()
                            .gap(10.0)
                            .center_y()
                            .child(
                                el().size(28.0, 28.0)
                                    .radius(14.0)
                                    .fill(t.rise)
                                    .center()
                                    .role("button")
                                    .label("Play voicemail")
                                    .focusable(true)
                                    .cursor(Cursor::Pointer)
                                    .child(icon(Glyph::Play, 12.0, t.ink)),
                            )
                            .child(el().w(200.0).h(2.0).radius(1.0).fill(t.line))
                            .child(text(format!("0:00 / {len}")).font(ty::META_NUM).color(t.ink3)),
                    )
                    .child(text(m.text.clone()).font(ty::MSG).color(t.ink2).wrap().selectable(true)),
            );
        }
        MsgKind::Unsupported(what) => {
            c = c.child(
                row()
                    .gap(8.0)
                    .center_y()
                    .child(text(what.clone()).font(ty::UI_500).color(t.ink2))
                    .child(link("unsupported/open", &format!("Open in {}", v.channel.name()), ty::SM_500, t.sig, t)),
            );
        }
        MsgKind::Text => {
            let lines: Vec<String> = v.extra.iter().chain(std::iter::once(&m)).flat_map(|x| split_lines(x)).collect();
            for (i, line) in lines.iter().enumerate() {
                let tx = text(line.clone())
                    .font(if m.ai || v.channel == Channel::Email { ty::READ } else { ty::MSG })
                    .color(if mine && m.failed() || mine && m.status == MessageStatus::Pending { t.ink2 } else { t.ink })
                    .wrap()
                    .shrink()
                    .min_w(0.0)
                    .selectable(true);
                c = c.child(if mine {
                    el().key(format!("line{i}")).max_w(520.0).px(12.0).py(8.0).radius(18.0).fill(t.bub).child(tx)
                } else {
                    col().key(format!("line{i}")).w_full().max_w(if v.channel == Channel::Email || m.ai { 640.0 } else { 520.0 }).child(tx)
                });
            }
        }
    }
    for (name, size, image) in &m.files {
        c = c.child(if *image {
            el().w(240.0)
                .h(160.0)
                .radius(12.0)
                .fill(t.rise)
                .my(2.0)
                .px(12.0)
                .py(10.0)
                .items_end()
                .role("img")
                .label("Photo")
                .child(text(name.clone()).font(ty::META).color(t.ink3))
        } else {
            row()
                .h(36.0)
                .pl(10.0)
                .pr(12.0)
                .gap(8.0)
                .my(2.0)
                .center_y()
                .radius(8.0)
                .border(1.0, t.line)
                .cursor(Cursor::Pointer)
                .hover_fill(t.hov)
                .child(icon(Glyph::File, 16.0, t.ink2))
                .child(text(name.clone()).font(ty::UI_500).color(t.ink))
                .child(text(time::size(*size)).font(ty::META_NUM).color(t.ink3))
        });
    }
    if !m.reactions.is_empty() {
        let mut rr = row().gap(4.0).mt(2.0);
        for (e, n, mine_r) in &m.reactions {
            rr = rr.child(
                el().h(24.0)
                    .px(8.0)
                    .radius(12.0)
                    .border(1.0, if *mine_r { t.sig } else { t.line })
                    .center()
                    .child(text(format!("{e} {n}")).font(ty::META_NUM).color(t.ink2)),
            );
        }
        c = c.child(rr);
    }
    if let Some(meta) = &v.meta {
        let mut line = row()
            .h(16.0)
            .mt(2.0)
            .gap(12.0)
            .center_y()
            .child(text(meta.clone()).font(ty::META_NUM).color(if m.failed() { t.bad } else { t.ink3 }));
        if m.failed()
            && let Some(local) = &m.local_id
        {
            let (a, b) = (local.clone(), local.clone());
            line = line
                .child(link(format!("retry/{local}"), "Retry", ty::META_500, t.sig, t).on_press(move |s: &mut State, tx: &mut Tx| s.retry(&a, tx)))
                .child(link(format!("delete/{local}"), "Delete", ty::META_500, t.ink2, t).on_press(move |s: &mut State, tx: &mut Tx| s.discard(&b, tx)));
        }
        c = c.child(line);
    }
    c
}

/// Paragraphs of an email or AI answer stay one block; chat lines split at newlines.
fn split_lines(m: &Msg) -> Vec<String> {
    if m.text.is_empty() {
        return Vec::new();
    }
    vec![m.text.clone()]
}

/// The meta line under one of my messages: delivery state, or why it didn't send.
pub fn delivery(m: &Msg) -> String {
    let at = time::clock(m.sent_at);
    match &m.status {
        MessageStatus::Pending => "Sending".into(),
        MessageStatus::Sent => format!("Sent {at}"),
        MessageStatus::Delivered => format!("Delivered {at}"),
        MessageStatus::Read => format!("Read {at}"),
        MessageStatus::Failed(why) if why.is_empty() => "Not sent.".into(),
        MessageStatus::Failed(why) => format!("Not sent. {why}"),
    }
}

// ── Thread ──────────────────────────────────────────────────────────────────────────────────

/// One item in a conversation: a day divider, the unread marker, the jump control or a message.
pub enum ThreadItem<'a> {
    Day(String),
    Fresh,
    Jump(String),
    Msg(MsgView<'a>),
}

pub fn thread(items: Vec<ThreadItem>, t: &Theme) -> El {
    let mut c = col().key("thread").w_full().gap(16.0);
    for (i, it) in items.into_iter().enumerate() {
        c = c.child(match it {
            ThreadItem::Day(d) => el()
                .key(format!("day/{d}"))
                .w_full()
                .py(4.0)
                .justify_center()
                .child(text(d).font(ty::META_NUM_500).color(t.ink3)),
            ThreadItem::Fresh => row()
                .key("fresh")
                .w_full()
                .h(16.0)
                .gap(12.0)
                .center_y()
                .child(text("New").font(ty::META_600).color(t.sig))
                .child(el().grow(1.0).h(1.0).fill(t.sig.alpha(0.4))),
            ThreadItem::Jump(label) => el().key("jump").w_full().justify_center().child(
                row()
                    .role("button")
                    .label(label.clone())
                    .focusable(true)
                    .cursor(Cursor::Pointer)
                    .h(28.0)
                    .pl(10.0)
                    .pr(12.0)
                    .gap(6.0)
                    .center_y()
                    .radius(14.0)
                    .fill(t.rise)
                    .on_press(|_: &mut State, tx: &mut Tx| tx.scroll_to_bottom("conv/scroll"))
                    .child(icon(Glyph::Down, 12.0, t.sig))
                    .child(text(label).font(ty::SM_500).color(t.sig)),
            ),
            ThreadItem::Msg(v) => message(&v, format!("msg/{}", v.msg.id), t),
        });
        let _ = i;
    }
    c
}

// ── Composer ────────────────────────────────────────────────────────────────────────────────

/// What the composer shows around its field.
#[derive(Default)]
pub struct ComposerItem {
    pub placeholder: String,
    /// The draft came from AI: amber text and a tag until it's edited.
    pub ai: bool,
    /// Email: "To Priya and 2 others", unfolds the fields.
    pub summary: String,
    pub fields: Vec<(String, String)>,
    /// Replaces the field: why you can't send here, and the one fix.
    pub locked: Option<(String, Option<String>)>,
    pub note: Option<(String, Color)>,
    pub note_tag: Option<String>,
    pub note_key: Option<String>,
    pub send_key_hint: &'static str,
}

pub fn composer(s: &State, it: &ComposerItem, t: &Theme) -> El {
    let mut c = col().key("composer/box").w_full().gap(8.0);
    if !it.summary.is_empty() && it.fields.is_empty() {
        c = c.child(
            row()
                .key("composer/summary")
                .role("button")
                .label(it.summary.clone())
                .focusable(true)
                .cursor(Cursor::Pointer)
                .h(20.0)
                .gap(6.0)
                .center_y()
                .self_start()
                .on_press(|s: &mut State| s.email_open = true)
                .child(text(it.summary.clone()).font(ty::SM).color(t.ink2))
                .child(icon(Glyph::Chevron, 12.0, t.ink3)),
        );
    }
    if !it.fields.is_empty() {
        let mut f = col().w_full();
        for (label, value) in &it.fields {
            f = f.child(
                row()
                    .w_full()
                    .h(36.0)
                    .gap(12.0)
                    .center_y()
                    .border_sides([0.0, 0.0, 1.0, 0.0], t.line)
                    .child(text(label.clone()).font(ty::SM).color(t.ink3).w(56.0))
                    .child(text(value.clone()).font(ty::UI).color(t.ink).shrink().truncate()),
            );
        }
        c = c.child(f);
    }
    if let Some((why, action)) = &it.locked {
        let mut l = row()
            .key("composer/locked")
            .role("status")
            .w_full()
            .min_h(40.0)
            .px(16.0)
            .gap(12.0)
            .center_y()
            .radius(12.0)
            .fill(t.rise)
            .child(text(why.clone()).font(ty::SM).color(t.ink).grow(1.0).shrink().wrap());
        if let Some(a) = action {
            l = l.child(link("composer/fix", a, ty::SM_500, t.sig, t).on_press(|s: &mut State, tx: &mut Tx| s.fix_account(tx)));
        }
        c = c.child(l);
    } else {
        let can_send = !s.draft.text.trim().is_empty();
        let field = text_input(&s.draft, ty::MSG)
            .key("composer")
            .label(it.placeholder.clone())
            .placeholder(it.placeholder.clone(), t.ink3)
            .color(if it.ai { t.ai } else { t.ink })
            .caret_color(t.sig)
            .grow(1.0)
            .shrink()
            .min_w(0.0)
            .py(3.0)
            .max_h(220.0)
            .return_inserts_newline(s.current().is_some_and(|c| c.is_email()))
            .on_edit(|s: &mut State| &mut s.draft)
            .on_input_change(|s: &mut State, _: &mut Tx| s.draft_ai = false)
            .on_submit(|s: &mut State, tx: &mut Tx| s.send(tx));
        let mut boxr = row()
            .w_full()
            .min_h(40.0)
            .pt(6.0)
            .pb(6.0)
            .pr(6.0)
            .pl(16.0)
            .gap(4.0)
            .items_end()
            .radius(12.0)
            .fill(t.rise)
            .focus_within_ring(1.0, 0.0, t.sig.alpha(0.5))
            .child(field);
        if can_send {
            boxr = boxr
                .child(icon_button("attach", "Attach a file", Glyph::Attach, t.ink2, t))
                .child(
                    el().key("send")
                        .role("button")
                        .label("Send")
                        .help(format!("Send  {}", it.send_key_hint))
                        .focusable(true)
                        .cursor(Cursor::Pointer)
                        .size(28.0, 28.0)
                        .radius(14.0)
                        .fill(t.sig)
                        .center()
                        .hover_brightness(1.08)
                        .press_brightness(0.92)
                        .on_press(|s: &mut State, tx: &mut Tx| s.send(tx))
                        .child(icon(Glyph::Send, 16.0, t.on_sig)),
                );
        }
        c = c.child(boxr);
    }
    if it.note.is_some() || it.note_tag.is_some() {
        let mut n = row().key("composer/note").w_full().min_h(18.0).gap(12.0).center_y();
        if let Some(tag) = &it.note_tag {
            n = n.child(row().gap(6.0).center_y().child(icon(Glyph::Ai, 12.0, t.ai)).child(text(tag.clone()).font(ty::SM_500).color(t.ai)));
        }
        if let Some((note, color)) = &it.note {
            n = n.child(text(note.clone()).font(ty::SM).color(*color).shrink().wrap());
        }
        n = n.child(spacer());
        if let Some(k) = &it.note_key {
            n = n.child(key_chip(k, t));
        }
        c = c.child(n);
    }
    c
}
