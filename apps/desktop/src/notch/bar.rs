//! The bar under the pane, and the keys under that. The bar holds what will be sent and to whom;
//! its button says what Enter does. During a spoken conversation it holds the words and the
//! waveform instead.

use rune::{Align, Cursor, El, KeyEvent, LoopSpec, Tx, col, el, icon, row, spacer, text, text_input};

use super::act::{Acting, Tone};
use super::item::{ItemId, Kind};
use super::look::{self, BLACK, I_MIC, INK, INPUT, LABEL, META, faint, green, hint, muted, paper_button, pink, raised, soft};
use super::mode::{Mode, Press};
use super::nav::Width;
use super::{Event, Island, Notch, OnCall, To};
use crate::directory::Go;
use crate::ui::time::Later;

pub fn view(s: &Notch) -> El {
    let bar = match s.island {
        Island::Open { call: OnCall::No, .. } => writing(s),
        _ if s.writing_to().is_some() => writing(s),
        Island::Open { call, .. } => on_call(s, call),
        _ => writing(s),
    };
    col().key("bottom").w_full().child(row().w_full().px(10.0).child(bar)).child(hints(s))
}

fn writing(s: &Notch) -> El {
    let button = s.button();
    let shell = row().key("bar").w_full().h(54.0).pl(16.0).pr(9.0).gap(12.0).center_y().radius(14.0);
    let (name, words) = match s.writing_to() {
        Some(to) => {
            let shhh = *to == To::Shhh;
            let name = match to {
                To::Shhh => "Shhh".to_owned(),
                To::Person { name, .. } | To::New { name, .. } => name.clone(),
                To::Job { .. } => "Answer".to_owned(),
            };
            let shell = shell.fill(BLACK).border(2.0, if shhh { pink() } else { INK });
            let mic = if s.can_listen() && s.sign_in.secret_label().is_none() { mic() } else { el() };
            return shell
                .child(label(&name, if shhh { pink() } else { soft() }))
                .child(input(s, to))
                .child(mic)
                .child(press_button(&button.label, button.key));
        }
        None => resting(s),
    };
    shell
        .fill(raised())
        .child(label(&name, soft()))
        .child(
            row()
                .key("bar-words")
                .role("button")
                .label("Write")
                .grow(1.0)
                .shrink()
                .h(40.0)
                .center_y()
                .cursor(Cursor::Text)
                .child(words)
                .on_press(|s: &mut Notch, tx: &mut Tx| s.command(Press::Write, tx)),
        )
        .child(press_button(&button.label, button.key))
}

/// What the bar says while letters are commands: who it goes to, and the reply that's ready.
fn resting(s: &Notch) -> (String, El) {
    let quiet = |says: &str| text(says.to_owned()).font(INPUT).color(muted()).truncate();
    let Some(page) = s.page() else { return ("Shhh".to_owned(), quiet("Press / to ask anything")) };
    let name = page.who.clone();
    if let Some(it) = s.item(&page.id) {
        match &it.kind {
            Kind::Alert { .. } => return (name, quiet("Signed out")),
            Kind::Shhh => return (name, quiet("Press / to ask another")),
            Kind::Ask(ask) if ask.spends => return (name, quiet("Nothing is paid until you press ⌘↵")),
            Kind::Ask(_) => return (name, quiet("Press i to answer in your own words")),
            _ if it.failed() => return (name, text("Your message wasn't sent.").font(INPUT).color(look::red()).truncate()),
            Kind::Project(_) if it.thread.is_none() => return (name, quiet("Connect Claude Projects to talk to the coordinator")),
            _ => {}
        }
        if let Some(o) = it.options().get(s.choice) {
            return (name, text(o.title.to_string()).font(INPUT).color(INK).truncate());
        }
    }
    let ready = page.thread.as_ref().and_then(|t| s.drafts.get(t).map(String::as_str).or(s.ready(t)));
    match ready {
        Some(reply) => (name, text(reply.split_whitespace().collect::<Vec<_>>().join(" ")).font(INPUT).color(INK).truncate()),
        None => (name, quiet("Press i to write")),
    }
}

fn label(name: &str, ink: rune::Color) -> El {
    text(name.to_owned()).font(LABEL).color(ink).max_w(180.0).truncate()
}

fn press_button(label: &str, cap: &str) -> El {
    paper_button("enter", label, cap).on_press(|s: &mut Notch, tx: &mut Tx| {
        // Clicking it is deliberate enough for money too: it says the price.
        s.enter(true, tx);
        s.focus(tx);
    })
}

fn input(s: &Notch, to: &To) -> El {
    let secret = s.sign_in.secret_label().filter(|_| *to == To::Shhh);
    let placeholder = match (to, secret) {
        (_, Some(label)) => label.to_owned(),
        (To::Shhh, None) => "Ask anything, / for commands, @ for people and places".to_owned(),
        (To::Person { .. }, None) => "Write a reply".to_owned(),
        (To::Job { .. }, None) => "Answer in your own words".to_owned(),
        (To::New { go: Go::Agent(_), .. }, None) => "What should it do?".to_owned(),
        (To::New { .. }, None) => "Write a message".to_owned(),
    };
    let input = text_input(&s.input, INPUT)
        .key("input")
        .label("Message")
        .placeholder(placeholder, faint())
        .color(INK)
        .single_line()
        .align_y(Align::Center)
        .grow(1.0)
        .shrink()
        .h(40.0)
        .on_edit(|s: &mut Notch| &mut s.input)
        .on_input_key(|s: &mut Notch, ev: &KeyEvent, tx: &mut Tx| s.bar_key(ev, tx))
        .on_submit(|s: &mut Notch, tx: &mut Tx| s.enter(false, tx));
    if secret.is_some() { input.secure() } else { input }
}

