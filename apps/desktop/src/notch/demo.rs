//! Shhh on sample data (`--demo`), and the scenes headless renders draw.

use shhh_core::{Choice, Prepared, ThreadId};
use shhh_store::Triage;

use super::island::Held;
use super::item::{Item, ItemId, Kind, Project, ProjectThread, Stand, ThreadState};
use super::mode::Mode;
use super::nav::Width;
use super::page::Related;
use super::said::{Body, Change, Said, Step};
use super::sign_in::{self, SignIn};
use super::{FALLBACK_NOTCH, Island, Notch, OnCall, STAGE, Source, To, act, gather};
use crate::harness::asks::Ask;
use crate::live::Reads;
use crate::ui::icons::Brand;

/// What the demo pretends it heard while listening.
pub const HEARD: &str = "Tell Priya I'm in for the cabin, and ask Claude Code how the tests are going";
pub const CATCH_UP: &str = "Priya needs a cabin answer tonight and Jordan booked dinner Thursday at 7. Codex is waiting on you in shhh-voice.";
pub const DEMO_DRAFT: &str = "Yes, I'm in for the 9th to 11th!";

/// `minutes` ago, in Unix seconds.
fn ago(minutes: u64) -> u64 {
    shhh_core::now_unix().saturating_sub(minutes * 60)
}

fn id(name: &str) -> ThreadId {
    ThreadId(format!("ai:sample/{name}"))
}

fn ready(ask: &str, verb: &str, reply: &str) -> Prepared {
    Prepared { needs: true, ask: ask.into(), verb: verb.into(), reply: reply.into(), options: Vec::new() }
}

/// A sample item whose last word came `minutes` ago.
fn sample(name: &str, brand: Brand, who: &str, source: &str, line: &str, minutes: u64) -> Item {
    let at = ago(minutes);
    Item {
        id: ItemId::Thread(id(name)),
        brand,
        who: who.into(),
        source: source.into(),
        line: line.into(),
        time: crate::ui::time::age(at, shhh_core::now_unix()),
        at,
        needs: false,
        busy: false,
        prepared: None,
        stands: vec![Stand { thread: id(name), triage: Triage::Untouched }],
        thread: Some(id(name)),
        kind: Kind::Conversation { mail: brand == Brand::Gmail, failed: false, private: false },
    }
}

fn agent(name: &str, brand: Brand, who: &str, source: &str, line: &str, minutes: u64) -> Item {
    let project = source.ends_with("project").then(|| "chan_sample".into());
    Item { kind: Kind::Session { failed: false, private: false, project }, ..sample(name, brand, who, source, line, minutes) }
}

fn asking(item: Item, prepared: Prepared) -> Item {
    Item { needs: true, line: prepared.ask.to_string(), prepared: Some(prepared), ..item }
}

fn project() -> Item {
    let thread = |name: &str, title: &str, state, age: &str, line: &str| ProjectThread {
        title: title.into(),
        state,
        age: age.into(),
        brand: Brand::Claude,
        thread: id(name),
        line: line.into(),
    };
    let project = Project {
        threads: vec![
            thread("safari", "Fix Safari export button", ThreadState::WaitingOnYou, "3m", "The fix works. Can I push it?"),
            thread("home", "Control Google Home", ThreadState::WaitingOnYou, "9m", "Which speaker should answer by default?"),
            thread("group", "Group project threads", ThreadState::Working, "now", "Building the grouped rows"),
            thread("tools", "Voice model quick tools", ThreadState::Idle, "3h", "Merged, and nothing left over."),
        ],
    };
    Item {
        id: ItemId::Project("chan_sample".into()),
        line: gather::summary(&project),
        busy: true,
        kind: Kind::Project(Box::new(project)),
        ..sample("coordinator", Brand::Claude, "Shhh", "Claude project", "", 1)
    }
}

