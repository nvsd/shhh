//! The shared components, one function each: Icon, Channel, Shortcut, Button, Switch, Option
//! (menu row), Row (two-line row), ListHeader, Banner, HoldBar, InboxList, PanelHeader, Message,
//! Thread, Composer.
//!
//! Every screen is built from these, so perfecting one perfects every place it appears. Each one
//! follows its Seven Years component's "Made with" spec; the tokens are in `theme.rs`.

use rune::{Color, Cursor, El, Span, Tx, col, el, icon as rune_icon, rich, row, spacer, text};
use shhh_core::{Channel, MessageStatus, ThreadId};

use super::icons::{Brand, Glyph};
use super::theme::{Theme, ty};
use super::time;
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
    Tone,
}

/// A source's mark (channel, or the AI provider) in its colour (or muted), with its name for
/// assistive technology.
pub fn channel(b: impl Into<Brand>, tone: Tone, size: f32, t: &Theme) -> El {
    let b = b.into();
    let (mark, color) = match tone {
        Tone::Color => (b.mark(), t.brand(b)),
        Tone::Muted => (b.mark_mono(), t.ink3),
        Tone::Tone => (b.mark_mono(), t.ink),
    };
    rune_icon(mark, size).color(color).role("img").label(b.name())
}

/// Puts one of Seven Years' elevations on an element.
pub trait Lift {
    fn lift(self, level: u8, t: &Theme) -> Self;
}

impl Lift for El {
    fn lift(self, level: u8, t: &Theme) -> El {
        let [a, b] = t.elevation(level);
        self.box_shadow(a).box_shadow(b)
    }
}

/// Seven Years' blur-32: blur(32px) saturate(1.3), for floating bars, the composer, menus and
/// dialogs.
pub fn glass_blur() -> rune::BackdropBlur {
    rune::BackdropBlur::new(32.0).saturate(1.3)
}

// ── Small shared pieces ─────────────────────────────────────────────────────────────────────

/// Shortcut, as keys: a 20 px box, hover fill, hairline strong border, meta text.
pub fn key_chip(label: &str, t: &Theme) -> El {
    el().h(20.0)
        .min_w(20.0)
        .px(4.0)
        .radius(4.0)
        .fill(t.hov)
        .border(0.5, t.line2)
        .center()
        .child(text(label.to_owned()).font(ty::KEY).color(t.ink2))
}

/// Tag: a small all-caps label after a name ("AI").
pub fn tag(label: &str, t: &Theme) -> El {
    el().h(16.0).px(4.0).radius(4.0).fill(t.rise).center().child(text(label.to_uppercase()).font(ty::COUNT).color(t.ink2))
}

/// Count, filled: a 16 px ink pill with the number in the window colour.
pub fn count_pill(n: u32, t: &Theme) -> El {
    let label = if n > 99 { "99+".to_owned() } else { n.to_string() };
    el().h(16.0).min_w(16.0).px(4.0).radius(8.0).fill(t.ink).center().child(text(label).font(ty::COUNT).color(t.on_ink))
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
        .radius(14.0)
        .center()
        .hover_fill(t.hov)
        .press_fill(t.rise)
        .focus_ring(1.5, 1.0, t.focus)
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
        .focus_ring(1.5, 1.0, t.focus)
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
        .fill(if on { t.ink } else { t.rise })
        .focus_ring(1.5, 1.0, t.focus)
        .child(
            el().size(16.0, 16.0)
                .radius(8.0)
                .fill(t.bg)
                .lift(1, t)
                .absolute(if on { 14.0 } else { 2.0 }, 2.0),
        )
}

/// Dialog surface: palette, settings, sheets. bg-surface, a strong hairline, radius 16,
/// shadow-3.
pub fn card(t: &Theme) -> El {
    // Opaque surface and no backdrop blur: on the Mac a blurred element draws see-through
    // whatever its fill, and text must never read through a dialog.
    col().fill(t.over).border(0.5, t.line2).radius(16.0).lift(3, t).clip_rounded(16.0)
}

/// Menu surface: the scope menu. Radius 12, shadow-2, 4 px inside.
pub fn menu_card(t: &Theme) -> El {
    col().fill(t.over).border(0.5, t.line2).radius(12.0).lift(2, t).clip_rounded(12.0)
}

/// Three signal dots: something is in progress.
pub fn waiting_dots(t: &Theme) -> El {
    row().gap(4.0).center_y().children(
        [1.0, 0.6, 0.3].map(|o| el().size(4.0, 4.0).radius(2.0).fill(t.ink2.alpha(o))),
    )
}

// ── Button ──────────────────────────────────────────────────────────────────────────────────

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Primary,
    Secondary,
    Danger,
}

/// A pill button, 28 tall: Primary (ink fill), Secondary (hairline) or Delete (red tint).
pub fn button(key: impl Into<String>, label: &str, kind: Kind, t: &Theme) -> El {
    let (bg, fg, ring) = match kind {
        Kind::Primary => (t.ink, t.on_ink, t.focus),
        Kind::Danger => (t.bad.alpha(t.tint), t.bad, t.bad.alpha(0.7)),
        Kind::Secondary => (Color::TRANSPARENT, t.ink, t.focus),
    };
    let mut b = el()
        .key(key.into())
        .role("button")
        .label(label.to_owned())
        .focusable(true)
        .cursor(Cursor::Pointer)
        .h(28.0)
        .px(12.0)
        .radius(14.0)
        .center()
        .fill(bg)
        .focus_ring(1.5, 1.0, ring)
        .child(text(label.to_owned()).font(ty::SM_500).color(fg));
    b = match kind {
        Kind::Secondary => b.border(0.5, t.line2).hover_fill(t.hov).press_fill(t.rise),
        Kind::Primary => b.hover_fill(t.ink.alpha(0.85)).press_fill(t.ink.alpha(0.72)),
        Kind::Danger => b.hover_fill(t.bad.alpha(t.tint + 0.08)).press_fill(t.bad.alpha(t.tint + 0.16)),
    };
    b
}

// ── Option ──────────────────────────────────────────────────────────────────────────────────