fn mic() -> El {
    el().key("mic")
        .role("button")
        .label("Dictate")
        .size(32.0, 32.0)
        .radius(10.0)
        .center()
        .cursor(Cursor::Pointer)
        .hover_fill(look::hover())
        .child(icon(&I_MIC, 17.0).color(soft()))
        .on_press(|s: &mut Notch, tx: &mut Tx| s.on(Event::Mic, tx))
}

// ── Talking ─────────────────────────────────────────────────────────────────────────────────

/// How many bars the waveform has.
const BARS: usize = 56;

/// The words being said, and that someone can hear.
fn on_call(s: &Notch, call: OnCall) -> El {
    let (mine, words) = s.heard();
    let words = match call {
        OnCall::Connecting => "Connecting…".to_owned(),
        _ if words.is_empty() => "Go ahead, I'm listening.".to_owned(),
        _ => words,
    };
    let ink = if mine { soft() } else { INK };
    let head = row()
        .w_full()
        .gap(14.0)
        .child(col().grow(1.0).shrink().child(text(words).font(look::SAY).color(ink).wrap().max_lines(3)))
        .child(paper_button("hang-up", "Hang up", "v").on_press(|s: &mut Notch, tx: &mut Tx| s.on(Event::Hangup, tx)));
    let bar = col().key("call").w_full().pt(14.0).pb(10.0).pl(18.0).pr(14.0).gap(8.0).radius(14.0).fill(raised()).child(head);
    if call == OnCall::Connecting { bar } else { bar.child(wave(if mine { INK } else { pink() })) }
}

fn wave(ink: rune::Color) -> El {
    let bars = row().key("wave").role("img").label("Talking").w_full().h(36.0).gap(5.0).center_y();
    (0..BARS).fold(bars, |bars, i| {
        let u = i as f32 / (BARS - 1) as f32;
        let tall = ((u * 17.0).sin() * 0.6 + (u * 41.0).sin() * 0.4).abs() * (std::f32::consts::PI * u).sin();
        let bar = el().w(4.0).h(5.0 + 31.0 * tall).radius(2.0).fill(ink);
        bars.child(bar.looping(LoopSpec::scale(0.7 + 0.09 * (i % 5) as f64, 0.05 * (i % 7) as f64, 0.35, 1.0)))
    })
}

// ── Under the bar ───────────────────────────────────────────────────────────────────────────

fn hints(s: &Notch) -> El {
    let line = row().key("hints").w_full().h(38.0).px(14.0).gap(8.0).center_y();
    if let Acting::Picking { item, times } = &s.acting {
        let line = line.child(text("Bring it back").font(META).color(muted()).px(6.0));
        return times.iter().fold(line, |line, time| line.child(time_button(item.clone(), *time)));
    }
    if s.writing_to().is_some() {
        let line = line.child(run("esc", "esc", "Stop typing", muted(), |s, tx| s.stop_writing(tx)));
        let line = if s.writing_to() == Some(&To::Shhh) {
            line.child(run("pick-ask", "", &s.ask_chip(), muted(), |s, tx| s.open_menu("/ask", tx))).child(run(
                "pick-voice",
                "",
                &s.voice_chip(),
                muted(),
                |s, tx| s.open_menu("/voice", tx),
            ))
        } else {
            line
        };
        return line.child(spacer());
    }
    let mut line = line;
    if s.page().is_some_and(|p| p.thread.is_some()) {
        let label = if s.page().and_then(|p| p.thread.as_ref()).is_some_and(|t| s.ready(t).is_some()) { "Edit" } else { "Reply" };
        line = line.child(command("write", "i", label, Press::Write));
    }
    line = line.child(command("ask", "/", "Ask Shhh", Press::Ask));
    // What was just done takes the room of what's needed least.
    let said = matches!(s.acting, Acting::Said { .. });
    if s.leaving().is_some() {
        line = line.child(command("later", "s", "Later", Press::Later));
        if !said {
            line = line.child(run("later-when", "", "…", muted(), |s, tx| {
                s.ask_later(tx);
                s.focus(tx);
            }));
        }
        line = line.child(command("archive", "d", "Archive", Press::Archive));
    } else if s.page().is_some_and(|p| matches!(p.id, ItemId::Ask(_))) {
        line = line.child(command("archive", "d", "Say no", Press::Archive));
    }
    if s.page().is_some() && !said {
        let (cap, label, does) = if s.width == Width::Full { ("h", "Back", Press::Out) } else { ("l", "Full page", Press::In) };
        line = line.child(command("width", cap, label, does));
    }
    line = line.child(spacer());
    if let Acting::Said { what, tone, .. } = &s.acting {
        let ink = if *tone == Tone::Done { green() } else { look::red() };
        line = line.child(text(what.to_string()).key("said").role("status").font(META).color(ink));
        if *tone == Tone::Done && s.can_undo() {
            line = line.child(command("undo", "u", "Undo", Press::Undo));
        }
    }
    if said && s.can_undo() {
        return line;
    }
    line.child(command("keys-list", "?", if s.mode == Mode::Sheet { "Close" } else { "Keys" }, Press::Sheet))
}

fn command(key: &'static str, cap: &str, label: &str, press: Press) -> El {
    run(key, cap, label, muted(), move |s, tx| {
        s.command(press, tx);
        s.focus(tx);
    })
}

fn run(key: &'static str, cap: &str, label: &str, ink: rune::Color, does: impl Fn(&mut Notch, &mut Tx) + 'static) -> El {
    hint(key, cap, label, ink).on_press(does)
}

fn time_button(item: ItemId, time: Later) -> El {
    hint(time.label, "", time.label, INK).on_press(move |s: &mut Notch, tx: &mut Tx| {
        s.put_off(&item, time, tx);
        s.focus(tx);
    })
}
