//! A Claude Project in the pane. Beside the list: the coordinator's last word, then every thread
//! by what it needs. Across the island: the whole chat on the left and the threads on the right.
//! A thread's own page leads with what it said, then what it made and how far along it is.

use rune::{Cursor, El, ScrollSpec, Tx, col, el, icon, row, spacer, text};
use shhh_ai::project_thread::{Checklist, Mark, Pointer, Progress, web_url};
use shhh_core::ThreadId;

use super::item::{Coordinator, Item, ItemId, Project, ProjectThread, ThreadState};
use super::look::{
    self, BODY, I_ARROW, I_CHECK, I_DOC, I_PULL, INK, LABEL, META, ROW, SAY, TEXT, blue, dot, faint, hint, hover, muted, pink, raised, soft,
    working_dot,
};
use super::nav::Width;
use super::page::Page;
use super::prose::{self, Made, made, prose};
use super::said::{Body, Said, Step};
use super::{Notch, pane, steps};
use crate::live::Reads;
use crate::ui::time::age;

/// The threads' column, across the island.
const THREADS_W: f32 = 430.0;
/// How much of the coordinator's last word shows beside the list.
const LAST_WORD: usize = 5;
/// Up to this many characters, what a thread says is set large.
const SHORT: usize = 140;
/// How many of a thread's last steps show beside the list.
const LAST_STEPS: usize = 3;
/// A checklist longer than this has a plain bar, not one part a step.
const PARTS: usize = 16;

// ── The project ─────────────────────────────────────────────────────────────────────────────

pub fn view(s: &Notch, page: &Page, key: &str, p: &Project) -> El {
    let threads = threads(s, page, p);
    if s.width == Width::Split {
        let body = col().key(format!("page-{}", page.id.row_key())).w_full().grow(1.0).shrink().px(12.0).pt(12.0).pb(16.0).scroll(ScrollSpec::default());
        return body.child(last_word(page, p)).child(threads);
    }
    let right = col().key("project-threads").h_full().px(12.0).pt(8.0).pb(16.0).scroll(ScrollSpec::default()).child(threads);
    if p.coordinator != Coordinator::Here {
        return row().w_full().grow(1.0).shrink().child(right.grow(1.0).shrink()).child(col().w(THREADS_W).px(22.0).pt(12.0).child(connect(p)));
    }
    let chat = col().key(format!("chat-{key}")).grow(1.0).shrink().h_full().px(22.0).pt(12.0).pb(16.0).gap(4.0).scroll(ScrollSpec::stick_bottom()).child(spacer());
    row().w_full().grow(1.0).shrink().child(self::chat(chat, &page.lines, p)).child(right.w(THREADS_W))
}

/// The coordinator's newest message, and what it answers.
fn last_word(page: &Page, p: &Project) -> El {
    if p.coordinator != Coordinator::Here {
        return col().w_full().px(10.0).pb(12.0).child(connect(p));
    }
    let last = page.lines.iter().rev().find_map(|l| match &l.body {
        Body::Words(words) => {
            let words = without_pointers(words);
            (!words.is_empty()).then_some((l, words))
        }
        _ => None,
    });
    let Some((said, words)) = last else { return el() };
    let who = if said.mine { "You asked" } else { "Claude" };
    let when = if said.at == 0 { String::new() } else { age(said.at, shhh_core::now_unix()) };
    col()
        .key("last-word")
        .role("button")
        .label("Open the project's chat")
        .w_full()
        .mb(14.0)
        .px(14.0)
        .py(11.0)
        .gap(3.0)
        .radius(12.0)
        .fill(raised())
        .cursor(Cursor::Pointer)
        .child(row().w_full().child(text(who).font(META).color(muted())).child(spacer()).child(text(when).font(META).color(faint())))
        .child(text(crate::discord_md::plain(&words)).font(TEXT).color(INK).max_lines(LAST_WORD))
        .on_press(|s: &mut Notch, tx: &mut Tx| {
            s.width = Width::Full;
            s.focus(tx);
        })
}

fn connect(p: &Project) -> El {
    let note = match p.coordinator {
        Coordinator::SignIn => "These are the threads that ran on this Mac. Connect Claude Projects to see the rest, and to talk to the project from here.",
        Coordinator::Here | Coordinator::Unknown => "These are the threads that ran on this Mac. The project's own chat hasn't come in.",
    };
    text(note).font(BODY).color(muted()).wrap()
}