/// One choice in a list: the scope control, the palette.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct OptionItem {
    pub label: String,
    pub channel: Option<Brand>,
    pub glyph: Option<Glyph>,
    pub count: String,
    pub sub: String,
    /// Age at the right edge ("2h"), for conversations.
    pub time: String,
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
        .h(if it.tall { 36.0 } else { 28.0 })
        .pl(if it.indent { 32.0 } else { 8.0 })
        .pr(8.0)
        .gap(8.0)
        .center_y()
        .radius(8.0)
        .fill(if it.selected { t.osel } else { Color::TRANSPARENT })
        .hover_fill(t.hov);
    // Read as one name: the logo, count and shortcut chip are said by the description.
    let mut said = Vec::new();
    if !it.count.is_empty() {
        said.push(format!("{} unread", it.count));
    }
    if !it.key.is_empty() {
        said.push(it.key.clone());
    }
    if !said.is_empty() {
        r = r.description(said.join(", "));
    }
    if let Some(c) = it.channel {
        r = r.child(channel(c, Tone::Color, 16.0, t).a11y_hidden());
    }
    if let Some(g) = it.glyph {
        r = r.child(icon(g, 16.0, t.ink2).a11y_hidden());
    }
    r = r.child(
        text(it.label.clone())
            .font(if it.tall { ty::UI } else { ty::SM })
            .color(if it.indent { t.ink2 } else { t.ink })
            .shrink()
            .truncate(),
    );
    if !it.count.is_empty() {
        r = r.child(text(it.count.clone()).font(ty::META_NUM).color(t.ink3).a11y_hidden());
    }
    if !it.sub.is_empty() {
        r = r.child(text(it.sub.clone()).font(ty::META_NUM).color(t.ink3).shrink().truncate());
    }
    r = r.child(spacer());
    if !it.time.is_empty() {
        r = r.child(text(it.time.clone()).font(ty::META_NUM).color(t.ink3));
    }
    if !it.key.is_empty() {
        r = r.child(key_chip(&it.key, t).a11y_hidden());
    }
    r
}

/// A small group label above options or rows: "Recent", "Conversations".
pub fn group_label(label: &str, t: &Theme) -> El {
    el().w_full().pt(8.0).pb(4.0).px(8.0).child(text(label.to_owned()).font(ty::META_500).color(t.ink3))
}

// ── Row ─────────────────────────────────────────────────────────────────────────────────────

/// What a conversation row shows.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RowItem {
    pub id: Option<ThreadId>,
    pub name: String,
    pub channel: Option<Brand>,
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
    /// A coding session's state, shown as a chip after the name.
    pub status: Option<crate::model::Activity>,
    /// Project/repo name for an AI coding session or Claude Project.
    pub project: String,
}

impl RowItem {
    pub fn from_convo(c: &Convo, now: u64, account: &str, selected: bool) -> RowItem {
        let draft = c.draft.is_some();
        RowItem {
            id: Some(c.id.clone()),
            name: c.title.clone(),
            channel: Some(c.brand()),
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
            status: c.agent,
            project: c.project().unwrap_or_default().to_owned(),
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
        if let Some(a) = self.status.filter(|a| *a != crate::model::Activity::Idle) {
            s.push_str(&format!(", {}", a.label()));
        }
        s.push_str(&format!(", {}{}, {}", if self.draft { "draft: " } else { "" }, self.preview, self.time));
        s
    }
}

/// A coding session's state after its name: "Waiting" in the AI colour when it is your move,
/// "Working" in grey while it runs; nothing when idle.
pub fn status_chip(a: crate::model::Activity, t: &Theme) -> Option<El> {
    use crate::model::Activity;
    let (label, fg, fill) = match a {
        Activity::Waiting => ("Waiting", t.ai, t.ai.alpha(t.tint)),
        Activity::Working => ("Working", t.ink3, t.rise),
        Activity::Idle => return None,
    };
    Some(
        el().h(16.0)
            .px(6.0)
            .radius(8.0)
            .fill(fill)
            .center()
            .role("img")
            .label(a.label())
            .child(text(label).font(ty::COUNT).color(fg)),
    )
}

/// A conversation in the list: mark, name, state marks and age on one line; the preview and the
/// unread count on the next. Pin, mute, mark unread and archive appear on hover or focus.
pub fn row_view(it: &RowItem, key: String, t: &Theme) -> El {
    let hot = it.hot();
    let mark_tone = if it.muted { Tone::Muted } else { Tone::Color };
    let mut line1 = row().w_full().h(20.0).gap(6.0).center_y().child(
        text(it.name.clone())
            .font(if hot { ty::UI_600 } else { ty::UI_500 })
            .color(if it.muted { t.ink3 } else { t.ink })
            .shrink()
            .truncate(),
    );
    if !it.account.is_empty() {
        line1 = line1.child(text(it.account.clone()).font(ty::META).color(t.ink3));
    }
    if !it.project.is_empty() {
        line1 = line1.child(
            el().h(16.0)
                .px(5.0)
                .radius(4.0)
                .fill(t.hov)
                .center()
                .child(text(it.project.clone()).font(ty::META).color(t.ink3)),
        );
    }
    if let Some(st) = it.status {
        line1 = line1.children(status_chip(st, t));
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
                .font(ty::META_NUM)
                .color(t.ink3)
                .group_opacity(1.0, if it.id.is_some() { 0.0 } else { 1.0 }),
        );
    }

    // The preview: "Not sent · " or "Draft: ", the subject, who, then the snippet with any match.
    let mut content = String::new();
    let mut spans: Vec<Span> = Vec::new();
    let base = if hot {
        t.ink2
    } else if it.muted {
        t.ink4
    } else {
        t.ink3
    };
    let push = |content: &mut String, spans: &mut Vec<Span>, s: &str, f: &dyn Fn(Span) -> Span| {
        let start = content.len();
        content.push_str(s);
        spans.push(f(Span::new(start, content.len())));
    };
    if it.failed {
        push(&mut content, &mut spans, "Not sent · ", &|s| s.weight(500.0).color(t.bad));
    } else if it.draft {
        push(&mut content, &mut spans, "Draft: ", &|s| s.weight(500.0).color(t.ink2));
    }
    if !it.subject.is_empty() {
        push(&mut content, &mut spans, &format!("{}  ", it.subject), &|s| s.weight(500.0).color(base));
    }
    let snippet = if it.subject.is_empty() { base } else if hot { t.ink3 } else { t.ink4 };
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
        .h(16.0)
        .gap(8.0)
        .center_y()
        .child(rich(content, spans).font(ty::META).color(base).max_lines(1).truncate().grow(1.0).shrink());
    if hot && it.unread > 0 {
        line2 = line2.child(count_pill(it.unread, t));
    } else if hot && it.dot {
        line2 = line2.child(el().size(16.0, 16.0).center().role("img").label("Unread").child(el().size(6.0, 6.0).radius(3.0).fill(t.ink)));
    } else if it.muted && it.unread > 0 {
        line2 = line2.child(el().min_w(16.0).center().child(text(it.unread.to_string()).font(ty::META_NUM).color(t.ink3)));
    }

