//! The screens: the main window (wide and narrow), the scope menu, search, the conversation,
//! the palette, settings, connecting an account and first run. Every piece is one of the 13
//! components in `comp`, so the screens only arrange them.

use rune::{Align, Color, Cursor, Cx, El, Key, Tx, col, el, row, spacer, text, text_input};
use shhh_core::{AccountState, Channel};

use super::comp::{
    self, ComposerItem, Empty, HeadItem, Kind, Lift, ListEntry, MsgView, NoticeItem, OptionItem, RowItem, ThreadItem,
    Tone, button, card, channel, composer_with_drawer, conv_header, count_pill, icon, icon_button, inbox_list,
    key_chip, link, menu_card, option, setting_row, settings_card, switch, update_pill, waiting_dots,
};
use super::icons::{Brand, Glyph};
use super::theme::{Theme, ty};
use super::time;
use crate::model::{self, Action, Scope};
use crate::plain::{self, Context};
use crate::{AiAnswer, Connect, LIST_W, LatestVersion, NARROW, Overlay, State, Summary, ThemePref};

pub fn view(s: &State, cx: &mut Cx<State>) -> El {
    let dark = match s.theme {
        ThemePref::System => cx.system_dark(),
        ThemePref::Light => false,
        ThemePref::Dark => true,
    };
    let t = Theme::of(dark);
    let (w, _) = cx.window_size();
    let narrow = w < NARROW;
    // macOS draws its window controls over the top-left of the content.
    let lead = cx.titlebar_inset();

    let base = if s.first_run() {
        first_run(s, &t)
    } else if s.loading {
        col().w_full().h_full().px(24.0).pb(24.0).child(spacer()).child(idle_composer(s, &t))
    } else if !s.expanded_view {
        thin_view(s, lead, &t)
    } else if narrow {
        if s.narrow_conv && s.current().is_some() {
            conversation(s, true, lead, &t)
        } else {
            col()
                .w_full()
                .h_full()
                .fill(t.side)
                .child(el().w_full().grow(1.0).min_h(0.0).child(list(s, lead, &t)))
                .child(el().w_full().px(12.0).pb(12.0).pt(4.0).child(idle_composer(s, &t)))
        }
    } else {
        row()
            .w_full()
            .h_full()
            .child(
                el().w(LIST_W)
                    .h_full()
                    .min_h(0.0)
                    .fill(t.side)
                    .border_sides([0.0, 0.5, 0.0, 0.0], t.line)
                    .child(list(s, lead, &t)),
            )
            .child(el().grow(1.0).shrink().min_w(0.0).h_full().min_h(0.0).fill(t.content).child(conversation(s, false, 0.0, &t)))
    };

    let mut root = el()
        .w_full()
        .h_full()
        .fill(t.bg)
        .on_key_preview(|s: &mut State, ev: &rune::KeyEvent, tx: &mut Tx| {
            if ev.mods.cmd || ev.mods.ctrl || ev.key == Key::Escape { s.key(ev, tx) } else { false }
        })
        .child(base);
    if !s.loading
        && let Some(version) = s.update_available()
    {
        root = root.child(update_pill(version, s.updating, s.hold.is_some(), &t));
    }
    if let Some(o) = &s.overlay {
        root = root.child(overlay(s, o, &t));
    }
    root
}

// ── List ────────────────────────────────────────────────────────────────────────────────────

fn notices(s: &State) -> Vec<NoticeItem> {
    let mut out = Vec::new();
    if let Some(c) = &s.catch_up {
        out.push(NoticeItem { key: "catchup".into(), alert: false, text: c.clone(), action: None, dismiss: true });
    }
    let troubled: Vec<_> = s
        .accounts
        .iter()
        .filter(|a| matches!(a.state, AccountState::NeedsSignIn(_) | AccountState::Degraded(_)))
        .filter(|a| !s.dismissed.contains(a.id.as_str()))
        .collect();
    if troubled.len() >= 3 {
        out.push(NoticeItem {
            key: "attention".into(),
            alert: true,
            text: format!("{} accounts need attention.", troubled.len()),
            action: Some("Open accounts".into()),
            dismiss: false,
        });
    } else {
        for a in troubled {
            let name = plain::account_name(a, !s.account_label(&a.id).is_empty());
            let why = |w: &str| plain::plain(Some(plain::network(a)), w, Context::Account);
            let (text, action) = match &a.state {
                AccountState::NeedsSignIn(_) => (format!("{name} is signed out."), "Sign in again"),
                AccountState::Degraded(w) if a.channel == Channel::Discord => (why(w), "Open in Discord"),
                AccountState::Degraded(w) => (why(w), "Try again"),
                _ => continue,
            };
            out.push(NoticeItem { key: a.id.as_str().to_owned(), alert: true, text, action: Some(action.into()), dismiss: false });
        }
    }
    if !s.accounts.is_empty() && s.accounts.iter().all(|a| a.state == AccountState::Offline) {
        out.push(NoticeItem {
            key: "offline".into(),
            alert: false,
            text: "You're offline. You can still read, search and draft.".into(),
            action: None,
            dismiss: false,
        });
    } else if s.accounts.iter().any(|a| a.state == AccountState::Connecting && s.was_live.contains(&a.id)) {
        out.push(NoticeItem { key: "connecting".into(), alert: false, text: "Reconnecting.".into(), action: None, dismiss: false });
    }
    if s.accounts.iter().any(|a| a.loading) {
        out.push(NoticeItem {
            key: "loading".into(),
            alert: false,
            text: "Loading older conversations. What is here already works.".into(),
            action: None,
            dismiss: false,
        });
    }
    if s.searching && !s.search.text.trim().is_empty() {
        out.push(NoticeItem {
            key: "searching".into(),
            alert: false,
            text: "Searching everything, archived included.".into(),
            action: None,
            dismiss: false,
        });
    }
    out
}

fn list(s: &State, lead: f32, t: &Theme) -> El {
    let title = s.scope.title(&s.accounts);
    let count = match s.scope {
        Scope::Inbox | Scope::Unread => s.unread_total(),
        _ => s.visible().iter().filter(|c| c.hot()).map(|c| c.unread.min(99)).sum(),
    };
    let q = s.search.text.trim().to_owned();
    let mut entries = Vec::new();
    let mut empty = None;
    if s.searching && !q.is_empty() {
        let names = s.name_matches(&q);
        if !names.is_empty() {
            entries.push(ListEntry::Group("Conversations".into()));
            for c in names.iter().take(5) {
                entries.push(ListEntry::Row(row_item(s, c)));
            }
        }
        if !s.hits.is_empty() {
            entries.push(ListEntry::Group("Messages".into()));
            for h in &s.hits {
                let Some(c) = s.convo(&h.thread) else { continue };
                let mut it = row_item(s, c);
                it.time = time::age(h.at, s.now);
                it.who = if h.from_me { "You".into() } else if c.is_group() || c.is_email() { h.sender.clone() } else { String::new() };
                it.subject = String::new();
                it.draft = false;
                it.failed = false;
                it.hit = Some(h.parts.clone());
                it.unread = 0;
                it.dot = false;
                entries.push(ListEntry::Row(it));
            }
        }
        if entries.is_empty() {
            empty = Some(Empty {
                big: format!("Nothing matches “{q}”."),
                sub: "Searched every channel, archived included.".into(),
                action: None,
            });
        }
    } else {
        let v = s.visible();
        for c in &v {
            entries.push(ListEntry::Row(row_item(s, c)));
        }
        if v.is_empty() {
            empty = Some(match &s.scope {
                Scope::Inbox => Empty { big: "Inbox is clear.".into(), sub: String::new(), action: None },
                Scope::Unread => Empty { big: "You're caught up.".into(), sub: "Nothing unread anywhere.".into(), action: None },
                Scope::Archived => Empty { big: "Nothing archived.".into(), sub: String::new(), action: None },
                _ => Empty { big: "Nothing here yet.".into(), sub: String::new(), action: Some("New message") },
            });
        }
    }
    let mut c = el().w_full().h_full().child(inbox_list(s, &title, count, &notices(s), entries, empty, lead, t));
    if s.scope_open {
        c = c.child(scope_menu(s, t));
    }
    c
}

