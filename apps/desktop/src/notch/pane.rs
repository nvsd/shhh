//! The selected item, beside the list or across the whole island: a conversation, an agent's
//! question with the work behind it, a Claude Project, or a question from one of Shhh's own
//! jobs. Whatever the button would act on is what this shows.

use rune::{Cursor, El, ScrollSpec, SurfaceFit, Tx, col, el, row, spacer, text};

use super::item::{Item, ItemId, Kind, Project, ThreadState};
use super::look::{self, BLACK, BODY, HEADLINE, INK, LABEL, META, SAY, STRONG, TEXT, TITLE, faint, hover, key_cap, muted, pink, raised, soft};
use super::mode::Mode;
use super::nav::Width;
use super::page::Page;
use super::said::{Body, Said, Step};
use super::{Notch, SignIn, compose, sign_in, steps};
use crate::discord_md::plain;
use crate::harness::asks::Ask;
use crate::live::Reads;
use crate::ui::time::age;

/// The widest a line of reading gets.
const MEASURE: f32 = 720.0;
/// The widest a message gets.
const BUBBLE: f32 = 460.0;
/// Up to this many characters, what an agent says is set large.
const SHORT: usize = 180;
/// How many of an agent's last steps show beside the list; the full page has them all.
const LAST_STEPS: usize = 6;
/// The page a job asks about, as a picture.
const PICTURE_H: f32 = 220.0;

pub fn view(s: &Notch) -> El {
    if s.mode == Mode::Sheet {
        return sheet();
    }
    if compose::menu(&s.input.text).is_some() {
        return compose::list(s);
    }
    match s.page() {
        Some(page) => opened(s, page),
        None => clear(s),
    }
}

/// Nothing needs the person.
fn clear(s: &Notch) -> El {
    let busy = s.working();
    let note = match busy {
        0 => "Shhh will drop down when something does.".to_owned(),
        1 => "One agent is still working. You'll hear when it's done.".to_owned(),
        n => format!("{n} agents are still working. You'll hear when they're done."),
    };
    col()
        .key("clear")
        .w_full()
        .grow(1.0)
        .px(28.0)
        .gap(8.0)
        .child(spacer())
        .child(text("Nothing needs you.").font(HEADLINE).color(INK))
        .child(text(note).font(TEXT).color(muted()).wrap())
        .child(spacer())
}

fn opened(s: &Notch, page: &Page) -> El {
    let item = s.item(&page.id);
    let kind = item.as_deref().map(|it| &it.kind);
    let head = row()
        .key("page-head")
        .w_full()
        .px(22.0)
        .pt(18.0)
        .gap(10.0)
        .items_baseline()
        .child(text(page.who.clone()).font(TITLE).color(INK).shrink().truncate())
        .child(text(page.source.clone()).font(BODY).color(muted()).shrink().truncate())
        .child(spacer())
        .child(text(item.as_deref().map_or_else(|| page.time.clone(), |it| it.time.clone())).font(META).color(faint()));
    let talk = matches!(kind, Some(Kind::Conversation { mail: false, .. } | Kind::Shhh | Kind::Project(_)));
    let scroll = if talk { ScrollSpec::stick_bottom() } else { ScrollSpec::default() };
    let mut body = col().key(format!("page-{}", page.id.row_key())).w_full().grow(1.0).shrink().px(22.0).pt(14.0).pb(16.0).scroll(scroll);
    if talk {
        // A short conversation sits by the bar, where the next line goes.
        body = body.child(spacer());
    }
    body = match kind {
        Some(Kind::Alert { why, .. }) => body.child(text(why.clone()).font(SAY).color(INK).wrap().max_w(MEASURE)),
        Some(Kind::Ask(ask)) => question(body, ask),
        Some(Kind::Shhh) => shhh(s, body),
        Some(Kind::Project(p)) => project(bubbles(body, &page.lines), p),
        Some(Kind::Conversation { mail: true, .. }) => mail(body, &page.lines),
        Some(Kind::Conversation { .. }) => bubbles(body, &page.lines),
        Some(Kind::Session { .. }) | None => {
            let asks = item.as_deref().and_then(|it| it.prepared.as_ref()).filter(|p| p.needs).map(|p| &*p.ask);
            agent(body, &page.lines, asks.unwrap_or_default(), s.width)
        }
    };
    if let Some(it) = item.as_deref() {
        body = options(s, body, it);
        if let Kind::Session { project: Some(key), .. } = &it.kind
            && let Some(p) = s.project(key)
        {
            body = threads(body, "The rest of the project", p, page.thread.as_ref());
        }
    }
    col().key("page").w_full().grow(1.0).shrink().child(head).child(related(body, page))
}