fn items() -> Vec<Item> {
    let speakers = Prepared {
        options: vec![
            Choice { title: "Kitchen".into(), detail: "You used it 9 of the last 10 times".into(), reply: "Use the kitchen speaker.".into() },
            Choice { title: "Whichever is nearest".into(), detail: "Needs one more day of work".into(), reply: "Whichever is nearest.".into() },
        ],
        ..ready("Which speaker should Shhh talk through when you don't name one?", "Answer", "")
    };
    vec![
        asking(sample("priya", Brand::Messages, "Priya", "Google Messages", "", 2), ready("Can you confirm the cabin by tonight?", "Send", DEMO_DRAFT)),
        project(),
        asking(
            agent("safari", Brand::Claude, "Fix Safari export button", "Shhh project", "", 3),
            ready("The export button works in Safari again. Can I push it to main?", "Approve push", "Yes, push it to main."),
        ),
        Item { busy: true, ..agent("cc", Brand::Claude, "Claude Code", "shhh · main", "Checking that plugins load", 5) },
        asking(agent("home", Brand::Claude, "Control Google Home", "Shhh project", "", 9), speakers),
        sample("jordan", Brand::Discord, "Jordan", "Discord · #dinner", "Thursday at 7 works, booking now", 14),
        sample("sam", Brand::Gmail, "Sam", "Cabin options", "Found one: Fern Hollow, $480 for both nights", 22),
        asking(agent("codex", Brand::OpenAi, "Codex", "shhh-voice · main", "", 30), ready("Can I add cpal, so the microphone works?", "Allow", "Yes, add cpal.")),
        sample("mika", Brand::Discord, "Mika", "Discord", "I can drive Friday, three seats", 63),
        sample("github", Brand::Gmail, "GitHub", "Review requested", "Review requested on nvsd/shhh#5", 66),
        sample("coffee", Brand::Gmail, "Figure Coffee", "Your order", "Your beans have shipped", 240),
        gather::ask(Ask {
            id: 1,
            question: "Fern Hollow is free that weekend. Reserve it for $480?".into(),
            detail: "Two bedrooms, sleeps four, dogs welcome. October 9 to 11, four guests, free to cancel until the 2nd.".into(),
            verb: "Reserve for $480".into(),
            options: Vec::new(),
            spends: true,
            page: None,
            at: ago(34),
        }),
    ]
}

