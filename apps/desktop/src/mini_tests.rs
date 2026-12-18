use rune::{App, Env, Mods, Runtime};

use super::*;

fn start() -> Runtime<Mini> {
    let mut rt = App::new(app_spec()).headless_runtime(SIZE, Env { system_dark: false, scale: 1.0 });
    rt.frame(0.0);
    rt
}

fn run(rt: &mut Runtime<Mini>, seconds: f64) {
    for _ in 0..(seconds * 60.0).ceil() as usize {
        rt.frame(1.0 / 60.0);
    }
}

fn press(rt: &mut Runtime<Mini>, key: Key) {
    rt.key(KeyEvent { key, mods: Mods::default() });
    rt.frame(1.0 / 60.0);
}

fn type_in(rt: &mut Runtime<Mini>, text: &str) {
    for ch in text.chars() {
        press(rt, Key::Text(ch.to_string()));
    }
}

fn click(rt: &mut Runtime<Mini>, key: &str) {
    let (x, y) = rt.find(key).unwrap_or_else(|| panic!("{key} is on screen"));
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(1.0 / 60.0);
}

fn top(rt: &Runtime<Mini>) -> &Item {
    rt.state.top.as_ref().expect("the top drawer has something")
}

#[test]
fn a_message_opens_the_top_drawer_and_the_composer_stays_put() {
    let mut rt = start();
    let at_rest = rt.find("composer").expect("the composer is on screen");
    assert!(!rt.state.top_open);
    assert!(rt.state.dest.is_ai(), "Enter goes to AI until someone is picked");

    run(&mut rt, 2.0);
    assert!(rt.state.top_open, "the first sample text arrives by itself");
    assert_eq!(top(&rt).name, "Jordan Ellis");
    assert_eq!(rt.state.dest.name, "Jordan Ellis", "a reply goes back to who wrote");
    assert!(rt.find("line-1-0").is_some(), "their message is in the drawer");
    assert_eq!(rt.find("composer"), Some(at_rest), "the drawer grew without moving the composer");
}

#[test]
fn replying_shows_your_line_marks_it_sent_and_closes_by_itself() {
    let mut rt = start();
    run(&mut rt, 2.0);
    type_in(&mut rt, "yes, 7 works");
    assert_eq!(rt.state.text(), "yes, 7 works");
    press(&mut rt, Key::Enter);

    assert_eq!(rt.state.text(), "");
    let lines = &top(&rt).lines;
    assert_eq!(lines.len(), 2);
    assert!(lines[1].mine);
    assert_eq!(lines[1].text, "yes, 7 works");
    assert_eq!(lines[1].meta, "Sending");

    run(&mut rt, 0.8);
    assert_eq!(top(&rt).lines[1].meta, "Sent");

    run(&mut rt, 2.4);
    assert!(!rt.state.top_open, "the drawer closes once the reply is sent");
    assert!(rt.state.dest.is_ai(), "and the composer goes back to AI");
}

#[test]
fn slash_opens_commands_that_filter_and_run() {
    let mut rt = start();
    type_in(&mut rt, "/");
    assert!(rt.state.menu_open());
    assert!(rt.find("opt-hold").is_some());
    assert!(rt.find("opt-draft").is_some());

    type_in(&mut rt, "ho");
    assert!(rt.find("opt-hold").is_some());
    assert!(rt.find("opt-draft").is_none(), "the list narrows to what matches");

    press(&mut rt, Key::Enter);
    assert!(rt.state.hold);
    assert_eq!(rt.state.text(), "");
    let status = rt.state.status.as_ref().expect("the bottom drawer says what happened");
    assert_eq!(status.tone, Tone::Blue);
    assert!(rt.find("undo").is_some());
}

#[test]
fn holding_keeps_arrivals_behind_the_count_until_undo() {
    let mut rt = start();
    type_in(&mut rt, "/hold");
    press(&mut rt, Key::Enter);
    run(&mut rt, 2.0);
    assert!(!rt.state.top_open, "nothing opens while holding");
    assert_eq!(rt.state.queue.len(), 1);
    assert!(rt.find("count").is_some());
    assert!(rt.find("holding").is_some());

    click(&mut rt, "undo");
    assert!(!rt.state.hold);
    run(&mut rt, 0.5);
    assert!(rt.state.top_open, "the one that waited shows");
    assert!(rt.state.queue.is_empty());
    assert!(rt.find("count").is_none());
}