// ── Conversations ───────────────────────────────────────────────────────────────────────────

fn bubble(key: String, said: &Said, now: u64) -> El {
    let words = match &said.body {
        Body::Words(words) => words.clone(),
        Body::Step(step) => return steps::step(key, step, &when(said, now)),
    };
    let (fill, ink) = if said.mine { (look::mine(), look::dark()) } else { (look::theirs(), INK) };
    let bubble = el().max_w(BUBBLE).shrink().px(14.0).py(9.0).radius(16.0).fill(fill).child(text(words).font(TEXT).color(ink).selectable(true).wrap().shrink());
    let time = text(when(said, now)).font(META).color(faint());
    let line = row().w_full().gap(9.0).center_y();
    let line = if said.mine { line.child(spacer()).child(time).child(bubble) } else { line.child(bubble).child(time).child(spacer()) };
    let whole = col().key(key).w_full().py(4.0).gap(3.0);
    if said.who.is_empty() { whole.child(line) } else { whole.child(text(said.who.to_string()).font(META).color(muted()).pl(14.0)).child(line) }
}

fn when(said: &Said, now: u64) -> String {
    if said.at == 0 { String::new() } else { age(said.at, now) }
}

fn bubbles(body: El, lines: &[Said]) -> El {
    let now = shhh_core::now_unix();
    let mut last = "";
    lines.iter().enumerate().fold(body, |body, (i, said)| {
        // A name once, above the first of what someone says in a row.
        let named = if *said.who == *last { Said { who: "".into(), ..said.clone() } } else { said.clone() };
        last = &said.who;
        body.child(bubble(format!("said-{i}"), &named, now))
    })
}

/// Mail reads as mail: the whole width, the newest first.
fn mail(body: El, lines: &[Said]) -> El {
    let now = shhh_core::now_unix();
    lines.iter().enumerate().rev().fold(body, |body, (i, said)| {
        let who = if said.mine { "You".to_owned() } else { said.who.to_string() };
        let head = row().w_full().gap(8.0).child(text(who).font(LABEL).color(soft())).child(spacer()).child(text(when(said, now)).font(META).color(faint()));
        let words = text(said.words().into_owned()).font(TEXT).color(INK).selectable(true).wrap().max_w(MEASURE);
        body.child(col().key(format!("mail-{i}")).w_full().py(10.0).gap(4.0).child(head).child(words))
    })
}

fn shhh(s: &Notch, body: El) -> El {
    let body = if s.chat.is_empty() && s.sign_in == SignIn::Idle {
        body.child(text("Ask Shhh anything with /, or press v and talk.").font(TEXT).color(muted()))
    } else {
        bubbles(body, &s.chat)
    };
    if s.sign_in == SignIn::Idle { body } else { body.child(sign_in::card(s)) }
}

// ── Agents ──────────────────────────────────────────────────────────────────────────────────