fn row_item(s: &State, c: &model::Convo) -> RowItem {
    let selected = s.selected.as_ref() == Some(&c.id);
    RowItem::from_convo(c, s.now, &s.account_label(&c.account), selected)
}

/// The scope control's menu: what the list shows.
fn scope_menu(s: &State, t: &Theme) -> El {
    let mut opts = col().w_full().padding(6.0).gap(1.0);
    let add = |opts: El, key: String, it: OptionItem, scope: Scope| {
        let sc = scope.clone();
        opts.child(option(key, &it, t).on_press(move |s: &mut State, tx: &mut Tx| s.set_scope(sc.clone(), tx)))
    };
    let item = |label: &str, glyph: Option<Glyph>, ch: Option<Channel>, key: &str, scope: &Scope, count: u32| OptionItem {
        label: label.into(),
        glyph,
        channel: ch.map(Into::into),
        key: key.into(),
        selected: &s.scope == scope,
        count: if count > 0 { count.to_string() } else { String::new() },
        ..OptionItem::default()
    };
    let unread_in = |f: &dyn Fn(&model::Convo) -> bool| -> u32 {
        s.convos.iter().filter(|c| !c.archived && c.hot() && f(c)).map(|c| c.unread.min(99)).sum()
    };
    opts = add(opts, "scope/inbox".into(), item("Inbox", Some(Glyph::Inbox), None, "⌘1", &Scope::Inbox, s.unread_total()), Scope::Inbox);
    opts = add(opts, "scope/unread".into(), item("Unread", Some(Glyph::Dot), None, "⌘2", &Scope::Unread, 0), Scope::Unread);
    opts = opts.child(el().w_full().h(0.5).my(4.0).fill(t.line));
    for (i, ch) in model::CHANNELS.iter().enumerate() {
        let accounts: Vec<_> = s.accounts.iter().filter(|a| a.channel == *ch).collect();
        // Fi has no account of its own: its texts come through the Google Messages pairing.
        if accounts.is_empty() && !s.convos.iter().any(|c| c.channel == *ch) {
            continue;
        }
        let sc = Scope::Channel(*ch);
        let key = format!("⌘{}", i + 3);
        opts = add(opts, format!("scope/{}", model::short(*ch)), item(model::short(*ch), None, Some(*ch), &key, &sc, unread_in(&|c| c.channel == *ch)), sc);
        if accounts.len() > 1 {
            for a in accounts {
                let sc = Scope::Account(a.id.clone());
                let mut it = item(&a.label, None, None, "", &sc, unread_in(&|c| c.account == a.id));
                it.indent = true;
                opts = add(opts, format!("scope/{}", a.id.as_str()), it, sc);
            }
        }
    }
    opts = opts.child(el().w_full().h(0.5).my(4.0).fill(t.line));
    opts = add(opts, "scope/archived".into(), item("Archived", Some(Glyph::Archive), None, "⌘8", &Scope::Archived, 0), Scope::Archived);
    menu_card(t)
        .key("scope/menu")
        .role("listbox")
        .label("Show")
        .w(260.0)
        .absolute(12.0, 50.0)
        .modal(true, |s: &mut State| s.scope_open = false)
        .child(opts)
}

// ── Thin Composer + Drawers (primary mode) ──────────────────────────────────────────────────

fn build_thread_items<'a>(s: &'a State, c: &'a model::Convo) -> Vec<ThreadItem<'a>> {
    let email = c.is_email();
    let msgs = s.messages.get(&c.id).map(Vec::as_slice).unwrap_or(&[]);
    let mut items = Vec::new();
    let mut day = None;
    let mut run: Vec<&model::Msg> = Vec::new();
    for (i, m) in msgs.iter().enumerate() {
        let d = time::day_key(m.sent_at);
        if day != Some(d) {
            day = Some(d);
            items.push(ThreadItem::Day(time::day_label(m.sent_at, s.now)));
        }
        if s.fresh_from.as_deref() == Some(m.id.as_str()) {
            items.push(ThreadItem::Fresh);
        }
        let next = msgs.get(i + 1);
        let plain = |x: &model::Msg| x.kind == model::MsgKind::Text && x.files.is_empty() && x.reactions.is_empty() && !x.failed();
        let same = |a: &model::Msg, b: &model::Msg| a.from_me == b.from_me && a.sender == b.sender && b.sent_at.abs_diff(a.sent_at) < 600;
        let last = next.is_none_or(|n| {
            !same(m, n) || time::day_key(n.sent_at) != d || email || s.fresh_from.as_deref() == Some(n.id.as_str()) || n.quote.is_some()
        });
        if !last && plain(m) && !email {
            run.push(m);
            continue;
        }
        let extra = std::mem::take(&mut run);
        let first_of_run = extra.first().copied().unwrap_or(m);
        let prev = msgs.iter().position(|x| x.id == first_of_run.id).and_then(|p| p.checked_sub(1)).and_then(|p| msgs.get(p));
        let first = prev.is_none_or(|p| !same(p, first_of_run) || time::day_key(p.sent_at) != d);
        let name = email || (first && !m.from_me);
        let meta = if m.from_me || m.failed() { Some(comp::delivery(m)) } else { None };
        let quotes_open = s.quotes_open.contains(&m.id);
        let revealed = s.spoilers.contains(&m.id);
        items.push(ThreadItem::Msg(MsgView { msg: m, name, meta, channel: c.channel, extra, quotes_open, revealed }));
    }
    items
}