    // Two-line row: the source logo where the avatar sits, 8 padding, 12 gap, radius 8.
    let body = row()
        .w_full()
        .padding(8.0)
        .gap(12.0)
        .child(
            el().size(24.0, 24.0)
                .mt(-2.0)
                .center()
                .child(match it.channel {
                    Some(c) => channel(c, mark_tone, 16.0, t),
                    None => el().size(16.0, 16.0),
                }),
        )
        .child(col().grow(1.0).shrink().min_w(0.0).gap(0.0).child(line1).child(line2));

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
        .focus_ring(1.5, -1.5, t.focus)
        .hover_group()
        .child(body);

    if let Some(id) = &it.id {
        let actions = [
            (Glyph::Pin, if it.pinned { "Unpin" } else { "Pin" }, Action::Pin),
            (Glyph::Mute, if it.muted { "Unmute" } else { "Mute" }, Action::Mute),
            (Glyph::Unread, "Mark unread", Action::MarkUnread),
            (Glyph::Archive, "Archive", Action::Archive),
        ];
        let mut bar = row()
            .gap(0.0)
            .center_y()
            .right_frac(0.0)
            .top_frac(0.0)
            .mt(4.0)
            .mr(4.0)
            .radius(14.0)
            .fill(t.over)
            .border(0.5, t.line2)
            .lift(1, t)
            .group_opacity(0.0, 1.0);
        for (g, label, action) in actions {
            bar = bar.child(icon_button(format!("{}/act/{:?}", id.as_str(), action), label, g, t.ink2, t));
        }
        r = r.child(bar);
    }
    r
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
    // A column, so the text is held to the space left beside the icon and the buttons and wraps
    // there (in a row it kept its one-line width and ran under the action).
    let mut body = col().grow(1.0).shrink().min_w(0.0);
    if !it.text.is_empty() {
        body = body.child(
            text(it.text.clone()).key(format!("notice/{}/text", it.key)).font(ty::SM).color(t.ink).wrap(),
        );
    }
    // Banner: radius 12, the muted fill or a red tint, icon, text, a Primary action, Dismiss.
    let mut r = row()
        .key(format!("notice/{}", it.key))
        .role(if it.alert { "alert" } else { "status" })
        .w_full()
        .min_h(44.0)
        .py(8.0)
        .pl(12.0)
        .pr(8.0)
        .gap(8.0)
        .center_y()
        .radius(12.0)
        .fill(if it.alert { t.bad.alpha(t.tint) } else { t.rise })
        .child(icon(if it.alert { Glyph::Alert } else { Glyph::Inbox }, 16.0, if it.alert { t.bad } else { t.ink2 }))
        .child(body);
    if let Some(a) = &it.action {
        r = r.child(button(format!("notice/{}/act", it.key), a, Kind::Primary, t));
    }
    if it.dismiss {
        r = r.child(el().child(icon_button(format!("notice/{}/x", it.key), "Dismiss", Glyph::X, t.ink2, t)));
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
        .pl(16.0)
        .pr(12.0)
        .gap(8.0)
        .center_y()
        .border_sides([1.0, 0.0, 0.0, 0.0], t.line)
        .cursor(Cursor::Pointer)
        .child(icon(Glyph::Hold, 16.0, t.ink2))
        .child(text(label.to_owned()).font(ty::SM_NUM).color(t.ink).grow(1.0).shrink().truncate())
        .child(key_chip("⌘⇧H", t))
}

// ── ConvHeader ──────────────────────────────────────────────────────────────────────────────

/// What the conversation header shows.
pub struct HeadItem {
    pub title: String,
    pub brand: Brand,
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

/// Panel header: one 52 px line with the source logo, the panel title, where it comes from, and
/// ghost actions that show on hover or focus.
pub fn conv_header(h: &HeadItem, t: &Theme) -> El {
    let mut r = row().key("conv/header").role("toolbar").label("Conversation").w_full().h(52.0).pl(h.lead).gap(10.0).center_y().hover_group();
    if h.back {
        r = r.child(
            el().ml(-6.0).mr(-4.0).child(icon_button("back", "Back to list", Glyph::Back, t.ink2, t)),
        );
    }
    r = r.child(channel(h.brand, Tone::Color, 16.0, t)).child(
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
                    .px(12.0)
                    .mr(4.0)
                    .gap(6.0)
                    .center_y()
                    .radius(14.0)
                    .hover_fill(t.hov)
                    .press_fill(t.rise)
                    .focus_ring(1.5, 1.0, t.focus)
                    .child(text("Ask AI").font(ty::SM_500).color(t.ink)),
            );
        }
        for (g, label) in [
            (Glyph::Pin, if h.pinned { "Unpin" } else { "Pin" }),
            (Glyph::Mute, if h.muted { "Unmute" } else { "Mute" }),
            (Glyph::Archive, "Archive"),
            (Glyph::Open, "Open in original app"),
        ] {
            acts = acts.child(icon_button(format!("conv/{label}"), label, g, t.ink2, t));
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
    /// An email's quoted history is unfolded.
    pub quotes_open: bool,
    /// Discord spoilers pressed open.
    pub revealed: bool,
    /// Inline photos and video thumbnails, by attachment remote id.
    pub images: &'a std::collections::BTreeMap<String, Option<rune::image::Image>>,
}

/// Seven Years' Message: theirs are plain text under the name and time; yours sit right in an
/// overlay-2 bubble. AI answers carry an "AI" tag after the name.
pub fn message<S: 'static>(v: &MsgView, key: String, t: &Theme) -> El {
    let m = v.msg;
    let mine = m.from_me;
    let mut c = col().key(key).w_full().gap(if mine { 4.0 } else { 8.0 });
    c = if mine { c.items_end() } else { c.items_start() };