/// A sample conversation's messages, and what's related to it.
pub fn page(thread: &ThreadId) -> (Vec<Said>, Vec<Related>) {
    let say = |mine: bool, minutes: u64, text: &str| Said { at: ago(minutes), ..Said::new(mine, text) };
    let did = |minutes: u64, verb: &str, detail: &str, diff: Vec<Change>| Said {
        at: ago(minutes),
        body: Body::Step(Step { verb: verb.into(), detail: detail.into(), failed: false, diff }),
        ..Said::new(false, "")
    };
    let see = |name: &str, who: &str, line: &str| Related { id: ItemId::Thread(id(name)), who: who.into(), line: line.into() };
    match thread.0.trim_start_matches("ai:sample/") {
        "priya" => (
            vec![
                say(false, 3000, "Sam found a cabin with a wood stove. I'm a little in love with it."),
                say(false, 8, "Are you coming?"),
                say(true, 5, "Probably! Which weekend?"),
                say(false, 2, "Cabin is the 9th to 11th. Can you confirm by tonight?"),
            ],
            vec![see("sam", "Sam", "Fern Hollow, $480 for both nights"), see("mika", "Mika", "I can drive Friday, three seats")],
        ),
        "safari" => (
            vec![
                say(true, 40, "The export button does nothing in Safari. Can you look?"),
                did(24, "Read", "src/export.ts", Vec::new()),
                did(
                    12,
                    "Edited",
                    "src/export.ts",
                    vec![
                        Change::Kept("const button = find('export');".into()),
                        Change::Removed("button.onclick = async () => save(await build(rows));".into()),
                        Change::Added("const file = build(rows);".into()),
                        Change::Added("button.onclick = () => save(file);".into()),
                    ],
                ),
                did(4, "Ran", "npm test -- export", Vec::new()),
                say(false, 3, "Safari blocked the download because it started after a wait. The file is ready before you click now, and exporting works in Safari, Chrome and Firefox. Can I push it to main?"),
            ],
            Vec::new(),
        ),
        "home" => (vec![say(false, 9, "Every speaker answers now. Which one should Shhh use when you don't name one?")], Vec::new()),
        "cc" => (
            vec![
                say(true, 20, "Wire the plugins into the app."),
                did(12, "Edited", "src/plugins/mod.rs", Vec::new()),
                did(7, "Ran", "cargo build", Vec::new()),
                did(0, "Ran", "shhh-cli plugins", Vec::new()),
                say(false, 0, "Checking that plugins load through the app."),
            ],
            Vec::new(),
        ),
        "codex" => (
            vec![
                say(true, 50, "Make voice hear me."),
                did(
                    31,
                    "Edited",
                    "crates/shhh-voice/Cargo.toml",
                    vec![Change::Kept("tokio = { workspace = true }".into()), Change::Added("cpal = \"0.16\"".into())],
                ),
                say(false, 30, "Voice connects today, but it can't hear you. It takes one new dependency, cpal, and nothing else changes. OK to add it?"),
            ],
            vec![see("cc", "Claude Code", "Checking that plugins load")],
        ),
        "jordan" => (
            vec![say(false, 26, "Dinner this week?"), say(true, 20, "Thursday? Anywhere with noodles."), say(false, 14, "Thursday at 7 works, booking now")],
            Vec::new(),
        ),
        "sam" => (
            vec![Said { who: "Sam".into(), ..say(false, 22, "Found one: Fern Hollow, $480 for both nights.\n\nTwo bedrooms and a dock. Someone just needs to book it before it goes.") }],
            vec![see("priya", "Priya", "Cabin is the 9th to 11th")],
        ),
        "coordinator" => (
            vec![
                say(true, 60, "Group the Claude project threads in Shhh."),
                say(false, 58, "On it. I started a thread for it."),
                say(false, 1, "Two threads need you: the Safari fix wants approval to push, and Google Home needs a speaker."),
            ],
            Vec::new(),
        ),
        _ => (Vec::new(), Vec::new()),
    }
}

impl Notch {
    /// Shhh on sample data.
    pub fn demo(notch: (f32, f32)) -> Notch {
        let arrival = asking(
            sample("jordan-ellis", Brand::Messages, "Jordan Ellis", "Google Messages", "", 0),
            ready("Are we still doing dinner Thursday?", "Send", "Yes! 7 works for me."),
        );
        Notch {
            items: items(),
            directory: std::sync::Arc::new(crate::directory::Directory::sample()),
            ..Notch::new(notch, Source::Demo { answers: Vec::new(), arrival: Some((2.0, Box::new(arrival))) })
        }
    }

    pub(super) fn staged() -> Notch {
        Notch { stage: true, canvas_w: STAGE.0, ..Notch::demo(FALLBACK_NOTCH) }
    }

    /// Select a sample item, as opening it does.
    fn on_item(&mut self, id: ItemId) {
        let item = self.item(&id).map(|it| it.into_owned());
        self.marked = Some(id);
        self.open_page(item.as_ref(), Reads::Now);
    }

    fn write_scene(&mut self, to: To, text: &str) {
        self.mode = Mode::Writing(to);
        self.input.replace_text(text);
        self.input.focused = true;
    }

    fn chat_scene(&mut self) {
        self.chat.push(Said { at: ago(20), ..Said::new(true, "What's left before the demo?") });
        self.chat.push(Said { at: ago(20), ..Said::new(false, answer("What's left before the demo?")) });
        self.chat_at = ago(20);
    }