/// The project's chat. Lines that point to threads open them.
fn chat(body: El, lines: &[Said], p: &Project) -> El {
    let now = shhh_core::now_unix();
    lines.iter().enumerate().fold(body, |body, (i, said)| {
        let Body::Words(words) = &said.body else { return body };
        let says = without_pointers(words);
        let body = match (says.is_empty(), said.mine) {
            (true, _) => body,
            (false, true) => body.child(pane::bubble(format!("said-{i}"), &Said { body: Body::Words(says), ..said.clone() }, now)),
            (false, false) => body.child(col().key(format!("said-{i}")).w_full().py(8.0).child(prose(&says, TEXT, INK))),
        };
        words.lines().filter_map(Pointer::read).enumerate().fold(body, |body, (n, to)| body.child(pointer(format!("to-{i}-{n}"), &to, p)))
    })
}

fn without_pointers(words: &str) -> String {
    words.lines().filter(|l| Pointer::read(l).is_none()).collect::<Vec<_>>().join("\n").trim().to_owned()
}

/// A thread the chat points to.
fn pointer(key: String, to: &Pointer, p: &Project) -> El {
    let here = p.threads.iter().find(|t| *t.title == *to.title);
    let state = here.map_or_else(|| state_of(&to.status), |t| t.state);
    let does = here.map(|t| t.thread.clone());
    let url = to.url.clone();
    row()
        .key(key)
        .role("button")
        .label(format!("Open {}", to.title))
        .max_w_full()
        .self_start()
        .h(30.0)
        .px(10.0)
        .gap(8.0)
        .center_y()
        .radius(9.0)
        .fill(raised())
        .cursor(Cursor::Pointer)
        .child(led(state))
        .child(text(to.title.to_string()).font(ROW).color(soft()).shrink().truncate())
        .on_press(move |s: &mut Notch, tx: &mut Tx| go(s, does.as_ref(), &url, tx))
}

/// Open a thread here when its session is on this Mac, else on claude.ai.
fn go(s: &mut Notch, here: Option<&ThreadId>, url: &str, tx: &mut Tx) {
    match here {
        Some(thread) => {
            if !s.open_project_thread(thread) {
                s.select(Some(ItemId::Thread(thread.clone())), Reads::Now, tx);
            }
        }
        None if url.is_empty() => {}
        None => prose::open(url, tx),
    }
    s.focus(tx);
}

/// What the network calls a thread's state.
fn state_of(status: &str) -> ThreadState {
    match status {
        "working" | "running" => ThreadState::Working,
        "blocked" | "waiting" | "need_input" | "review_ready" => ThreadState::WaitingOnYou,
        "resolved" | "done" | "completed" | "archived" => ThreadState::Resolved,
        _ => ThreadState::Idle,
    }
}

// ── Its threads ─────────────────────────────────────────────────────────────────────────────

/// Threads the chat points to that didn't run on this Mac, as last heard of, newest first.
fn elsewhere(lines: &[Said], p: &Project) -> Vec<Pointer> {
    let mut found: Vec<Pointer> = Vec::new();
    for said in lines.iter().rev() {
        let Body::Words(words) = &said.body else { continue };
        for to in words.lines().filter_map(Pointer::read) {
            match found.iter_mut().find(|f| f.title == to.title) {
                // The note that it started says nothing of how it's going.
                Some(f) if f.status.is_empty() => f.status = to.status,
                Some(_) => {}
                None if p.threads.iter().any(|t| *t.title == *to.title) => {}
                None => found.push(to),
            }
        }
    }
    found
}

fn threads(s: &Notch, page: &Page, p: &Project) -> El {
    let away = elsewhere(&page.lines, p);
    let list = col().key("threads").w_full().gap(14.0);
    if p.threads.is_empty() && away.is_empty() {
        return list.child(text("No threads yet.").font(BODY).color(muted()).px(10.0));
    }
    ThreadState::ALL.into_iter().fold(list, |list, state| {
        let here: Vec<_> = p.threads.iter().filter(|t| t.state == state).collect();
        let away: Vec<_> = away.iter().filter(|t| state_of(&t.status) == state).collect();
        let n = here.len() + away.len();
        if n == 0 {
            return list;
        }
        // Resolved threads are over: their number is enough until there's room.
        if state == ThreadState::Resolved && s.width == Width::Split {
            return list.child(row().px(4.0).child(hint("resolved", "", &format!("Resolved  {n}"), faint()).on_press(|s: &mut Notch, tx: &mut Tx| {
                s.width = Width::Full;
                s.focus(tx);
            })));
        }
        let head = row()
            .px(10.0)
            .pb(3.0)
            .gap(6.0)
            .child(text(state.label()).font(META).color(if state == ThreadState::WaitingOnYou { pink() } else { muted() }))
            .child(text(n.to_string()).font(META).color(faint()));
        let group = here.into_iter().fold(col().w_full().child(head), |group, t| group.child(thread_row(t)));
        list.child(away.into_iter().fold(group, |group, t| group.child(away_row(t, state))))
    })
}