    let doc = m.doc.as_deref().filter(|_| v.channel == Channel::Email);
    // A coding agent's answers between its tool runs continue one turn: one name, at its start.
    if doc.is_some() {
        c = c.items_start().gap(12.0).child(mail_head(m, t));
    } else if v.name && !mine {
        let mut head = row().gap(8.0).center_y();
        head = head.child(text(m.sender.clone()).font(ty::UI_600).color(t.ink));
        if m.ai && !m.sender.eq_ignore_ascii_case("ai") {
            head = head.child(tag("AI", t));
        }
        head = head.child(text(time::clock(m.sent_at)).font(ty::UI_NUM).color(t.ink3));
        c = c.child(head);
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
        MsgKind::Text if doc.is_some() => {
            c = c.child(mail_body::<S>(doc.unwrap(), &m.id, v.quotes_open, t));
        }
        MsgKind::Text if v.channel == Channel::Discord => {
            let dim = mine && (m.failed() || m.status == MessageStatus::Pending);
            for (i, x) in v.extra.iter().copied().chain(std::iter::once(m)).enumerate() {
                if x.text.is_empty() {
                    continue;
                }
                let _ = dim;
                let b = super::discord::body::<S>(x, v.revealed, t);
                let b = if mine { b } else { b.w_full() };
                c = c.child(if mine {
                    el().key(format!("line{i}")).max_w_frac(0.8).px(16.0).py(8.0).radius(8.0).fill(t.bub).child(b)
                } else {
                    col().key(format!("line{i}")).w_full().max_w(560.0).child(b)
                });
            }
        }
        MsgKind::Tool => {}
        // What AI writes is Markdown: headings, lists, tables, links and coloured code.
        MsgKind::Text if m.ai && !mine => {
            let lines: Vec<String> = v.extra.iter().chain(std::iter::once(&m)).flat_map(|x| split_lines(x)).collect();
            for (i, line) in lines.iter().enumerate() {
                c = c.child(
                    col()
                        .key(format!("line{i}"))
                        .w_full()
                        .max_w(680.0)
                        .min_w(0.0)
                        .child(super::md::markdown::<S>(line, format!("md/{}/{i}", m.id), t)),
                );
            }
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
                    el().key(format!("line{i}")).max_w_frac(0.8).px(16.0).py(8.0).radius(8.0).fill(t.bub).child(tx)
                } else {
                    col().key(format!("line{i}")).w_full().max_w(if v.channel == Channel::Email || m.ai { 640.0 } else { 520.0 }).child(tx)
                });
            }
        }
    }
    for (i, f) in m.files.iter().enumerate() {
        c = c.child(
            attachment_view(f, i, [12.0; 4], t.hov, t.ink, false, v.images, t).my(2.0),
        );
    }
    for (i, card) in m.cards.iter().enumerate() {
        c = c.child(super::discord::card::<S>(card, format!("card{i}"), t));
    }
    if !m.reactions.is_empty() {
        let mut rr = row().gap(4.0).mt(2.0);
        for (e, n, mine_r) in &m.reactions {
            rr = rr.child(
                el().h(24.0)
                    .px(8.0)
                    .radius(12.0)
                    .fill(if *mine_r { t.rise } else { t.hov })
                    .border(0.5, if *mine_r { t.ink3 } else { t.line2 })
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
            line = line
                .child(link(format!("retry/{local}"), "Retry", ty::META_500, t.bad, t))
                .child(link(format!("delete/{local}"), "Delete", ty::META_500, t.ink2, t));
        }
        c = c.child(line);
    }
    c
}

// ── Mail ────────────────────────────────────────────────────────────────────────────────────

/// An email's head: who sent it, from which address, and when. Mine reads "You".
fn mail_head(m: &Msg, t: &Theme) -> El {
    let who = if m.from_me { "You".to_owned() } else { m.sender.clone() };
    let mut head = row().w_full().gap(8.0).center_y().child(text(who.clone()).font(ty::UI_600).color(t.ink).truncate().shrink());
    if let Some(a) = &m.addr
        && !m.from_me
        && !a.eq_ignore_ascii_case(&who)
    {
        head = head.child(text(a.clone()).font(ty::SM).color(t.ink3).truncate().shrink().min_w(0.0));
    }
    head.child(spacer()).child(text(time::clock(m.sent_at)).font(ty::META_NUM).color(t.ink3))
}

/// How a run of mail text is set: its type and ink.
#[derive(Clone, Copy)]
struct MailInk {
    font: rune::tok::TextStyle,
    color: Color,
    link: Color,
}

/// The body of an email set like a page: paragraphs, headings, lists, quotes, tables and
/// buttons, the signature muted under it and quoted history folded behind one line.
fn mail_body<S: 'static>(doc: &shhh_gmail::doc::Doc, id: &str, open: bool, t: &Theme) -> El {
    let body = MailInk { font: ty::READ, color: t.ink, link: t.sig };
    let muted = MailInk { font: ty::SM, color: t.ink3, link: t.ink2 };
    let mut c = col().key(format!("mail/{id}")).w_full().max_w(640.0).gap(12.0);
    c = c.children(blocks::<S>(&doc.body, "b", body, t));
    if !doc.signature.is_empty() {
        c = c.child(col().w_full().gap(4.0).pt(4.0).children(blocks::<S>(&doc.signature, "s", muted, t)));
    }
    if !doc.quoted.is_empty() {
        c = c.child(row().w_full().child(
            row()
                .key(format!("quoted/{id}"))
                .role("button")
                .label(if open { "Hide quoted text" } else { "Show quoted text" })
                .focusable(true)
                .cursor(Cursor::Pointer)
                .h(20.0)
                .px(8.0)
                .gap(6.0)
                .center_y()
                .radius(10.0)
                .fill(t.hov)
                .hover_fill(t.rise)
                .focus_ring(1.5, 1.0, t.focus)
                .child(icon(Glyph::More, 12.0, t.ink3))
                .child(text(if open { "Hide quoted text" } else { "Show quoted text" }).font(ty::META_500).color(t.ink3)),
        ));
        if open {
            let quoted = MailInk { font: ty::UI, color: t.ink2, link: t.ink2 };
            c = c.child(col().w_full().gap(10.0).pl(12.0).border_sides([0.0, 0.0, 0.0, 2.0], t.line).children(blocks::<S>(&doc.quoted, "q", quoted, t)));
        }
    }
    c
}