    pub(super) fn scene(name: &str) -> Notch {
        let mut s = Notch::staged();
        if let Source::Demo { arrival, .. } = &mut s.source {
            *arrival = None;
        }
        let open = Island::Open { held: Held::Keyboard, call: OnCall::No };
        s.island = open;
        let thread = |name: &str| ItemId::Thread(id(name));
        match name {
            "peek" => s.island = Island::Peek { at: 0.0 },
            "arrival" => s.island = Island::Arrival { at: 0.0 },
            "listening" => s.island = Island::Listening,
            "talking" => s.island = Island::Talking,
            "problem" => {
                s.problem = "Couldn't reach Discord: the connection timed out".into();
                s.island = Island::Problem { at: 0.0 };
            }
            "open" => s.on_item(thread("priya")),
            "reply" => {
                s.on_item(thread("priya"));
                s.write_scene(To::Person { name: "Priya".into(), thread: id("priya") }, "Yes, I'm in for the 9th to 11th! Mika can drive.");
            }
            "thread" => s.on_item(thread("sam")),
            "agent" => s.on_item(thread("safari")),
            "agent-full" => {
                s.on_item(thread("safari"));
                s.width = Width::Full;
            }
            "choice" => s.on_item(thread("home")),
            "project" => s.on_item(ItemId::Project("chan_sample".into())),
            "project-thread" => {
                s.on_item(ItemId::Project("chan_sample".into()));
                s.open_project_thread(&id("group"));
                s.width = Width::Full;
            }
            "ask" => s.on_item(ItemId::Ask(1)),
            "alert" => {
                s.items.push(gather::alert(Brand::Gmail, "Work mail".into(), "Signed out. Sign in again to keep it syncing.".into(), None));
                s.on_item(ItemId::Alert("Work mail".into()));
            }
            "shhh" => {
                s.chat_scene();
                s.on_item(ItemId::Shhh);
            }
            "clear" => s.items.retain(|it| !it.needs),
            "keys" => {
                s.on_item(thread("priya"));
                s.mode = Mode::Sheet;
            }
            "later" => {
                s.on_item(thread("priya"));
                s.acting = act::Acting::Picking { item: thread("priya"), times: crate::ui::time::later_choices(shhh_core::now_unix()) };
            }
            // Priya was just answered, and the next one took its place.
            "sent" => {
                let item = s.items[0].clone();
                s.items[0].needs = false;
                s.items[0].line = format!("You: {DEMO_DRAFT}");
                s.undos.push(act::Undo { item, how: act::How::Away });
                s.acting = act::Acting::Said { what: "Sent to Priya".into(), tone: act::Tone::Done, until: f64::MAX };
                s.on_item(thread("safari"));
            }
            "slash" | "at" | "at-search" | "at-server" => {
                s.on_item(thread("priya"));
                s.write_scene(To::Shhh, if name == "slash" { "/" } else if name == "at-search" { "@cl" } else { "@" });
                if name == "at-server" {
                    s.at = super::at::Scope::Server { id: "rune".into(), name: "Rune".into() };
                }
            }
            "sign-in" => {
                s.sign_in = SignIn::Active {
                    who: "Discord",
                    step: sign_in::Step::Qr { data: "https://discord.com/ra/sample".into(), hint: "Scan with the Discord app on your phone.".into() },
                };
                s.on_item(ItemId::Shhh);
            }
            "secret" => {
                s.sign_in = SignIn::Active {
                    who: "OpenAI",
                    step: sign_in::Step::Secret { label: "OpenAI API key".into(), hint: "Make one in the page that opened.".into() },
                };
                s.on_item(ItemId::Shhh);
                s.write_scene(To::Shhh, "");
            }
            "on-call" => {
                s.on_item(thread("safari"));
                s.island = Island::Open { held: Held::Keyboard, call: OnCall::Yes };
            }
            _ => s.island = Island::Rest,
        }
        s
    }
}

/// A canned reply: the demo has no model behind it.
pub fn answer(said: &str) -> String {
    let lower = said.to_lowercase();
    if lower.contains("priya") {
        "Sent to Priya on Messages: \"I'm in for the cabin!\" Claude Code is on its last test file, 212 of 230 passing.".into()
    } else if lower.contains("demo") {
        "Two things: Priya wants a cabin answer tonight, and Codex is waiting on you in shhh-voice.".into()
    } else {
        format!("On it. (Demo: no model is connected, so this is a canned answer to \"{said}\".)")
    }
}