fn thin_top_drawer(s: &State, t: &Theme) -> Option<El> {
    if let Some(ans) = &s.ai_answer {
        let (question, body) = match ans {
            AiAnswer::Thinking(q) => (
                q.clone(),
                row()
                    .w_full()
                    .px(16.0)
                    .py(14.0)
                    .gap(10.0)
                    .center_y()
                    .child(waiting_dots(t))
                    .child(text("Thinking…").font(ty::SM).color(t.ink3)),
            ),
            AiAnswer::Ready { question, answer } => (
                question.clone(),
                col()
                    .w_full()
                    .px(16.0)
                    .py(12.0)
                    .max_h(360.0)
                    .scroll(rune::ScrollSpec { stick_bottom: false })
                    .scroll_edge_fade(12.0)
                    .child(text(answer.clone()).font(ty::READ).color(t.ink).wrap().selectable(true)),
            ),
            AiAnswer::Failed { question, error } => (
                question.clone(),
                el().w_full()
                    .px(16.0)
                    .py(12.0)
                    .child(text(error.clone()).font(ty::SM).color(t.bad).wrap()),
            ),
        };
        let head = row()
            .w_full()
            .min_h(44.0)
            .pl(16.0)
            .pr(8.0)
            .gap(8.0)
            .center_y()
            .border_sides([0.0, 0.0, 0.5, 0.0], t.line)
            .child(channel(Brand::Ai, Tone::Color, 16.0, t))
            .child(text(question).font(ty::UI_500).color(t.ink).grow(1.0).shrink().truncate())
            .child(
                icon_button("drawer/expand", "Expand full view (⌘E)", Glyph::Open, t.ink2, t)
                    .on_press(|s: &mut State, tx: &mut Tx| s.set_expanded(true, tx)),
            )
            .child(icon_button("drawer/close", "Close drawer", Glyph::X, t.ink2, t).on_press(|s: &mut State| s.close_drawer()));
        return Some(
            col()
                .key("thin/drawer")
                .role("region")
                .label("AI answer")
                .left_frac(0.0)
                .right_frac(0.0)
                .bottom_frac(0.0)
                .mb(24.0)
                .pb(28.0)
                .corners([24.0, 24.0, 0.0, 0.0])
                .clip_corners([24.0, 24.0, 0.0, 0.0])
                .fill(t.over)
                .border(0.5, t.line2)
                .lift(2, t)
                .child(head)
                .child(body),
        );
    }

    if s.drawer_open
        && let Some(c) = s.current()
    {
        let label = s.account_label(&c.account);
        let source = if c.channel == Channel::Ai { c.brand().name().to_owned() } else { model::short(c.channel).to_owned() };
        let meta = if label.is_empty() { source } else { format!("{source} · {label}") };
        let id_pin = c.id.clone();
        let id_mute = c.id.clone();
        let id_unread = c.id.clone();
        let id_arch = c.id.clone();
        let head = row()
            .w_full()
            .min_h(44.0)
            .pl(16.0)
            .pr(8.0)
            .gap(8.0)
            .center_y()
            .border_sides([0.0, 0.0, 0.5, 0.0], t.line)
            .child(channel(c.brand(), Tone::Color, 16.0, t))
            .child(text(c.title.clone()).font(ty::UI_600).color(t.ink).shrink().truncate())
            .child(text(meta).font(ty::META).color(t.ink3).shrink().truncate())
            .child(spacer())
            .child(
                icon_button("drawer/pin", if c.pinned { "Unpin" } else { "Pin" }, Glyph::Pin, t.ink2, t)
                    .on_press(move |s: &mut State, tx: &mut Tx| s.act(&id_pin, Action::Pin, tx)),
            )
            .child(
                icon_button("drawer/mute", if c.muted { "Unmute" } else { "Mute" }, Glyph::Mute, t.ink2, t)
                    .on_press(move |s: &mut State, tx: &mut Tx| s.act(&id_mute, Action::Mute, tx)),
            )
            .child(
                icon_button("drawer/unread", "Mark unread", Glyph::Unread, t.ink2, t)
                    .on_press(move |s: &mut State, tx: &mut Tx| s.act(&id_unread, Action::MarkUnread, tx)),
            )
            .child(
                icon_button("drawer/archive", "Archive", Glyph::Archive, t.ink2, t)
                    .on_press(move |s: &mut State, tx: &mut Tx| s.act(&id_arch, Action::Archive, tx)),
            )
            .child(
                icon_button("drawer/expand", "Open in full window (⌘E)", Glyph::Open, t.ink2, t)
                    .on_press(|s: &mut State, tx: &mut Tx| s.set_expanded(true, tx)),
            )
            .child(icon_button("drawer/close", "Close drawer", Glyph::X, t.ink2, t).on_press(|s: &mut State| s.close_drawer()));
        let items = build_thread_items(s, c);
        let thread_scroll = col()
            .key("conv/scroll")
            .w_full()
            .max_h(380.0)
            .px(16.0)
            .py(10.0)
            .scroll(rune::ScrollSpec { stick_bottom: true })
            .scroll_edge_fade(12.0)
            .child(comp::thread(items, t));
        return Some(
            col()
                .key("thin/drawer")
                .role("region")
                .label(format!("Conversation with {}", c.title))
                .left_frac(0.0)
                .right_frac(0.0)
                .bottom_frac(0.0)
                .mb(24.0)
                .pb(28.0)
                .corners([24.0, 24.0, 0.0, 0.0])
                .clip_corners([24.0, 24.0, 0.0, 0.0])
                .fill(t.over)
                .border(0.5, t.line2)
                .lift(2, t)
                .child(head)
                .child(thread_scroll),
        );
    }

    if let Some(note) = &s.status_note {
        let mut bar = row()
            .key("thin/status")
            .role("status")
            .left_frac(0.0)
            .right_frac(0.0)
            .bottom_frac(0.0)
            .mb(24.0)
            .pt(10.0)
            .pb(32.0)
            .px(16.0)
            .gap(10.0)
            .center_y()
            .corners([20.0, 20.0, 0.0, 0.0])
            .clip_corners([20.0, 20.0, 0.0, 0.0])
            .fill(t.over)
            .border(0.5, t.line2)
            .lift(2, t)
            .child(text(note.clone()).font(ty::SM).color(t.ink2).grow(1.0).shrink().truncate());
        if !s.undo.is_empty() {
            bar = bar.child(link("thin/undo", "Undo", ty::SM_500, t.sig, t).on_press(|s: &mut State, tx: &mut Tx| s.undo(tx)));
        }
        bar = bar.child(icon_button("thin/status-x", "Dismiss", Glyph::X, t.ink3, t).on_press(|s: &mut State| s.status_note = None));
        return Some(bar);
    }

    None
}

fn thin_view(s: &State, lead: f32, t: &Theme) -> El {
    let unread = s.unread_total();
    let troubled = s
        .accounts
        .iter()
        .filter(|a| matches!(a.state, AccountState::NeedsSignIn(_) | AccountState::Degraded(_)))
        .count();

    let mut top = row()
        .key("thin/bar")
        .w_full()
        .h(52.0)
        .pl(if lead > 0.0 { lead + 8.0 } else { 20.0 })
        .pr(16.0)
        .gap(10.0)
        .center_y()
        .child(text("Shhh").font(ty::TITLE).color(t.ink));

    if unread > 0 {
        top = top.child(
            row()
                .key("thin/unread")
                .role("button")
                .label(format!("{unread} unread. Open next unread"))
                .focusable(true)
                .cursor(Cursor::Pointer)
                .h(28.0)
                .px(10.0)
                .gap(6.0)
                .center_y()
                .radius(14.0)
                .fill(t.hov)
                .border(0.5, t.line)
                .hover_fill(t.rise)
                .focus_ring(1.5, 1.0, t.focus)
                .on_press(|s: &mut State, tx: &mut Tx| s.open_next_unread(tx))
                .child(count_pill(unread, t))
                .child(text("unread").font(ty::SM).color(t.ink2)),
        );
    }
    if troubled > 0 {
        top = top.child(
            row()
                .key("thin/alert")
                .role("button")
                .label("Account needs attention")
                .focusable(true)
                .cursor(Cursor::Pointer)
                .h(28.0)
                .px(10.0)
                .gap(6.0)
                .center_y()
                .radius(14.0)
                .fill(t.bad.alpha(t.tint))
                .on_press(|s: &mut State| s.open_settings())
                .child(icon(Glyph::Alert, 12.0, t.bad))
                .child(text(if troubled == 1 { "1 account needs attention".into() } else { format!("{troubled} accounts need attention") }).font(ty::META_500).color(t.bad)),
        );
    }
    if s.hold.is_some() {
        top = top.child(
            row()
                .key("thin/hold")
                .role("button")
                .label("Stop holding notifications")
                .focusable(true)
                .cursor(Cursor::Pointer)
                .h(28.0)
                .px(10.0)
                .gap(6.0)
                .center_y()
                .radius(14.0)
                .fill(t.hov)
                .on_press(|s: &mut State| s.toggle_hold())
                .child(icon(Glyph::Hold, 12.0, t.ink2))
                .child(text("Holding").font(ty::META).color(t.ink2)),
        );
    }

    top = top.child(spacer()).child(
        row()
            .key("thin/expand")
            .role("button")
            .label("Expand full inbox")
            .focusable(true)
            .cursor(Cursor::Pointer)
            .h(28.0)
            .pl(12.0)
            .pr(6.0)
            .gap(8.0)
            .center_y()
            .radius(14.0)
            .border(0.5, t.line2)
            .hover_fill(t.hov)
            .press_fill(t.rise)
            .focus_ring(1.5, 1.0, t.focus)
            .on_press(|s: &mut State, tx: &mut Tx| s.set_expanded(true, tx))
            .child(text("Inbox").font(ty::SM_500).color(t.ink))
            .child(key_chip("⌘E", t)),
    );

    let placeholder = if s.drawer_open && s.ai_answer.is_none()
        && let Some(c) = s.current()
    {
        format!("Reply to {} · or / for commands", c.title)
    } else {
        "Ask AI, or type / for commands (⌘K)".into()
    };
    let mut it = ComposerItem {
        placeholder,
        ai: s.draft_ai,
        send_key_hint: "↵",
        ..ComposerItem::default()
    };
    if let Some(e) = &s.error {
        it.note = Some((e.clone(), t.bad));
    }

    let drawer = thin_top_drawer(s, t);
    let stage = col()
        .w_full()
        .max_w(680.0)
        .self_center()
        .px(24.0)
        .pb(32.0)
        .child(composer_with_drawer(s, &it, drawer, t));

    col()
        .key("thin")
        .role("main")
        .label("Shhh composer")
        .w_full()
        .h_full()
        .fill(t.content)
        .child(top)
        .child(spacer())
        .child(stage)
}