fn blocks<S: 'static>(bs: &[shhh_gmail::doc::Block], key: &str, tone: MailInk, t: &Theme) -> Vec<El> {
    use shhh_gmail::doc::Block;
    let mut out = Vec::with_capacity(bs.len());
    for (i, b) in bs.iter().enumerate() {
        let k = format!("{key}{i}");
        let prev_item = i > 0 && matches!(bs[i - 1], Block::Item { .. });
        out.push(match b {
            Block::Para(p) => prose::<S>(p, tone, t).key(k),
            Block::Heading(level, p) => {
                let font = match level {
                    1 => rune::tok::TextStyle::new(22.0, 650.0).lh(28.0),
                    2 => rune::tok::TextStyle::new(18.0, 600.0).lh(26.0),
                    _ => ty::TITLE,
                };
                let font = if tone.font == ty::READ { font } else { ty::UI_600 };
                col().key(k).w_full().pt(if i == 0 { 0.0 } else { 8.0 }).child(prose::<S>(p, MailInk { font, ..tone }, t))
            }
            Block::Item { depth, marker, body } => row()
                .key(k)
                .w_full()
                .mt(if prev_item { -6.0 } else { 0.0 })
                .pl(4.0 + 20.0 * f32::from(*depth))
                .gap(8.0)
                .child(
                    el().w(if marker.chars().count() > 2 { 24.0 } else { 14.0 })
                        .child(text(marker.clone()).font(tone.font.features("'tnum' 1")).color(t.ink3)),
                )
                .child(prose::<S>(body, tone, t).shrink().min_w(0.0)),
            Block::Quote(inner) => col()
                .key(k)
                .w_full()
                .gap(8.0)
                .pl(12.0)
                .border_sides([0.0, 0.0, 0.0, 2.0], t.line)
                .children(blocks::<S>(inner, &format!("{key}{i}q"), MailInk { color: t.ink2, ..tone }, t)),
            Block::Table { rows, header } => table::<S>(rows, *header, &k, tone, t),
            Block::Fine(p) => prose::<S>(p, MailInk { font: ty::META, color: t.ink3, link: t.ink2 }, t).key(k),
            Block::Button(label) => {
                let url = label.link().unwrap_or("").to_owned();
                let b = row()
                    .role("link")
                    .label(label.text.clone())
                    .focusable(true)
                    .cursor(Cursor::Pointer)
                    .h(32.0)
                    .px(14.0)
                    .gap(6.0)
                    .center_y()
                    .radius(16.0)
                    .fill(t.rise)
                    .border(0.5, t.line2)
                    .hover_fill(t.hov)
                    .press_fill(t.rise)
                    .focus_ring(1.5, 1.0, t.focus)
                    .on_press(move |_: &mut S, tx: &mut Tx| {
                        let _ = tx.open_url(&url);
                    })
                    .child(text(label.text.clone()).font(ty::SM_600).color(t.ink))
                    .child(icon(Glyph::Open, 12.0, t.ink3));
                row().key(k).w_full().child(b)
            }
            Block::Image { alt } => row()
                .key(k)
                .gap(8.0)
                .center_y()
                .child(icon(Glyph::Image, 12.0, t.ink3))
                .child(text(alt.clone()).font(ty::SM).color(t.ink3).wrap().shrink().min_w(0.0)),
            Block::Rule => el().key(k).w_full().h(0.5).my(4.0).fill(t.line).a11y_hidden(),
            Block::Pre(p) => el()
                .key(k)
                .w_full()
                .px(12.0)
                .py(10.0)
                .radius(8.0)
                .fill(t.hov)
                .child(text(p.clone()).font(ty::CODE).color(tone.color).wrap().selectable(true)),
        });
    }
    out
}

/// A run of mail text with its bold, italic, code and links.
fn prose<S: 'static>(p: &shhh_gmail::doc::Inline, tone: MailInk, t: &Theme) -> El {
    use shhh_gmail::doc::MarkKind;
    let mut spans = Vec::new();
    let mut links = Vec::new();
    for m in &p.marks {
        let s = Span::new(m.start, m.end);
        spans.push(match &m.kind {
            MarkKind::Bold => s.bold(),
            MarkKind::Italic => s.italic(),
            MarkKind::Code => s.mono().size(13.0).bg(t.hov, 2.0),
            MarkKind::Link(url) => {
                links.push((m.start..m.end, url.clone()));
                s.color(tone.link)
            }
        });
    }
    let mut e = rich(p.text.clone(), spans).font(tone.font).color(tone.color).wrap().shrink().min_w(0.0).selectable(true);
    if !links.is_empty() {
        for (r, url) in links {
            e = e.link(rune::Link::new(r, url).hover(rune::LinkPaint::default().underline(tone.link)));
        }
        e = e.on_link(|_: &mut S, url: &str, tx: &mut Tx| {
            let _ = tx.open_url(url);
        });
    }
    e
}

/// A data table from a mail (a receipt's lines): a clean grid, figures to the right.
fn table<S: 'static>(rows: &[Vec<shhh_gmail::doc::Inline>], header: bool, key: &str, tone: MailInk, t: &Theme) -> El {
    let cols = rows.iter().map(Vec::len).max().unwrap_or(1);
    let font = if tone.font == ty::READ { ty::UI } else { tone.font };
    let mut g = col().key(key.to_owned()).w_full().max_w(520.0);
    for (r, cells) in rows.iter().enumerate() {
        let head = header && r == 0;
        let last = r + 1 == rows.len();
        let mut line = row().key(format!("{key}r{r}")).w_full().py(6.0).gap(16.0);
        if !last {
            line = line.border_sides([0.0, 0.0, 0.5, 0.0], t.line);
        }
        for (i, cell) in cells.iter().enumerate() {
            // The last column of several holds figures: right-aligned, tabular.
            let figure = cols > 1 && i + 1 == cells.len() && i > 0;
            let mut f = if head { ty::SM_600 } else { font };
            if figure {
                f = f.features("'tnum' 1");
            }
            let ink = if head { t.ink2 } else if i == 0 && cols > 1 { t.ink2 } else { tone.color };
            let p = prose::<S>(cell, MailInk { font: f, color: ink, ..tone }, t);
            let cellbox = if figure { el().shrink().items_end().child(p) } else { el().grow(1.0).shrink().min_w(0.0).child(p) };
            line = line.child(cellbox.key(format!("c{i}")));
        }
        g = g.child(line);
    }
    g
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
        MessageStatus::Failed(why) => format!("Not sent. {}", crate::plain::plain(None, why, crate::plain::Context::Send)),
    }
}

// ── Bubble (texts) ──────────────────────────────────────────────────────────────────────────

/// How a text message (Google Messages, Fi) is drawn: a messenger bubble in a run.
pub struct BubbleView<'a> {
    pub msg: &'a Msg,
    /// First and last of a run from the same sender: the run's outer corners stay round and
    /// the joined ones tuck in, as a messenger stacks them.
    pub first: bool,
    pub last: bool,
    /// The sender's name above the run (group chats only).
    pub name: bool,
    /// Under the run: delivery state on my latest message, or why one didn't send.
    pub meta: Option<String>,
    pub images: &'a std::collections::BTreeMap<String, Option<rune::image::Image>>,
}

const R: f32 = 18.0;
const TUCK: f32 = 5.0;

/// Corners for a bubble at its place in a run: [top-left, top-right, bottom-right, bottom-left].
fn bubble_corners(mine: bool, first: bool, last: bool) -> [f32; 4] {
    let top = if first { R } else { TUCK };
    let bottom = if last { R } else { TUCK };
    if mine { [R, top, bottom, R] } else { [top, R, R, bottom] }
}

/// One to three emoji and nothing else: drawn large, with no bubble, as messengers do.
pub fn emoji_only(t: &str) -> bool {
    let t = t.trim();
    if t.is_empty() {
        return false;
    }
    let mut n = 0;
    for c in t.chars() {
        match c {
            '\u{200d}' | '\u{fe0f}' | '\u{fe0e}' | ' ' => {}
            '\u{1f3fb}'..='\u{1f3ff}' => {}
            c if (c as u32) >= 0x2190 && !c.is_alphanumeric() => n += 1,
            _ => return false,
        }
    }
    n <= 3
}