#[test]
fn at_picks_who_it_goes_to_and_arrivals_wait_while_you_write() {
    let mut rt = start();
    type_in(&mut rt, "@");
    assert_eq!(rt.state.bottom, Bottom::At);
    press(&mut rt, Key::Down);
    press(&mut rt, Key::Down);
    press(&mut rt, Key::Down);
    press(&mut rt, Key::Enter);
    assert_eq!(rt.state.dest.name, "Priya Raman");
    assert!(rt.state.picked);
    assert_eq!(rt.state.text(), "");
    assert!(!rt.state.bottom_open);

    run(&mut rt, 2.0);
    assert!(!rt.state.top_open, "the arriving text doesn't take over mid-message");
    assert_eq!(rt.state.dest.name, "Priya Raman");
    assert_eq!(rt.state.queue.len(), 1);

    type_in(&mut rt, "the 21st works");
    click(&mut rt, "send");
    assert_eq!(top(&rt).name, "Priya Raman");
    assert_eq!(top(&rt).lines[0].text, "the 21st works");

    run(&mut rt, 4.0);
    assert_eq!(top(&rt).name, "Jordan Ellis", "then the one that waited shows");
    assert!(rt.state.top_open);
}

#[test]
fn escape_backs_out_one_step_at_a_time() {
    let mut rt = start();
    run(&mut rt, 2.0);
    type_in(&mut rt, "/dr");
    assert!(rt.state.menu_open());

    press(&mut rt, Key::Escape);
    assert!(!rt.state.bottom_open, "first the list");
    assert_eq!(rt.state.text(), "");
    assert!(rt.state.top_open);

    type_in(&mut rt, "hm");
    press(&mut rt, Key::Escape);
    assert_eq!(rt.state.text(), "", "then what you typed");
    assert!(rt.state.top_open);

    press(&mut rt, Key::Escape);
    assert!(!rt.state.top_open, "then the drawer: later");
}

#[test]
fn draft_fills_the_composer_in_the_ai_colour_until_you_edit_it() {
    let mut rt = start();
    type_in(&mut rt, "/draft");
    press(&mut rt, Key::Enter);
    let status = rt.state.status.as_ref().expect("a yellow note");
    assert_eq!(status.tone, Tone::Yellow, "with nothing to reply to, it says so");

    run(&mut rt, 2.0);
    assert!(rt.state.top_open);
    type_in(&mut rt, "/draft");
    press(&mut rt, Key::Enter);
    assert_eq!(rt.state.text(), "Yes, still on. 7 at the usual place?");
    assert!(rt.state.draft);
    type_in(&mut rt, "!");
    assert!(!rt.state.draft, "once edited it is yours");
}

#[test]
fn asking_ai_answers_in_the_top_drawer() {
    let mut rt = start();
    rt.update(|s, _| s.demo = false);
    type_in(&mut rt, "what did I miss");
    press(&mut rt, Key::Enter);
    assert!(top(&rt).thinking);
    assert!(rt.find("thinking").is_some());
    run(&mut rt, 1.5);
    assert!(!top(&rt).thinking);
    assert_eq!(top(&rt).lines.len(), 2);
    assert!(rt.state.top_open, "an answer stays until you close it");
}

#[test]
fn an_alert_is_not_a_conversation() {
    let mut rt = start();
    rt.update(|s, _| {
        s.started = true;
        let alert = s.make(Sample::Alert);
        s.incoming(alert);
    });
    rt.frame(1.0 / 60.0);
    assert!(rt.find("top-action").is_some(), "it carries its one action");
    assert!(rt.state.dest.is_ai(), "and Enter still goes to AI");
    click(&mut rt, "later");
    assert!(!rt.state.top_open);
}

/// Zack: "The joke about shh is that it's not quiet at all. So don't say that it's quiet."
#[test]
fn nothing_mini_mode_says_calls_it_quiet() {
    let mut said: Vec<String> = Vec::new();
    for (_, set) in app_spec().scenes {
        let mut s = Mini::staged();
        set(&mut s);
        for bottom in [Bottom::Slash, Bottom::At] {
            s.bottom = bottom;
            s.query.clear();
            said.extend(s.options().into_iter().flat_map(|o| [o.label, o.sub]));
        }
        said.extend(s.status.iter().map(|status| status.text.clone()));
        said.extend(s.top.iter().flat_map(|item| item.lines.iter().map(|line| line.text.clone())));
    }
    assert!(!said.is_empty());
    for line in said {
        assert!(!line.to_lowercase().contains("quiet"), "{line:?} says quiet");
    }
}