// ── Conversation ────────────────────────────────────────────────────────────────────────────

fn idle_composer(s: &State, t: &Theme) -> El {
    let it = ComposerItem {
        placeholder: "Type / for commands, or ⌘K".into(),
        send_key_hint: "↵",
        ..ComposerItem::default()
    };
    el().w_full().max_w(712.0).self_center().child(comp::composer(s, &it, t))
}

fn conversation(s: &State, narrow: bool, lead: f32, t: &Theme) -> El {
    let frame = col().key("conv").role("main").w_full().grow(1.0).shrink().min_w(0.0).h_full().min_h(0.0).px(24.0).pb(24.0);
    let Some(c) = s.current() else {
        return frame
            .child(
                el().w_full().grow(1.0).min_h(0.0).center().child(
                    row()
                        .gap(8.0)
                        .center_y()
                        .child(button("conv/new", "New message", Kind::Secondary, t).on_press(|s: &mut State, tx: &mut Tx| s.open_palette(true, tx)))
                        .child(key_chip("⌘N", t)),
                ),
            )
            .child(idle_composer(s, t));
    };
    let account = s.account(&c.account);
    let label = s.account_label(&c.account);
    let email = c.is_email();
    let meta = {
        let mut parts = vec![if c.channel == Channel::Ai { c.brand().name().to_owned() } else { model::short(c.channel).to_owned() }];
        if !label.is_empty() {
            parts.push(label.clone());
        }
        if email && !c.subject.is_empty() {
            parts.push(c.subject.clone());
        } else if !c.subtitle.is_empty() && c.subtitle != c.title {
            parts.push(c.subtitle.clone());
        }
        parts.join(" · ")
    };
    let head = HeadItem {
        title: c.title.clone(),
        brand: c.brand(),
        meta,
        back: narrow,
        actions: true,
        ai: s.has_model() && c.channel != Channel::Ai,
        pinned: c.pinned,
        muted: c.muted,
        lead: (lead - 18.0).max(0.0),
    };
    let msgs = s.messages.get(&c.id).map(Vec::as_slice).unwrap_or(&[]);
    let mut items = Vec::new();
    let texts = matches!(c.channel, Channel::GoogleMessages | Channel::GoogleFi);
    if texts {
        text_items(s, c, msgs, &mut items);
    }
    let mut day = None;
    let msgs = if texts { &[][..] } else { msgs };
    let group = c.is_group() || email;
    let mut run: Vec<&model::Msg> = Vec::new();
    let mut calls: Vec<&model::Msg> = Vec::new();
    for (i, m) in msgs.iter().enumerate() {
        let d = time::day_key(m.sent_at);
        if day != Some(d) {
            day = Some(d);
            items.push(ThreadItem::Day(time::day_label(m.sent_at, s.now)));
        }
        if s.fresh_from.as_deref() == Some(m.id.as_str()) {
            items.push(ThreadItem::Fresh);
        }
        let next = msgs.get(i + 1);
        // A coding agent's tool calls in a row fold into one line.
        if m.kind == model::MsgKind::Tool {
            calls.push(m);
            let ends = next.is_none_or(|n| {
                n.kind != model::MsgKind::Tool || time::day_key(n.sent_at) != d || s.fresh_from.as_deref() == Some(n.id.as_str())
            });
            if ends {
                items.push(ThreadItem::Tools(comp::ToolsView { calls: std::mem::take(&mut calls), unfolded: &s.unfolded }));
            }
            continue;
        }
        let plain = |x: &model::Msg| x.kind == model::MsgKind::Text && x.files.is_empty() && x.reactions.is_empty() && !x.failed();
        let same = |a: &model::Msg, b: &model::Msg| a.from_me == b.from_me && a.sender == b.sender && b.sent_at.abs_diff(a.sent_at) < 600;
        let last = next.is_none_or(|n| {
            !same(m, n) || n.kind == model::MsgKind::Tool || time::day_key(n.sent_at) != d || email || s.fresh_from.as_deref() == Some(n.id.as_str()) || n.quote.is_some()
        });
        // Plain lines of a run join the run's last message, as one block.
        if !last && plain(m) && !email {
            run.push(m);
            continue;
        }
        let extra = std::mem::take(&mut run);
        let first_of_run = extra.first().copied().unwrap_or(m);
        let prev = msgs.iter().position(|x| x.id == first_of_run.id).and_then(|p| p.checked_sub(1)).and_then(|p| msgs.get(p));
        let first = prev.is_none_or(|p| !same(p, first_of_run) || time::day_key(p.sent_at) != d)
            || s.fresh_from.as_deref() == Some(first_of_run.id.as_str());
        // Seven Years' Message: every run from someone else opens with their name and the time.
        let _ = group;
        let name = email || (first && !m.from_me);
        let meta = if m.from_me || m.failed() { Some(comp::delivery(m)) } else { None };
        let quotes_open = s.quotes_open.contains(&m.id);
        let revealed = s.spoilers.contains(&m.id);
        items.push(ThreadItem::Msg(MsgView { msg: m, name, meta, channel: c.channel, extra, quotes_open, revealed }));
    }

    let mut body = col().w_full().max_w(712.0).self_center().pt(8.0).pb(16.0).gap(16.0);
    body = body.child(comp::thread(items, t));
    if let Some((id, sum)) = &s.summary
        && id == &c.id
    {
        body = body.child(summary_block(sum, t));
    }

    // The composer.
    let several = !label.is_empty();
    let mut it = ComposerItem {
        placeholder: model::destination(c, several, &label),
        ai: s.draft_ai,
        send_key_hint: if email { "⌘↵" } else { "↵" },
        ..ComposerItem::default()
    };
    if email {
        let (first, others) = model::recipients(c);
        if s.email_open {
            let from = account.map(|a| a.handle.clone()).unwrap_or_default();
            let (to, cc) = if c.subtitle.contains(',') {
                let mut all = c.subtitle.split(',').map(str::trim);
                (all.next().unwrap_or("").to_owned(), all.collect::<Vec<_>>().join(", "))
            } else {
                let addr = c.subtitle.split(" +").next().unwrap_or("").to_owned();
                (addr, if others > 0 { format!("{others} more") } else { String::new() })
            };
            it.fields = vec![
                ("From".into(), from),
                ("To".into(), to),
                ("Cc".into(), cc),
                ("Bcc".into(), String::new()),
                ("Subject".into(), format!("Re: {}", c.subject)),
            ];
        } else if !c.no_reply() {
            // The whole name: "To Olde Soul Barbershop", not "To Olde".
            it.summary = match others {
                0 => format!("To {first}"),
                1 => format!("To {first} and 1 other"),
                n => format!("To {first} and {n} others"),
            };
        }
        if !s.draft_ai {
            it.note = Some(("Enter adds a line.".into(), t.ink3));
            it.note_key = Some("⌘↵".into());
        }
    }
    if s.draft_ai {
        it.note_tag = Some("Draft from AI".into());
        it.note = Some(("Edit it, or press Enter to send. Esc clears.".into(), t.ink3));
    }
    if let Some(e) = &s.error {
        it.note = Some((plain::plain(None, e, Context::App), t.bad));
    }
    if let Some(a) = account
        && let AccountState::NeedsSignIn(_) = a.state
    {
        let name = plain::account_name(a, !label.is_empty());
        it.locked = Some((format!("{name} is signed out. Your draft is kept."), Some("Sign in again".into())));
    } else if c.no_reply() {
        it.note = None;
        it.note_key = None;
        it.locked = Some((format!("{} doesn't read replies.", c.title), None));
    }

    // The header and the composer float over the messages, on blurred see-through surfaces like
    // Seven Years' panel header and composer dock; the messages scroll under both.
    // Room under the last message for the dock: its fade, the composer, and whatever sits with
    // it (the email summary or open fields, a note).
    let dock = 24.0
        + 48.0
        + 24.0
        + 16.0
        + if email { if it.fields.is_empty() { 28.0 } else { 8.0 + 32.0 * it.fields.len() as f32 } } else { 0.0 }
        + if it.note.is_some() || it.note_tag.is_some() { 26.0 } else { 0.0 };
    frame
        .label(format!("Conversation with {}", c.title))
        .padding(0.0)
        .child(
            col()
                .key("conv/scroll")
                .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
                .scroll(rune::ScrollSpec { stick_bottom: !email })
                .child(col().w_full().px(24.0).pt(comp::HEADER_H + 8.0).pb(dock).child(body)),
        )
        .child(
            el().key("conv/bar")
                .pin(Some(0.0), Some(0.0), Some(0.0), None)
                .px(24.0)
                .fill(t.content_bar)
                .backdrop_blur(comp::glass_blur()) // backdrop-blur: transient
                .border_sides([0.0, 0.0, 0.5, 0.0], t.line)
                .child(col().w_full().items_center().child(el().w_full().max_w(712.0).child(conv_header(&head, t)))),
        )
        .child(
            // The dock fades the messages behind it, then holds the composer on the pane colour,
            // so nothing reads through the reply fields or the note even without the blur.
            el().key("conv/dock")
                .pin(Some(0.0), None, Some(0.0), Some(0.0))
                .px(24.0)
                .pt(24.0)
                .pb(24.0)
                .linear_gradient(std::f32::consts::PI, [(0.0, t.content.alpha(0.0)), (0.3, t.content.alpha(0.96)), (1.0, t.content)])
                .child(col().w_full().items_center().child(el().w_full().max_w(712.0).child(comp::composer(s, &it, t)))),
        )
}