fn led(state: ThreadState) -> El {
    match state {
        ThreadState::WaitingOnYou => dot(pink()),
        ThreadState::Working => working_dot(),
        ThreadState::Idle => dot(look::rest()),
        ThreadState::Resolved => icon(&I_CHECK, 11.0).color(faint()),
    }
}

fn row_of(key: String, title: &str, state: ThreadState, side: El) -> El {
    let ink = if matches!(state, ThreadState::WaitingOnYou | ThreadState::Working) { INK } else { soft() };
    let head = row()
        .w_full()
        .gap(10.0)
        .center_y()
        .child(row().w(11.0).center().child(led(state)))
        .child(text(title.to_owned()).font(LABEL).color(ink).grow(1.0).shrink().truncate())
        .child(side);
    col()
        .key(key)
        .role("button")
        .label(format!("Open {title}"))
        .w_full()
        .px(10.0)
        .py(7.0)
        .gap(2.0)
        .radius(10.0)
        .hover_fill(hover())
        .cursor(Cursor::Pointer)
        .child(head)
}

fn thread_row(t: &ProjectThread) -> El {
    let thread = t.thread.clone();
    let side = text(t.age.clone()).font(META).color(faint());
    let line = row_of(format!("thread-{}", t.thread.0.replace('/', "|")), &t.title, t.state, side);
    let under = |says: El| row().w_full().pl(21.0).child(says.grow(1.0).shrink());
    let line = match (t.state, &t.progress) {
        (ThreadState::WaitingOnYou, _) => line.child(under(text(t.line.clone()).font(BODY).color(soft()).max_lines(2))),
        (ThreadState::Working, Some(p)) => line.child(under(progress(p))),
        (ThreadState::Working | ThreadState::Idle, _) => line.child(under(text(t.line.clone()).font(ROW).color(muted()).truncate())),
        (ThreadState::Resolved, _) => line,
    };
    line.on_press(move |s: &mut Notch, tx: &mut Tx| go(s, Some(&thread), "", tx))
}

fn away_row(t: &Pointer, state: ThreadState) -> El {
    let url = t.url.clone();
    let side = icon(&I_ARROW, 12.0).color(faint());
    row_of(format!("away-{}", t.title.replace('/', "|")), &t.title, state, side).on_press(move |s: &mut Notch, tx: &mut Tx| go(s, None, &url, tx))
}

/// The other threads of `p` with something going on.
fn others(p: &Project, name: &str, but: Option<&ThreadId>) -> El {
    let busy: Vec<_> = p.shown().filter(|t| Some(&t.thread) != but && matches!(t.state, ThreadState::WaitingOnYou | ThreadState::Working)).collect();
    if busy.is_empty() {
        return el();
    }
    let list = col().key("others").mx(-10.0).pt(18.0).child(text(format!("Also in {name}")).font(META).color(muted()).px(10.0).pb(3.0));
    busy.into_iter().fold(list, |list, t| list.child(thread_row(t)))
}

/// How far along: a part a step, and the step it's on.
fn progress(p: &Progress) -> El {
    let says = if p.now.is_empty() { format!("{} of {}", p.done, p.of) } else { format!("{} of {}  {}", p.done, p.of, p.now) };
    col().gap(6.0).pt(4.0).pb(2.0).child(parts(p)).child(text(says).font(ROW).color(muted()).truncate())
}

fn parts(p: &Progress) -> El {
    let bar = row().w_full().gap(3.0).role("img").label(format!("{} of {} steps done", p.done, p.of));
    if p.of > PARTS {
        let part = |grow: usize, fill| el().grow(grow as f32).h(3.0).radius(1.5).fill(fill);
        return bar.child(part(p.done, blue())).child(part(p.of.saturating_sub(p.done), look::rest()));
    }
    (0..p.of).fold(bar, |bar, i| bar.child(el().grow(1.0).h(3.0).radius(1.5).fill(if i < p.done { blue() } else { look::rest() })))
}

// ── One thread ──────────────────────────────────────────────────────────────────────────────