/// Web addresses in `t`, as byte ranges and the URL to open.
pub fn find_links(t: &str) -> Vec<(std::ops::Range<usize>, String)> {
    let mut out = Vec::new();
    let mut i = 0;
    for word in t.split_inclusive(char::is_whitespace) {
        let w = word.trim_end();
        let lower = w.to_ascii_lowercase();
        let lead = lower.find("https://").or_else(|| lower.find("http://")).or_else(|| lower.find("www."));
        if let Some(lead) = lead {
            let body = w[lead..].trim_end_matches(['.', ',', ')', '!', '?', ';', ':', '"', '\'']);
            if body.len() > 4 && body.contains('.') {
                let url = if body.to_ascii_lowercase().starts_with("www.") { format!("https://{body}") } else { body.to_owned() };
                out.push((i + lead..i + lead + body.len(), url));
            }
        }
        i += word.len();
    }
    out
}

/// A message's text with its links coloured and pressable.
fn linked_text<S: 'static>(body: &str, font: rune::tok::TextStyle, color: Color, link: Color) -> El {
    let links = find_links(body);
    let mut tx = text(body.to_owned()).font(font).color(color).wrap().shrink().min_w(0.0).selectable(true);
    if !links.is_empty() {
        tx = tx.spans(links.iter().map(|(r, _)| Span::new(r.start, r.end).color(link).underline(link.alpha(0.5))).collect::<Vec<_>>());
        for (r, url) in &links {
            tx = tx.link(rune::Link::new(r.clone(), url.clone()).href(url.clone()));
        }
        tx = tx.on_link(|_: &mut S, url: &str, tx: &mut Tx| {
            let _ = tx.open_url(url);
        });
    }
    tx
}

/// Seven Years' Message, made for texting: both sides in bubbles, runs stacked tight with
/// tucked corners, mine in the accent on the right, theirs on overlay-2 on the left.
pub fn bubble<S: 'static>(v: &BubbleView, key: String, t: &Theme) -> El {
    let m = v.msg;
    let mine = m.from_me;
    let mut c = col().key(key).w_full().gap(2.0);
    c = if mine { c.items_end() } else { c.items_start() };
    let (fill, ink, link_ink) = if mine { (t.sig, t.on_sig, t.on_sig) } else { (t.rise, t.ink, t.sig) };
    let dim = mine && (m.failed() || m.status == MessageStatus::Pending);
    let fill = if dim { fill.alpha(0.55) } else { fill };

    if v.name && !mine {
        c = c.child(el().pl(12.0).pb(2.0).child(text(m.sender.clone()).font(ty::META_500).color(t.ink3)));
    }
    if let Some(q) = &m.quote {
        c = c.child(
            el().max_w(360.0)
                .px(12.0)
                .py(6.0)
                .radius(12.0)
                .border(1.0, t.line2)
                .child(text(q.clone()).font(ty::SM).color(t.ink3).truncate()),
        );
    }
    let files = m.files.len();
    for (i, f) in m.files.iter().enumerate() {
        let alone = m.text.is_empty();
        let first = v.first && i == 0;
        let last = v.last && alone && i + 1 == files;
        let corners = bubble_corners(mine, first, last);
        c = c.child(attachment_view(f, i, corners, fill, ink, mine, v.images, t));
    }
    if !m.text.is_empty() {
        let first = v.first && files == 0;
        if emoji_only(&m.text) {
            c = c.child(
                el().px(4.0).child(text(m.text.trim().to_owned()).font(rune::tok::TextStyle::new(40.0, 400.0).lh(48.0)).selectable(true)),
            );
        } else {
            c = c.child(
                el().max_w_frac(0.75)
                    .max_w(520.0)
                    .px(14.0)
                    .py(8.0)
                    .corners(bubble_corners(mine, first, v.last))
                    .fill(fill)
                    .child(linked_text::<S>(&m.text, ty::MSG, ink, link_ink)),
            );
        }
    }
    if !m.reactions.is_empty() {
        let mut rr = row().gap(2.0).mt(-6.0).px(8.0).h(24.0).center_y().radius(12.0).fill(t.over).border(1.0, t.content).lift(1, t);
        for (e, n, _) in &m.reactions {
            rr = rr.child(text(if *n > 1 { format!("{e} {n}") } else { e.clone() }).font(ty::SM_NUM).color(t.ink2));
        }
        c = c.child(if mine { rr.mr(8.0) } else { rr.ml(8.0) });
    }
    if let Some(meta) = &v.meta {
        let mut line = row()
            .h(16.0)
            .px(4.0)
            .gap(12.0)
            .center_y()
            .child(text(meta.clone()).font(ty::META_NUM).color(if m.failed() { t.bad } else { t.ink3 }));
        if m.failed()
            && let Some(local) = &m.local_id
        {
            line = line
                .child(link(format!("retry/{local}"), "Retry", ty::META_500, t.bad, t))
                .child(link(format!("delete/{local}"), "Delete", ty::META_500, t.ink2, t));
        }
        c = c.child(line);
    }
    c
}

/// The short "Read 3:41 PM" under my latest text.
pub fn delivery_short(m: &Msg) -> String {
    let at = time::clock(m.sent_at);
    match &m.status {
        MessageStatus::Pending => "Sending…".into(),
        MessageStatus::Sent => format!("Sent {at}"),
        MessageStatus::Delivered => format!("Delivered {at}"),
        MessageStatus::Read => format!("Read {at}"),
        MessageStatus::Failed(_) => delivery(m),
    }
}

// ── Thread ──────────────────────────────────────────────────────────────────────────────────