/// A text conversation as a messenger shows it: runs of bubbles from one sender stacked
/// tight, a time after a pause, names only in groups, and the delivery state under my latest.
fn text_items<'a>(s: &'a State, c: &model::Convo, msgs: &'a [model::Msg], items: &mut Vec<ThreadItem<'a>>) {
    let group = c.is_group();
    let last_mine = msgs.iter().rposition(|m| m.from_me && !m.failed());
    let mut day = None;
    for (i, m) in msgs.iter().enumerate() {
        let d = time::day_key(m.sent_at);
        let prev = i.checked_sub(1).and_then(|p| msgs.get(p));
        let next = msgs.get(i + 1);
        let mut gap = false;
        if day != Some(d) {
            day = Some(d);
            items.push(ThreadItem::Day(time::day_label(m.sent_at, s.now)));
            gap = true;
        } else if prev.is_some_and(|p| m.sent_at.saturating_sub(p.sent_at) > 3600) {
            items.push(ThreadItem::Time(time::clock(m.sent_at)));
            gap = true;
        }
        let fresh = s.fresh_from.as_deref() == Some(m.id.as_str());
        if fresh {
            items.push(ThreadItem::Fresh);
        }
        if m.kind != model::MsgKind::Text {
            let meta = if m.from_me || m.failed() { Some(comp::delivery(m)) } else { None };
            items.push(ThreadItem::Msg(MsgView { msg: m, name: false, meta, channel: c.channel, extra: Vec::new(), quotes_open: false, revealed: false }));
            continue;
        }
        let joins = |a: &model::Msg, b: &model::Msg| {
            a.kind == model::MsgKind::Text
                && b.kind == model::MsgKind::Text
                && a.from_me == b.from_me
                && a.sender == b.sender
                && b.sent_at.saturating_sub(a.sent_at) < 600
                && time::day_key(a.sent_at) == time::day_key(b.sent_at)
        };
        let first = gap || fresh || prev.is_none_or(|p| !joins(p, m) || p.failed() || !p.reactions.is_empty());
        let last = next.is_none_or(|n| {
            !joins(m, n)
                || n.sent_at.saturating_sub(m.sent_at) > 3600
                || s.fresh_from.as_deref() == Some(n.id.as_str())
                || m.failed()
                || !m.reactions.is_empty()
        });
        let meta = if m.failed() {
            Some(comp::delivery(m))
        } else if Some(i) == last_mine {
            Some(comp::delivery_short(m))
        } else {
            None
        };
        let above = if gap || fresh || i == 0 { 0.0 } else if first { 12.0 } else { 2.0 };
        items.push(ThreadItem::Bubble(
            comp::BubbleView { msg: m, first, last, name: group && first && !m.from_me, meta, images: &s.images },
            above,
        ));
    }
}

fn summary_block(sum: &Summary, t: &Theme) -> El {
    let tag = text("Summary").font(ty::META_600).color(t.ai);
    let c = col().key("summary").w_full().gap(8.0).padding(16.0).radius(12.0).fill(t.hov).border(0.5, t.line2);
    match sum {
        Summary::Consent => c
            .child(tag)
            .child(
                text("This sends the messages in this conversation to your AI provider to write the summary. Nothing is sent in the background, only when you ask.")
                    .font(ty::SM)
                    .color(t.ink2)
                    .wrap(),
            )
            .child(
                row()
                    .gap(8.0)
                    .mt(4.0)
                    .child(button("summary/ok", "Summarize", Kind::Primary, t).on_press(|s: &mut State, tx: &mut Tx| s.consent(tx)))
                    .child(button("summary/no", "Not now", Kind::Secondary, t).on_press(|s: &mut State| s.summary = None)),
            ),
        Summary::Loading => c.child(tag).child(row().gap(10.0).center_y().child(waiting_dots(t)).child(text("Reading the conversation").font(ty::SM).color(t.ink3))),
        Summary::Ready(text_) => c
            .child(row().w_full().center_y().child(tag).child(spacer()).child(
                icon_button("summary/x", "Close summary", Glyph::X, t.ink3, t).my(-6.0).on_press(|s: &mut State| s.summary = None),
            ))
            .child(text(text_.clone()).font(ty::READ).color(t.ink).wrap().selectable(true)),
        Summary::Failed(why) => c.child(tag).child(text(format!("Couldn't summarize. {}", plain::plain(None, why, Context::App))).font(ty::SM).color(t.bad).wrap()),
    }
}

// ── Overlays ────────────────────────────────────────────────────────────────────────────────

fn overlay(s: &State, o: &Overlay, t: &Theme) -> El {
    let (inner, top) = match o {
        Overlay::Settings => (settings(s, t), true),
        Overlay::Connect(step) => (connect(s, step, t), false),
        Overlay::Remove(id) => (remove(s, id, t), false),
    };
    let wrap = col().key("overlay").absolute(0.0, 0.0).w_full().h_full().fill(t.scrim).items_center().px(24.0);
    let wrap = if top { wrap.pt(96.0).pb(48.0) } else { wrap.justify_center() };
    wrap.on_background_press(|s: &mut State, tx: &mut Tx| s.close_overlay(tx))
        .child(row().key(format!("overlay/{}", overlay_tag(o))).w_full().justify_center().child(inner.modal_tx(true, |s: &mut State, tx: &mut Tx| s.close_overlay(tx))))
}

/// Which card the overlay shows. Each card (and each connect step) mounts fresh under its own
/// key, so macOS accessibility never keeps the last card's frames and actions: pressing a row
/// of one step must not run the row that sat there on the step before.
pub(crate) fn overlay_tag(o: &Overlay) -> &'static str {
    match o {
        Overlay::Settings => "settings",
        Overlay::Remove(_) => "remove",
        Overlay::Connect(c) => match c {
            Connect::Pick => "pick",
            Connect::Google { .. } => "google",
            Connect::Waiting { .. } => "waiting",
            Connect::DiscordRisk => "discord-risk",
            Connect::Qr { .. } => "qr",
            Connect::Emoji { .. } => "emoji",
            Connect::Key { .. } => "key",
            Connect::Failed { .. } => "failed",
            Connect::Done { .. } => "done",
            #[allow(unreachable_patterns)]
            _ => "other",
        },
    }
}

trait MaxW {
    fn max_w_frac_safe(self) -> Self;
}
impl MaxW for El {
    /// Cards never overflow a narrow window.
    fn max_w_frac_safe(self) -> Self {
        self.max_w_frac(1.0)
    }
}

fn section(title: &str, t: &Theme) -> El {
    el().w_full().pt(20.0).pb(6.0).px(4.0).child(text(title.to_owned()).role("heading").level(3).font(ty::META_500).color(t.ink3))
}