/// What an agent wants or last said, large, then the work behind it. The full page has the whole
/// session.
fn agent(body: El, lines: &[Said], asks: &str, width: Width) -> El {
    if width == Width::Full {
        return transcript(body, lines);
    }
    let now = shhh_core::now_unix();
    // Its last turn: everything since the person last spoke.
    let turn = lines.iter().rposition(|l| l.mine).map_or(lines, |i| &lines[i + 1..]);
    let (turn, waiting) = if turn.is_empty() { (lines, true) } else { (turn, false) };
    let last = turn.iter().rev().find_map(|l| match &l.body {
        Body::Words(words) => Some(plain(words)),
        Body::Step(_) => None,
    });
    let last = last.unwrap_or_default();
    let (say, more) = if !asks.is_empty() {
        (asks.to_owned(), if last.trim() == asks.trim() { String::new() } else { last })
    } else if last.chars().count() <= SHORT {
        (last, String::new())
    } else {
        (String::new(), last)
    };
    let mut body = body;
    if !say.is_empty() {
        body = body.child(text(say).font(SAY).color(INK).selectable(true).wrap().max_w(MEASURE).mb(10.0));
    }
    if !more.is_empty() {
        body = body.child(text(more).font(TEXT).color(soft()).selectable(true).wrap().max_w(MEASURE).mb(10.0));
    }
    if waiting {
        body = body.child(text("It hasn't answered yet.").font(BODY).color(muted()));
    }
    let done: Vec<(&Step, u64)> = turn
        .iter()
        .filter_map(|l| match &l.body {
            Body::Step(step) => Some((step, l.at)),
            Body::Words(_) => None,
        })
        .collect();
    let from = done.len().saturating_sub(LAST_STEPS);
    for (i, (step, at)) in done.iter().enumerate().skip(from) {
        body = body.child(steps::step(format!("step-{i}"), step, &age(*at, now)));
    }
    match done.iter().rev().find(|(step, _)| !step.diff.is_empty()) {
        Some((step, _)) => body.child(steps::diff("diff".into(), step)),
        None => body,
    }
}

fn transcript(body: El, lines: &[Said]) -> El {
    let now = shhh_core::now_unix();
    lines.iter().enumerate().fold(body, |body, (i, said)| match &said.body {
        Body::Step(step) if !step.diff.is_empty() => body.child(steps::diff(format!("said-{i}"), step)),
        Body::Step(step) => body.child(steps::step(format!("said-{i}"), step, &when(said, now))),
        Body::Words(_) if said.mine => body.child(bubble(format!("said-{i}"), said, now)),
        Body::Words(words) => {
            body.child(text(plain(words)).key(format!("said-{i}")).font(TEXT).color(INK).selectable(true).wrap().max_w(MEASURE).py(8.0))
        }
    })
}

/// The answers on offer; `1`, `2`… or a click picks one, and the button gives it.
fn options(s: &Notch, body: El, it: &Item) -> El {
    it.options().iter().enumerate().fold(body, |body, (i, o)| {
        let card = row()
            .key(format!("option-{i}"))
            .role("radio")
            .label(o.title.to_string())
            .w_full()
            .mt(8.0)
            .px(14.0).py(14.0)
            .gap(12.0)
            .radius(12.0)
            .fill(raised())
            .border(2.0, if i == s.choice { INK } else { rune::Color::TRANSPARENT })
            .cursor(Cursor::Pointer)
            .child(key_cap(&(i + 1).to_string()))
            .child(
                col()
                    .grow(1.0)
                    .shrink()
                    .child(text(o.title.to_string()).font(STRONG).color(INK).wrap())
                    .child(text(o.detail.to_string()).font(BODY).color(muted()).wrap()),
            )
            .on_press(move |s: &mut Notch, tx: &mut Tx| {
                s.choose(i);
                s.focus(tx);
            });
        body.child(card)
    })
}

fn project(body: El, p: &Project) -> El {
    if p.threads.is_empty() {
        return body.child(text("No threads of this project have run on this Mac.").font(BODY).color(muted()).pt(12.0));
    }
    threads(body, "Threads on this Mac", p, None)
}

/// A project's threads but `but`, the ones that need the person first.
fn threads(body: El, title: &'static str, p: &Project, but: Option<&shhh_core::ThreadId>) -> El {
    let rest: Vec<_> = p.shown().filter(|t| Some(&t.thread) != but).collect();
    if rest.is_empty() {
        return body;
    }
    let list = col().key("threads").w_full().pt(18.0).child(text(title).font(META).color(muted()).pb(4.0));
    body.child(rest.into_iter().fold(list, |list, t| {
        let ink = match t.state {
            ThreadState::WaitingOnYou => pink(),
            ThreadState::Working => look::blue(),
            ThreadState::Idle => faint(),
        };
        let thread = t.thread.clone();
        list.child(
            link(format!("thread-{}", t.thread.0.replace('/', "|")), &t.title)
                .child(text(t.title.clone()).font(BODY).color(soft()).shrink().truncate())
                .child(spacer())
                .child(text(t.state.label()).font(META).color(ink))
                .child(text(t.age.clone()).font(META).color(faint()))
                .on_press(move |s: &mut Notch, tx: &mut Tx| {
                    if !s.open_project_thread(&thread) {
                        s.select(Some(ItemId::Thread(thread.clone())), Reads::Now, tx);
                    }
                    s.focus(tx);
                }),
        )
    }))
}