/// A thread's page beside the list. `asks`: the question it was read to ask, if any.
pub fn thread(s: &Notch, body: El, page: &Page, asks: &str, it: Option<&Item>, key: &str) -> El {
    let now = shhh_core::now_unix();
    let lines = &page.lines;
    let last = lines.iter().rev().find_map(|l| match (&l.body, l.mine) {
        (Body::Words(words), false) => Some(prose::without_links(words)),
        _ => None,
    });
    let last = last.unwrap_or_default();
    let mut body = body;
    let same = last.trim() == asks.trim();
    if !asks.is_empty() {
        body = body.child(text(asks.to_owned()).font(SAY).color(INK).selectable(true).wrap().mb(10.0));
    }
    if !last.is_empty() && !(same && !asks.is_empty()) {
        let large = asks.is_empty() && last.chars().count() <= SHORT;
        body = body.child(col().w_full().mb(12.0).child(prose(&last, if large { SAY } else { TEXT }, if asks.is_empty() { INK } else { soft() })));
    }
    // The person spoke last: it's on it, or hasn't started.
    if lines.last().is_some_and(|l| l.mine) {
        let you = lines.last().map(|l| l.words().into_owned()).unwrap_or_default();
        body = body.child(text(format!("You: {you}")).font(BODY).color(muted()).max_lines(3).mb(10.0));
    }
    let made = all_made(lines);
    if !made.is_empty() {
        body = body.child(made.iter().enumerate().fold(row().key("made").w_full().flex_wrap().gap(8.0).pb(14.0), |r, (i, m)| r.child(chip(i, m))));
    }
    let plan = lines.iter().rev().find_map(|l| match &l.body {
        Body::Plan(plan) => Some(plan),
        _ => None,
    });
    if let Some(plan) = plan {
        body = body.child(checklist(plan, it.is_some_and(|it| it.busy)));
    }
    let done: Vec<(&Step, u64)> = lines
        .iter()
        .filter_map(|l| match &l.body {
            Body::Step(step) => Some((step, l.at)),
            _ => None,
        })
        .collect();
    if let Some((step, _)) = done.iter().rev().find(|(step, _)| !step.diff.is_empty()) {
        body = body.child(steps::diff("diff".into(), step));
    }
    let from = done.len().saturating_sub(LAST_STEPS);
    if !done.is_empty() {
        let list = col().key("lately").w_full().pt(4.0).child(text("Last steps").font(META).color(muted()).pb(2.0));
        body = body.child(done[from..].iter().enumerate().fold(list, |list, (i, (step, at))| list.child(steps::step(format!("step-{i}"), step, &age(*at, now)))));
    }
    match s.project(key) {
        Some(p) => body.child(others(p, &s.project_name(key), page.thread.as_ref())),
        None => body,
    }
}

/// Everything a thread linked to, its newest first.
fn all_made(lines: &[Said]) -> Vec<Made> {
    let mut all: Vec<Made> = Vec::new();
    for said in lines.iter().rev().filter(|l| !l.mine) {
        let Body::Words(words) = &said.body else { continue };
        for m in made(words) {
            if all.iter().all(|a| a.url != m.url) {
                all.push(m);
            }
        }
    }
    all
}

fn chip(i: usize, m: &Made) -> El {
    let (mark, label) = match m.what {
        prose::Kind::PullRequest => (&I_PULL, format!("Pull request {}", m.name)),
        prose::Kind::Artifact => (&I_DOC, m.name.to_string()),
    };
    let url = m.url.clone();
    row()
        .key(format!("made-{i}"))
        .role("link")
        .label(label.clone())
        .h(30.0)
        .px(10.0)
        .gap(7.0)
        .center_y()
        .radius(9.0)
        .fill(raised())
        .cursor(Cursor::Pointer)
        .child(icon(mark, 14.0).color(muted()))
        .child(text(label).font(ROW).color(INK).max_w(230.0).truncate())
        .on_press(move |_: &mut Notch, tx: &mut Tx| prose::open(&url, tx))
}

/// The steps a thread set itself, and where it is in them.
pub fn checklist(plan: &Checklist, busy: bool) -> El {
    let p = plan.progress();
    let head = row()
        .w_full()
        .gap(12.0)
        .center_y()
        .pb(6.0)
        .child(text(format!("{} of {}", p.done, p.of)).font(META).color(muted()))
        .child(el().grow(1.0).shrink().child(parts(&p)));
    let card = col().key("checklist").w_full().px(14.0).py(12.0).mb(12.0).gap(3.0).radius(12.0).border(1.0, raised()).child(head);
    plan.steps.iter().fold(card, |card, (mark, says)| {
        let (lead, ink) = match mark {
            Mark::Done => (icon(&I_CHECK, 12.0).color(look::green()), muted()),
            Mark::Doing if busy => (working_dot(), INK),
            Mark::Doing => (dot(blue()), INK),
            Mark::ToDo => (dot(look::rest()), muted()),
        };
        card.child(
            row()
                .w_full()
                .gap(10.0)
                .items_start()
                .child(row().w(12.0).h(20.0).center().child(lead))
                .child(text(says.to_string()).font(BODY).color(ink).grow(1.0).shrink().wrap()),
        )
    })
}

/// Opens the project on claude.ai.
pub fn on_the_web(key: &str) -> El {
    // Sessions whose project can't be told share a key that isn't one.
    if !key.starts_with("chan_") {
        return el();
    }
    let url = web_url(key, None);
    hint("on-the-web", "", "Open in Claude", muted()).on_press(move |_: &mut Notch, tx: &mut Tx| prose::open(&url, tx))
}