/// Underlined text tabs: "People only / Mentions and people / Nothing".
fn tabs(key: &str, options: &[&str], at: usize, set: fn(&mut State, usize), t: &Theme) -> El {
    let mut r = row().gap(16.0).center_y();
    for (i, o) in options.iter().enumerate() {
        let on = i == at;
        r = r.child(
            el().key(format!("{key}/{i}"))
                .role("radio")
                .checked(on)
                .label((*o).to_owned())
                .focusable(true)
                .cursor(Cursor::Pointer)
                .h(28.0)
                .center_y()
                .border_sides([0.0, 0.0, if on { 2.0 } else { 0.0 }, 0.0], t.sig)
                .focus_ring(1.5, 1.0, t.focus)
                .on_press(move |s: &mut State| set(s, i))
                .child(text((*o).to_owned()).font(if on { ty::SM_500 } else { ty::SM }).color(if on { t.ink } else { t.ink2 })),
        );
    }
    r
}

fn settings(s: &State, t: &Theme) -> El {
    // Keyed by the rows it holds: when an account is added, removed or unfolded the content
    // mounts fresh, so macOS accessibility drops the old row frames instead of keeping them
    // where the rows used to be (Add account answered as the row that had moved up over it).
    let layout = {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        for a in &s.accounts {
            a.id.as_str().hash(&mut h);
        }
        s.expanded.as_ref().map(|e| e.as_str()).hash(&mut h);
        h.finish()
    };
    let mut c = col().key(format!("settings/rows/{layout:x}")).w_full().px(24.0).pb(24.0);
    c = c.child(section("Accounts", t));
    let mut acct_rows: Vec<El> = Vec::new();
    for a in &s.accounts {
        let open = s.expanded.as_ref() == Some(&a.id);
        let (state, color, action) = match &a.state {
            AccountState::NeedsSignIn(_) => ("Signed out".to_owned(), t.bad, Some("Sign in again")),
            AccountState::Degraded(_) => ("Not syncing".to_owned(), t.bad, Some("Try again")),
            AccountState::Offline => ("Offline".to_owned(), t.ink3, None),
            AccountState::Connecting => ("Connecting".to_owned(), t.ink3, None),
            AccountState::Live => (String::new(), t.ink3, None),
        };
        let id = a.id.clone();
        let mut r = row()
            .key(format!("acct/{}", a.id.as_str()))
            .role("button")
            .label(format!("{} {}", a.label, a.handle))
            .description(if state.is_empty() { "Show options".to_owned() } else { format!("{state}. Show options") })
            .expanded(open)
            .focusable(true)
            .cursor(Cursor::Pointer)
            .w_full()
            .min_h(44.0)
            .px(16.0)
            .py(10.0)
            .gap(10.0)
            .center_y()
            .hover_fill(t.hov)
            .on_press(move |s: &mut State| {
                s.expanded = if s.expanded.as_ref() == Some(&id) { None } else { Some(id.clone()) };
            })
            .child(channel(Brand::of(a.channel, a.id.as_str()), Tone::Color, 16.0, t).a11y_hidden())
            .child(text(a.label.clone()).font(ty::UI_500).color(t.ink))
            .child(text(a.handle.clone()).font(ty::SM).color(t.ink3).shrink().truncate())
            .child(spacer());
        if !state.is_empty() {
            r = r.child(text(state).font(ty::SM).color(color).shrink().truncate());
        }
        if let Some(act) = action {
            let id = a.id.clone();
            r = r.child(link(format!("acct/{}/fix", a.id.as_str()), act, ty::SM_500, t.sig, t).on_press(move |s: &mut State, tx: &mut Tx| {
                if matches!(s.account(&id).map(|a| &a.state), Some(AccountState::NeedsSignIn(_))) {
                    s.sign_in_account(&id, tx)
                } else {
                    s.notice_action(id.as_str(), tx)
                }
            }));
        }
        r = r.child(icon(Glyph::Chevron, 12.0, t.ink3));
        let mut item = col().w_full().child(r);
        // The whole reason, wrapped under the row: a status cut off mid-word explains nothing.
        if let AccountState::Degraded(w) = &a.state {
            item = item.child(
                text(plain::plain(Some(plain::network(a)), w, Context::Account))
                    .key(format!("acct/{}/why", a.id.as_str()))
                    .font(ty::SM)
                    .color(t.ink2)
                    .wrap()
                    .w_full()
                    .pl(42.0)
                    .pr(16.0)
                    .pb(10.0),
            );
        }
        if open {
            let private = s.prefs.private.contains(&a.id);
            let (i1, i2) = (a.id.clone(), a.id.clone());
            let details = row()
                .w_full()
                .min_h(40.0)
                .pl(42.0)
                .pr(16.0)
                .py(8.0)
                .gap(20.0)
                .center_y()
                .border_sides([0.5, 0.0, 0.0, 0.0], t.line)
                .child(link("acct/rename", "Rename label", ty::SM_500, t.sig, t))
                .child(
                    row()
                        .gap(8.0)
                        .center_y()
                        .child(switch("acct/private", "Never share with AI", private, t).on_press(move |s: &mut State| {
                            if !s.prefs.private.remove(&i1) {
                                s.prefs.private.insert(i1.clone());
                            }
                            s.save_prefs();
                        }))
                        .child(text("Never share with AI").font(ty::SM).color(t.ink2)),
                )
                .child(spacer())
                .child(link("acct/remove", "Remove", ty::SM_500, t.bad, t).on_press(move |s: &mut State| s.overlay = Some(Overlay::Remove(i2.clone()))));
            item = item.child(details);
        }
        acct_rows.push(item);
    }
    acct_rows.push(
        row()
            .w_full()
            .min_h(44.0)
            .px(16.0)
            .gap(10.0)
            .center_y()
            .child(icon(Glyph::Plus, 16.0, t.sig))
            .child(link("acct/add", "Add account", ty::UI_500, t.sig, t).on_press(|s: &mut State, tx: &mut Tx| s.connect(tx))),
    );
    c = c.child(settings_card(acct_rows, t));

    // Notifications
    c = c.child(section("Notifications", t));
    c = c.child(settings_card(
        vec![
            setting_row(
                "Notify for",
                None,
                tabs(
                    "notify",
                    &["People only", "Mentions and people", "Nothing"],
                    s.prefs.notify as usize,
                    |s, i| {
                        s.prefs.notify = i as u8;
                        s.save_prefs();
                    },
                    t,
                ),
                t,
            ),
            setting_row("Per channel", None, text("Same everywhere").font(ty::SM).color(t.ink2), t),
            setting_row(
                "Show message text",
                None,
                switch("show-text", "Show message text", s.prefs.show_text, t).on_press(|s: &mut State| {
                    s.prefs.show_text = !s.prefs.show_text;
                    s.save_prefs();
                }),
                t,
            ),
        ],
        t,
    ));

    // AI
    c = c.child(section("AI", t));
    c = c.child(settings_card(
        vec![
            setting_row("Default model", None, text("Recommended").font(ty::SM).color(t.ink2), t),
            setting_row(
                "Catch up on launch",
                None,
                switch("catch-up", "Catch up on launch", s.prefs.catch_up, t).on_press(|s: &mut State| {
                    s.prefs.catch_up = !s.prefs.catch_up;
                    s.save_prefs();
                }),
                t,
            ),
        ],
        t,
    ));

    // Appearance
    c = c.child(section("Appearance", t));
    let theme_at = match s.theme {
        ThemePref::System => 0,
        ThemePref::Light => 1,
        ThemePref::Dark => 2,
    };
    c = c.child(settings_card(
        vec![
            setting_row(
                "Theme",
                None,
                tabs(
                    "theme",
                    &["System", "Light", "Dark"],
                    theme_at,
                    |s, i| s.theme = [ThemePref::System, ThemePref::Light, ThemePref::Dark][i],
                    t,
                ),
                t,
            ),
            setting_row("Text size", None, text("System").font(ty::SM).color(t.ink2), t),
        ],
        t,
    ));

    // General
    c = c.child(section("General", t));
    c = c.child(settings_card(
        vec![
            setting_row(
                "Open at login",
                None,
                switch("login", "Open at login", s.prefs.open_at_login, t).on_press(|s: &mut State| {
                    s.prefs.open_at_login = !s.prefs.open_at_login;
                    s.save_prefs();
                }),
                t,
            ),
            setting_row(
                "Run in background",
                Some("Keep Shhh in the top bar when you close the window"),
                switch("background", "Run in background", s.prefs.run_in_background, t)
                    .on_press(|s: &mut State| s.toggle_run_in_background()),
                t,
            ),
        ],
        t,
    ));

    // About / Versions
    let current = crate::updater::current_version();
    let current_display = crate::updater::display_version(current).to_owned();
    let latest_control = match &s.latest_version {
        LatestVersion::Checking => text("Checking…").key("settings/latest-version").font(ty::SM).color(t.ink3),
        LatestVersion::Known(latest) => {
            let ver = crate::updater::display_version(latest).to_owned();
            if crate::updater::is_version_newer(current, latest) {
                if s.updating {
                    row()
                        .gap(8.0)
                        .center_y()
                        .child(waiting_dots(t))
                        .child(text(format!("Updating to {ver}…")).key("settings/latest-version").font(ty::SM_NUM).color(t.ink2))
                } else {
                    row()
                        .gap(10.0)
                        .center_y()
                        .child(text(ver).key("settings/latest-version").font(ty::SM_NUM_600).color(t.sig))
                        .child(button("settings/update-now", "Update now", Kind::Primary, t).on_press(|s: &mut State| s.install_update()))
                }
            } else {
                row()
                    .gap(8.0)
                    .center_y()
                    .child(text("Up to date").font(ty::META).color(t.ink3))
                    .child(text(ver).key("settings/latest-version").font(ty::SM_NUM).color(t.ink2))
            }
        }
        LatestVersion::Unavailable => row()
            .gap(10.0)
            .center_y()
            .child(text("Unavailable").key("settings/latest-version").font(ty::SM).color(t.ink3))
            .child(link("version/retry", "Retry", ty::SM_500, t.sig, t).on_press(|s: &mut State| s.refresh_latest_version())),
    };
    c = c.child(section("About", t));
    c = c.child(settings_card(
        vec![
            setting_row(
                "Current version",
                None,
                text(current_display).key("settings/current-version").font(ty::SM_NUM).color(t.ink2),
                t,
            ),
            setting_row("Latest version", None, latest_control, t),
        ],
        t,
    ));

    card(t)
        .key("settings")
        .role("dialog")
        .label("Accounts and settings")
        .w(600.0)
        .max_w_frac_safe()
        .max_h_frac(1.0)
        .child(
            row()
                .w_full()
                .h(56.0)
                .px(24.0)
                .center_y()
                .border_sides([0.0, 0.0, 0.5, 0.0], t.line)
                .child(text("Accounts and settings").role("heading").level(2).font(ty::HEAD).color(t.ink))
                .child(spacer())
                .child(key_chip("esc", t)),
        )
        .child(
            col()
                .key("settings/scroll")
                .w_full()
                .max_h(600.0)
                .scroll(rune::ScrollSpec { stick_bottom: false })
                .scroll_edge_fade(12.0)
                .child(c),
        )
}