/// One line that opens something else.
fn link(key: String, label: &str) -> El {
    row().key(key).role("button").label(format!("Open {label}")).w_full().h(32.0).gap(10.0).center_y().radius(8.0).hover_fill(hover()).cursor(Cursor::Pointer)
}

fn related(body: El, page: &Page) -> El {
    if page.related.is_empty() {
        return body;
    }
    let list = col().key("related").w_full().pt(16.0).child(text("Might be about the same thing").font(META).color(muted()).pb(4.0));
    body.child(page.related.iter().enumerate().fold(list, |list, (i, r)| {
        let id = r.id.clone();
        list.child(
            link(format!("related-{i}"), &r.who)
                .child(text(r.who.to_string()).font(LABEL).color(soft()))
                .child(text(r.line.to_string()).font(BODY).color(muted()).shrink().truncate())
                .on_press(move |s: &mut Notch, tx: &mut Tx| {
                    s.select(Some(id.clone()), Reads::Now, tx);
                    s.focus(tx);
                }),
        )
    }))
}

// ── Shhh's own jobs ─────────────────────────────────────────────────────────────────────────

fn question(body: El, ask: &Ask) -> El {
    let mut body = body.child(text(ask.question.to_string()).font(SAY).color(INK).wrap().max_w(MEASURE));
    if !ask.detail.is_empty() {
        body = body.child(text(ask.detail.to_string()).font(TEXT).color(soft()).wrap().max_w(MEASURE).pt(6.0));
    }
    if let Some(page) = &ask.page {
        body = body.child(
            el().key("ask-page")
                .role("img")
                .label(format!("The page at {}", page.address))
                .w_full()
                .h(PICTURE_H)
                .mt(14.0)
                .radius(12.0)
                .fill(BLACK)
                .pixels_fit(&page.picture, SurfaceFit::Fit),
        );
    }
    body
}

// ── The keys ────────────────────────────────────────────────────────────────────────────────

type Keys = (&'static [&'static str], &'static str);

const SHEET: [(&str, &[Keys]); 3] = [
    ("Move", &[(&["j", "k"], "Down and up the list"), (&["l", "h"], "Into the full page, and back"), (&["q"], "Close Shhh")]),
    (
        "Act",
        &[
            (&["↵"], "What the button says"),
            (&["⌘↵"], "The same, when it spends money"),
            (&["1", "2"], "Pick an answer"),
            (&["i"], "Reply, or edit the reply that's ready"),
            (&["s"], "Later"),
            (&["d"], "Archive"),
            (&["u"], "Undo"),
        ],
    ),
    ("Talk", &[(&["/"], "Ask Shhh; then / for commands, @ for people"), (&["v"], "Talk, and hang up"), (&["esc"], "Stop typing, or go back")]),
];

fn sheet() -> El {
    let page = col().key("sheet").w_full().grow(1.0).shrink().px(22.0).pt(18.0).gap(18.0).scroll(ScrollSpec::default()).child(text("Keys").font(TITLE).color(INK));
    SHEET.iter().fold(page, |page, (group, keys)| {
        let list = keys.iter().fold(col().grow(1.0).shrink(), |list, (caps, does)| {
            let caps = caps.iter().fold(row().w(84.0).gap(5.0).center_y(), |r, cap| r.child(key_cap(cap)));
            list.child(row().h(29.0).center_y().child(caps).child(text(*does).font(TEXT).color(INK)))
        });
        page.child(row().w_full().child(row().w(72.0).h(29.0).center_y().child(text(*group).font(BODY).color(muted()))).child(list))
    })
}