/// One item in a conversation: a day divider, the unread marker, the jump control or a message.
pub enum ThreadItem<'a> {
    Day(String),
    /// A time between runs after a pause (texts).
    Time(String),
    /// A text bubble, with the space above it.
    Bubble(BubbleView<'a>, f32),
    Fresh,
    Jump(String),
    Msg(MsgView<'a>),
    /// A run of a coding agent's tool calls, folded into one line.
    Tools(ToolsView<'a>),
}

/// A run of tool calls and which parts of it are unfolded.
pub struct ToolsView<'a> {
    pub calls: Vec<&'a Msg>,
    pub unfolded: &'a std::collections::BTreeSet<String>,
}

/// Lines of output shown before "Show all".
const OUTPUT_LINES: usize = 14;

/// "Ran 3 commands, read 2 files": what a run of tool calls did, in order of first use.
fn tools_summary(calls: &[shhh_ai::agents::ToolCall]) -> String {
    let mut seen: Vec<(&str, usize)> = Vec::new();
    for c in calls {
        match seen.iter_mut().find(|(v, _)| *v == c.verb) {
            Some((_, n)) => *n += 1,
            None => seen.push((c.verb, 1)),
        }
    }
    let plural = |n: usize, one: &str, many: &str| if n == 1 { format!("1 {one}") } else { format!("{n} {many}") };
    let parts: Vec<String> = seen
        .iter()
        .enumerate()
        .map(|(i, (verb, n))| {
            let verb = if i == 0 { verb.to_string() } else { verb.to_lowercase() };
            let what = match verb.to_lowercase().as_str() {
                "ran" => plural(*n, "command", "commands"),
                "read" | "edited" | "wrote" => plural(*n, "file", "files"),
                "searched" | "listed" | "fetched" => plural(*n, "time", "times").replace("1 time", "once"),
                _ if *n == 1 => String::new(),
                _ => format!("{n} times"),
            };
            if what.is_empty() { verb } else { format!("{verb} {what}") }
        })
        .collect();
    parts.join(", ")
}

/// One tool call: what it did and on what, and its output when unfolded.
fn tool_row(m: &Msg, call: shhh_ai::agents::ToolCall, unfolded: &std::collections::BTreeSet<String>, t: &Theme) -> El {
    let open_key = format!("o/{}", m.id);
    let open = unfolded.contains(&open_key);
    let has_out = !call.output.trim().is_empty();
    let mut line = row()
        .key(format!("call/{}", m.id))
        .h(28.0)
        .gap(8.0)
        .px(6.0)
        .mx(-6.0)
        .radius(6.0)
        .center_y()
        .min_w(0.0)
        .child(text(call.verb.to_owned()).font(ty::SM_500).color(if call.failed { t.bad } else { t.ink2 }));
    if !call.detail.is_empty() {
        line = line.child(text(call.detail.to_owned()).font(ty::CODE).color(t.ink).truncate().shrink().min_w(0.0));
    }
    if call.failed {
        line = line.child(text("failed").font(ty::META_500).color(t.bad));
    }
    if has_out {
        line = line
            .child(icon(if open { Glyph::Chevron } else { Glyph::Fold }, 12.0, t.ink3))
            .role("button")
            .label(if open { "Hide output" } else { "Show output" })
            .focusable(true)
            .cursor(Cursor::Pointer)
            .hover_fill(t.hov);
    }
    let mut c = col().key(format!("tool/{}", m.id)).w_full().min_w(0.0).child(line);
    if open && has_out {
        let full_key = format!("f/{}", m.id);
        let full = unfolded.contains(&full_key);
        let lines: Vec<&str> = call.output.lines().collect();
        let shown = if full || lines.len() <= OUTPUT_LINES { call.output.to_owned() } else { lines[..OUTPUT_LINES].join("\n") };
        let mut out = col()
            .key("out")
            .w_full()
            .mt(4.0)
            .mb(6.0)
            .px(14.0)
            .py(10.0)
            .gap(6.0)
            .radius(8.0)
            .fill(t.hov)
            .border(0.5, t.line)
            .child(text(shown).font(ty::CODE).color(if call.failed { t.bad } else { t.ink2 }).wrap().min_w(0.0).selectable(true));
        if lines.len() > OUTPUT_LINES {
            let label = if full { "Show less".to_owned() } else { format!("Show all {} lines", lines.len()) };
            out = out.child(link(format!("all/{}", m.id), &label, ty::META_500, t.sig, t));
        }
        c = c.child(out);
    }
    c
}

/// A run of tool calls: one folded line ("Ran 3 commands, edited 2 files"), unfolding to a row
/// per call. A single call is its own row.
pub fn tools(v: &ToolsView, t: &Theme) -> El {
    let calls: Vec<(&Msg, shhh_ai::agents::ToolCall)> =
        v.calls.iter().filter_map(|m| shhh_ai::agents::tool_call(&m.text).map(|c| (*m, c))).collect();
    let Some((first, _)) = calls.first() else { return el() };
    // Tool runs sit closer to the words around them than messages do to each other.
    let mut c = col().key(format!("tools/{}", first.id)).w_full().max_w(680.0).min_w(0.0).my(-14.0);
    if calls.len() == 1 {
        let (m, call) = calls[0];
        return c.child(tool_row(m, call, v.unfolded, t));
    }
    let group_key = format!("g/{}", first.id);
    let open = v.unfolded.contains(&group_key);
    let failed = calls.iter().filter(|(_, c)| c.failed).count();
    let list: Vec<shhh_ai::agents::ToolCall> = calls.iter().map(|(_, c)| *c).collect();
    let mut head = row()
        .key("head")
        .h(28.0)
        .gap(8.0)
        .px(6.0)
        .mx(-6.0)
        .radius(6.0)
        .center_y()
        .role("button")
        .label(if open { "Hide steps" } else { "Show steps" })
        .focusable(true)
        .cursor(Cursor::Pointer)
        .hover_fill(t.hov)
        .child(text(tools_summary(&list)).font(ty::SM_500).color(t.ink2).truncate().shrink().min_w(0.0));
    if failed > 0 {
        head = head.child(text(format!("{failed} failed")).font(ty::META_500).color(t.bad));
    }
    head = head.child(icon(if open { Glyph::Chevron } else { Glyph::Fold }, 12.0, t.ink3));
    c = c.child(head);
    if open {
        let mut list = col().key("calls").w_full().min_w(0.0).ml(6.0).pl(12.0).border_sides([0.0, 0.0, 0.0, 1.0], t.line);
        for (m, call) in calls {
            list = list.child(tool_row(m, call, v.unfolded, t));
        }
        c = c.child(list);
    }
    c
}

pub fn thread<S: 'static>(items: Vec<ThreadItem>, t: &Theme) -> El {
    // Texts space their own runs; everything else keeps Seven Years' 32 between messages.
    let texts = items.iter().any(|i| matches!(i, ThreadItem::Bubble(..)));
    let mut c = col().key("thread").w_full().gap(if texts { 0.0 } else { 32.0 });
    for (i, it) in items.into_iter().enumerate() {
        c = c.child(match it {
            ThreadItem::Day(d) => el()
                .key(format!("day/{d}"))
                .w_full()
                .py(if texts { 16.0 } else { 4.0 })
                .justify_center()
                .child(text(d).font(ty::META_NUM_500).color(t.ink3)),
            ThreadItem::Time(at) => el()
                .key(format!("time/{i}"))
                .w_full()
                .pt(16.0)
                .pb(4.0)
                .justify_center()
                .child(text(at).font(ty::META_NUM).color(t.ink3)),
            ThreadItem::Bubble(v, above) => el().w_full().pt(above).child(bubble::<S>(&v, format!("msg/{}", v.msg.id), t)),
            ThreadItem::Fresh => row()
                .key("fresh")
                .w_full()
                .h(16.0)
                .my(if texts { 12.0 } else { 0.0 })
                .gap(12.0)
                .center_y()
                .child(text("New").font(ty::META_500).color(t.unread))
                .child(el().grow(1.0).h(1.0).fill(t.unread.alpha(0.5))),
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
                    .fill(t.over)
                    .border(0.5, t.line2)
                    .lift(2, t)
                    .hover_fill(t.over.brightness(if t.dark { 1.1 } else { 0.97 }))
                    .on_press(|_: &mut S, tx: &mut Tx| tx.scroll_to_bottom("conv/scroll"))
                    .child(icon(Glyph::Down, 16.0, t.ink2))
                    .child(text(label).font(ty::SM_500).color(t.ink)),
            ),
            ThreadItem::Msg(v) => message::<S>(&v, format!("msg/{}", v.msg.id), t),
            ThreadItem::Tools(v) => tools(&v, t),
        });
        let _ = i;
    }
    c
}