/// The small card every connect step uses: heading, words, and what to do.
fn sheet(key: &str, title: &str, t: &Theme) -> El {
    card(t)
        .key(key.to_owned())
        .role("dialog")
        .label(title.to_owned())
        .w(360.0)
        .max_w_frac_safe()
        .padding(24.0)
        .gap(16.0)
        .child(text(title.to_owned()).role("heading").level(2).font(ty::HEAD).color(t.ink))
}

fn words(s: &str, t: &Theme) -> El {
    text(s.to_owned()).font(ty::SM).color(t.ink2).wrap()
}

fn actions() -> El {
    row().w_full().mt(8.0).gap(8.0).justify_end()
}

fn channel_list(t: &Theme, key: &str) -> El {
    let mut c = col().w_full();
    // Google Fi texts arrive through Google Messages (same pairing), so Fi has no entry of its own.
    for ch in [Channel::Email, Channel::GoogleMessages, Channel::Discord, Channel::Ai] {
        c = c.child(
            row()
                .key(format!("{key}/{}", model::short(ch)))
                .role("button")
                .label(format!("{} {}", ch.name(), model::connect_hint(ch)))
                .focusable(true)
                .cursor(Cursor::Pointer)
                .w_full()
                .h(48.0)
                .gap(12.0)
                .center_y()
                .border_sides([0.5, 0.0, 0.0, 0.0], t.line)
                .hover_fill(t.hov)
                .focus_ring(1.5, -1.5, t.focus)
                .on_press(move |s: &mut State, tx: &mut Tx| s.pick(ch, tx))
                .child(channel(ch, Tone::Color, 16.0, t))
                .child(text(if ch == Channel::Email { "Email".to_owned() } else { ch.name().to_owned() }).font(ty::UI_500).color(t.ink))
                .child(spacer())
                .child(text(model::connect_hint(ch)).font(ty::SM).color(t.ink3)),
        );
    }
    c
}