/// Renders an image, video, audio clip, or generic file attachment inside a message or bubble.
#[allow(clippy::too_many_arguments)]
pub fn attachment_view(
    f: &crate::model::File,
    i: usize,
    corners: [f32; 4],
    fill: Color,
    ink: Color,
    mine: bool,
    images: &std::collections::BTreeMap<String, Option<rune::image::Image>>,
    t: &Theme,
) -> El {
    use crate::model::MediaKind;
    let img = matches!(f.kind, MediaKind::Image | MediaKind::Video)
        .then(|| images.get(&f.remote).cloned().flatten())
        .flatten();
    let has_remote = !f.remote.is_empty();

    match f.kind {
        MediaKind::Image => match img {
            Some(img) => {
                let [w, h] = img.intrinsic_size().unwrap_or([280.0, 200.0]);
                let k = (320.0 / w).min(360.0 / h).min(1.0);
                let mut e = el()
                    .key(format!("img{i}"))
                    .w((w * k).max(64.0))
                    .h((h * k).max(64.0))
                    .corners(corners)
                    .fill(t.rise)
                    .role("img")
                    .label(f.name.clone())
                    .pixels_fit(img.pixels(), rune::SurfaceFit::Fill);
                if has_remote {
                    e = e.cursor(Cursor::Pointer);
                }
                e
            }
            None => {
                let mut e = el()
                    .key(format!("img{i}"))
                    .w(240.0)
                    .h(168.0)
                    .corners(corners)
                    .fill(t.rise)
                    .center()
                    .role("img")
                    .label(f.name.clone())
                    .child(icon(Glyph::Image, 16.0, t.ink3));
                if has_remote {
                    e = e.cursor(Cursor::Pointer);
                }
                e
            }
        },
        MediaKind::Video => {
            let (vw, vh) = match &img {
                Some(im) => {
                    let [w, h] = im.intrinsic_size().unwrap_or([320.0, 180.0]);
                    let k = (320.0 / w).min(240.0 / h).min(1.0);
                    ((w * k).max(200.0), (h * k).max(120.0))
                }
                None => (280.0, 164.0),
            };
            let play_badge = el()
                .size(44.0, 44.0)
                .radius(22.0)
                .fill(t.scrim)
                .center()
                .child(icon(Glyph::Play, 16.0, t.on_ink));
            let label_bar = row()
                .w_full()
                .px(10.0)
                .py(6.0)
                .gap(6.0)
                .center_y()
                .fill(t.scrim)
                .child(icon(Glyph::Video, 12.0, t.on_ink))
                .child(text(f.name.clone()).font(ty::META_500).color(t.on_ink).shrink().min_w(0.0).truncate())
                .child(spacer())
                .child(text(time::size(f.size)).font(ty::META_NUM).color(t.on_ink.alpha(0.8)));
            let mut card = col()
                .key(format!("vid{i}"))
                .w(vw)
                .h(vh)
                .corners(corners)
                .fill(t.rise)
                .border(0.5, t.line)
                .role("button")
                .label(format!("Play video {}", f.name))
                .child(el().w_full().grow(1.0).center().child(play_badge))
                .child(label_bar);
            if let Some(im) = img {
                card = card.pixels_fit(im.pixels(), rune::SurfaceFit::Fill);
            }
            if has_remote {
                card = card.cursor(Cursor::Pointer);
            }
            card
        }
        MediaKind::Audio => {
            let mut pill = row()
                .key(format!("aud{i}"))
                .min_w(220.0)
                .max_w(320.0)
                .pl(10.0)
                .pr(14.0)
                .py(8.0)
                .gap(10.0)
                .center_y()
                .corners(corners)
                .fill(fill)
                .border(0.5, t.line)
                .role("button")
                .label(format!("Play audio {}", f.name))
                .child(
                    el().size(28.0, 28.0)
                        .radius(14.0)
                        .fill(if mine { ink.alpha(0.18) } else { t.rise })
                        .center()
                        .child(icon(Glyph::Play, 12.0, ink)),
                )
                .child(
                    col()
                        .shrink()
                        .min_w(0.0)
                        .child(
                            row()
                                .gap(5.0)
                                .center_y()
                                .child(icon(Glyph::Audio, 12.0, if mine { ink.alpha(0.8) } else { t.ink2 }))
                                .child(text(f.name.clone()).font(ty::UI_500).color(ink).shrink().min_w(0.0).truncate()),
                        )
                        .child(text(time::size(f.size)).font(ty::META_NUM).color(if mine { ink.alpha(0.75) } else { t.ink3 })),
                );
            if has_remote {
                pill = pill.cursor(Cursor::Pointer).hover_fill(if mine { fill } else { t.rise });
            }
            pill
        }
        MediaKind::File => {
            let mut pill = row()
                .key(format!("file{i}"))
                .max_w(320.0)
                .pl(12.0)
                .pr(16.0)
                .py(10.0)
                .gap(10.0)
                .center_y()
                .corners(corners)
                .fill(fill)
                .border(0.5, t.line)
                .role("button")
                .label(format!("Open {}", f.name))
                .child(icon(Glyph::File, 16.0, ink))
                .child(
                    col()
                        .shrink()
                        .min_w(0.0)
                        .child(text(f.name.clone()).font(ty::UI_500).color(ink).truncate())
                        .child(text(time::size(f.size)).font(ty::META_NUM).color(if mine { ink.alpha(0.75) } else { t.ink3 })),
                );
            if has_remote {
                pill = pill.cursor(Cursor::Pointer).hover_fill(if mine { fill } else { t.rise });
            }
            pill
        }
    }
}