fn connect(s: &State, step: &Connect, t: &Theme) -> El {
    let cancel = || button("connect/cancel", "Cancel", Kind::Secondary, t).on_press(|s: &mut State, tx: &mut Tx| s.close_overlay(tx));
    match step {
        Connect::Pick => sheet("connect", "Add an account", t).child(channel_list(t, "connect").mt(4.0)),
        Connect::Google { mail, messages } => {
            let toggle = |key: &'static str, label: &'static str, on: bool, f: fn(&mut bool, &mut bool)| {
                row()
                    .w_full()
                    .h(40.0)
                    .gap(12.0)
                    .center_y()
                    .child(text(label).font(ty::UI).color(t.ink).grow(1.0))
                    .child(switch(key, label, on, t).on_press(move |s: &mut State| {
                        if let Some(Overlay::Connect(Connect::Google { mail, messages })) = &mut s.overlay {
                            f(mail, messages);
                        }
                    }))
            };
            let (m, g) = (*mail, *messages);
            sheet("connect", "Connect from Google", t)
                .child(words("One Google sign-in, then pick what Shhh reads.", t))
                .child(
                    col()
                        .w_full()
                        .child(toggle("google/mail", "Gmail", m, |a, _| *a = !*a))
                        .child(toggle("google/messages", "Texts (Google Messages and Fi)", g, |_, b| *b = !*b)),
                )
                .child(actions().child(cancel()).child(
                    button("connect/go", "Continue with Google", Kind::Primary, t)
                        .on_press(move |s: &mut State, tx: &mut Tx| s.continue_google(m, g, false, tx)),
                ))
        }
        Connect::Waiting { who } => sheet("connect", "Finish in your browser", t)
            .child(row().gap(10.0).center_y().child(waiting_dots(t)).child(text(format!("Waiting for {who}")).font(ty::SM_500).color(t.ink2)))
            .child(words(&format!("If you're already signed in to {who} in your browser, this takes a moment. Otherwise finish signing in there; this closes by itself."), t))
            .child(actions().child(cancel())),
        Connect::DiscordRisk => sheet("connect", "Before you connect Discord", t)
            .child(words("Discord does not officially allow third-party apps on personal accounts, and your account could be restricted.", t))
            .child(actions().child(cancel()).child(
                button("connect/go", "Connect anyway", Kind::Primary, t).on_press(|s: &mut State, tx: &mut Tx| s.begin_login(Channel::Discord, None, tx)),
            )),
        Connect::Qr { data, channel: ch } => {
            let (title, how) = if *ch == Channel::Discord {
                ("Scan with Discord", "On your phone, open Discord, go to Settings, then Scan QR Code, and approve.")
            } else {
                ("Scan with your phone", "On your phone, open Google Messages, tap your profile, then Device pairing, and scan this.")
            };
            sheet("connect", title, t)
                .child(words(how, t))
                .child(el().w_full().py(8.0).justify_center().child(qr(data, t)))
                .child(actions().child(cancel()))
        }
        Connect::Emoji { emoji } => sheet("connect", "Tap this on your phone", t)
            .child(el().w_full().py(12.0).justify_center().child(text(emoji.clone()).font(rune::tok::TextStyle::new(56.0, 400.0).lh(64.0))))
            .child(words("Google Messages is showing three emoji on your phone. Tap the matching one. Your phone has to stay online for texts to arrive.", t))
            .child(actions().child(cancel())),
        Connect::Key { label, hint } => (if s.key_answers_login {
            // The Google sign-in asking for its own client: just the field.
            sheet("connect", "Connect Google", t)
        } else {
            sheet("connect", "Connect AI", t)
            .child(words("Bring in the chats you already have. Shhh uses the session in your own browser, or opens the site there so you can sign in. It never sees a password.", t))
                .child(
                col()
                    .w_full()
                    .gap(8.0)
                    .child(
                        row()
                            .w_full()
                            .gap(8.0)
                            .child(
                                button("connect/claude-projects", "Claude Projects", Kind::Secondary, t)
                                    .on_press(|s: &mut State, tx: &mut Tx| {
                                        s.begin_login(Channel::Ai, Some("claude-projects"), tx)
                                    }),
                            )
                            .child(
                                button("connect/gemini-ultra", "Gemini Ultra", Kind::Secondary, t)
                                    .on_press(|s: &mut State, tx: &mut Tx| {
                                        s.begin_login(Channel::Ai, Some("gemini-ultra"), tx)
                                    }),
                            ),
                    )
                    .child(
                        button("connect/chatgpt", "Sign in to ChatGPT", Kind::Secondary, t)
                            .on_press(|s: &mut State, tx: &mut Tx| s.begin_login(Channel::Ai, Some("chatgpt-web"), tx)),
                    )
                    .child(agent_buttons(t)),
                )
                .child(words("Or paste an API key to start new chats here. It stays in your keychain.", t))
        })
            .child(
                text_input(&s.key_field, ty::CODE)
                    .key("key")
                    .label(label.clone())
                    .placeholder(hint.clone(), t.ink3)
                    .color(t.ink)
                    .caret_color(t.ink)
                    .single_line()
                    .align_y(Align::Center)
                    .w_full()
                    .h(32.0)
                    .px(8.0)
                    .radius(8.0)
                    .fill(t.hov)
                    .border(0.5, t.line2)
                    .on_edit(|s: &mut State| &mut s.key_field)
                    .on_submit(|s: &mut State, tx: &mut Tx| s.submit_key(tx)),
            )
            .child(key_note(s, label, t))
            .child(actions().child(cancel()).child(button("connect/go", "Connect", Kind::Primary, t).on_press(|s: &mut State, tx: &mut Tx| s.submit_key(tx)))),
        Connect::Failed { reason } => sheet("connect", "Sign-in didn't finish", t)
            .child(words(&plain::plain(None, reason, Context::SignIn), t))
            .child(actions().child(cancel()).child(button("connect/again", "Try again", Kind::Primary, t).on_press(|s: &mut State, tx: &mut Tx| s.connect(tx)))),
        Connect::Done { what, texts, mail } => {
            let mut next = Vec::new();
            if *texts {
                next.push("Your texts are coming over from your phone now. The newest conversations show up within a minute. Keep Google Messages on your phone online.");
            }
            if *mail {
                next.push("Your mail is loading.");
            }
            let mut sh = sheet("connect", "Connected", t).child(
                row()
                    .gap(8.0)
                    .center_y()
                    .child(icon(Glyph::Check, 16.0, t.green))
                    .child(text(join_names(what)).font(ty::UI_500).color(t.ink)),
            );
            for line in next {
                sh = sh.child(words(line, t));
            }
            sh.child(actions().child(
                button("connect/done", "Done", Kind::Primary, t).on_press(|s: &mut State, tx: &mut Tx| s.close_overlay(tx)),
            ))
        }
    }
}

/// "Gmail", "Gmail and Google Messages", "Gmail, Google Messages and Google Fi".
fn join_names(what: &[String]) -> String {
    match what {
        [] => "Connected".into(),
        [one] => one.clone(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

/// The line under the key field: which AI the pasted key belongs to, or why it can't be used.
fn key_note(s: &State, label: &str, t: &Theme) -> El {
    let typed = s.key_field.text.trim();
    let (note, color) = if s.key_answers_login {
        (label.to_owned(), t.ink3)
    } else if typed.is_empty() {
        ("Claude, OpenAI and Gemini keys all work".to_owned(), t.ink3)
    } else if let Some((_, name)) = crate::key_provider(typed) {
        (format!("{name} key"), t.ink2)
    } else {
        ("Not a Claude (sk-ant-), OpenAI (sk-) or Gemini (AIza) key".to_owned(), t.bad)
    };
    text(note).font(ty::META).color(color)
}

/// A QR code drawn with plain boxes, one run of dark modules per box.
fn qr(data: &str, t: &Theme) -> El {
    let Ok(code) = qrcode::QrCode::new(data.as_bytes()) else {
        return text("Couldn't draw the code.").font(ty::SM).color(t.bad);
    };
    let n = code.width();
    let colors = code.to_colors();
    let m = (176.0 / n as f32).floor().max(2.0);
    let mut grid = col().padding(m * 2.0).radius(8.0).fill(Color::WHITE).role("img").label("QR code");
    for y in 0..n {
        let mut r = row().h(m);
        let mut x = 0;
        while x < n {
            let dark = colors[y * n + x] == qrcode::Color::Dark;
            let start = x;
            while x < n && (colors[y * n + x] == qrcode::Color::Dark) == dark {
                x += 1;
            }
            let w = (x - start) as f32 * m;
            r = r.child(el().w(w).h(m).fill(if dark { Color::BLACK } else { Color::TRANSPARENT }));
        }
        grid = grid.child(r);
    }
    grid
}

fn remove(s: &State, id: &shhh_core::AccountId, t: &Theme) -> El {
    let a = s.account(id);
    let name = match a {
        Some(a) => plain::account_name(a, !s.account_label(id).is_empty()),
        None => "this account".into(),
    };
    let from = match a.map(|a| a.channel) {
        Some(Channel::Email) => "Gmail",
        Some(c) => c.name(),
        None => "the original app",
    };
    let id = id.clone();
    sheet("remove", &format!("Remove {name}?"), t)
        .child(words(&format!("Its conversations leave Shhh. Nothing is deleted from {from}."), t))
        .child(
            actions()
                .child(button("remove/cancel", "Cancel", Kind::Secondary, t).on_press(|s: &mut State| s.overlay = Some(Overlay::Settings)))
                .child(button("remove/ok", "Remove", Kind::Danger, t).on_press(move |s: &mut State| s.remove_account(&id))),
        )
}

// ── First run ───────────────────────────────────────────────────────────────────────────────

fn first_run(s: &State, t: &Theme) -> El {
    col()
        .key("first")
        .w_full()
        .h_full()
        .px(24.0)
        .pb(24.0)
        .child(el().absolute(17.0, 20.0).child(text("Shhh").font(ty::TITLE).color(t.ink)))
        .child(
            row().w_full().grow(1.0).min_h(0.0).center_y().child(
                col()
                    .w(520.0)
                    .ml_frac_safe()
                    .gap(12.0)
                    .child(text("Texts, Discord, email and AI in one inbox.").role("heading").level(1).font(ty::DISPLAY).color(t.ink).wrap())
                    .child(text("Connect one to start. Add the rest whenever you like.").font(ty::MSG).color(t.ink2).wrap())
                    .child(channel_list(t, "first").mt(28.0)),
            ),
        )
        .child(idle_composer(s, t))
}

trait Margin {
    fn ml_frac_safe(self) -> Self;
}
impl Margin for El {
    fn ml_frac_safe(self) -> Self {
        self.ml(200.0).shrink()
    }
}

/// Claude Code and Codex, when their sessions are on this computer: one press adds them, no
/// sign-in. Also how a removed one comes back.
fn agent_buttons(t: &Theme) -> El {
    let mut r = row().w_full().gap(8.0);
    for a in shhh_ai::agents::Agent::present() {
        let key = a.key();
        r = r.child(
            button(format!("connect/{key}"), a.name(), Kind::Secondary, t)
                .on_press(move |s: &mut State, tx: &mut Tx| s.begin_login(Channel::Ai, Some(key), tx)),
        );
    }
    r
}
