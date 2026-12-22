//! Shhh on sample data (`--demo`), and the scenes headless renders draw.

use shhh_core::Channel;
use shhh_store::Triage;

use super::{Agent, Alert, Drawer, FALLBACK_NOTCH, Island, Notch, OnCall, Pointer, Row, STAGE, Said, Source, Stand, To, act, detail::Page, sign_in};
use crate::ui::icons::Brand;
use sign_in::SignIn;

/// What the demo pretends it heard while listening.
pub const HEARD: &str = "Tell Priya I'm in for the cabin, and ask Claude Code how the tests are going";
pub const CATCH_UP: &str = "Priya needs a cabin answer tonight and Jordan booked dinner Thursday at 7. Codex is waiting on you in shhh-voice.";
pub const DEMO_DRAFT: &str = "Yes, I'm in for the 9th to 11th!";

/// `minutes` ago, in Unix seconds.
fn ago(minutes: u64) -> u64 {
    shhh_core::now_unix().saturating_sub(minutes * 60)
}

/// A sample conversation whose last word came `minutes` ago.
pub fn sample_row(channel: Channel, title: &str, body: &str, minutes: u64) -> Row {
    let thread = shhh_core::ThreadId(format!("{}:sample/{title}", channel.key()));
    let at = ago(minutes);
    let time = crate::ui::time::age(at, shhh_core::now_unix());
    Row { brand: Brand::of(channel, ""), title: title.into(), body: body.into(), time, at, thread, unread: minutes < 30, triage: Triage::Untouched }
}

fn sample_agent(name: &str, task: &str, status: &str, busy: bool, minutes: u64) -> Agent {
    let thread = shhh_core::ThreadId(format!("ai:sample/{name}"));
    let stands = vec![Stand { thread: thread.clone(), unread: !busy, triage: Triage::Untouched }];
    Agent { brand: Brand::of(Channel::Ai, name), name: name.into(), task: task.into(), status: status.into(), busy, at: ago(minutes), stands, kind: super::AgentKind::Session(thread) }
}

/// A sample Claude Project with a few threads, as its panel groups them.
fn sample_project() -> Agent {
    use super::{AgentKind, Project, ProjectThread, ThreadState};
    let brand = Brand::of(Channel::Ai, "ai:claude-projects");
    let thread = |title: &str, state, age: &str, n: u32| ProjectThread {
        title: title.into(),
        state,
        age: age.into(),
        brand,
        thread: shhh_core::ThreadId(format!("ai:claude-code/sample-{n}")),
        unread: state == ThreadState::WaitingOnYou,
    };
    let project = Project {
        key: "chan_sample".into(),
        coordinator: Some(shhh_core::ThreadId("ai:claude-projects/chan_sample".into())),
        threads: vec![
            thread("Fix Safari export button", ThreadState::WaitingOnYou, "2m", 1),
            thread("Control Google Home", ThreadState::WaitingOnYou, "9m", 2),
            thread("Group Claude project threads", ThreadState::Working, "now", 3),
            thread("Browser from the notch", ThreadState::Working, "1m", 4),
            thread("Voice model quick tools", ThreadState::Idle, "1h", 5),
        ],
    };
    Agent {
        brand,
        name: "Shhh".into(),
        task: super::feed::project_summary(&project),
        status: "Working".into(),
        busy: true,
        at: ago(0),
        stands: project.threads.iter().map(|t| Stand { thread: t.thread.clone(), unread: t.unread, triage: Triage::Untouched }).collect(),
        kind: AgentKind::Project(Box::new(project)),
    }
}

/// [`sample_project`] opened up.
fn sample_project_page() -> Page {
    Page::Project {
        key: "chan_sample".into(),
        title: "Shhh".into(),
        coordinator: Some(shhh_core::ThreadId("ai:claude-projects/chan_sample".into())),
        lines: vec![
            Said { mine: true, text: "Group the Claude project threads in Shhh.".into() },
            Said { mine: false, text: "On it. I started a thread for it.".into() },
            Said { mine: false, text: "Two threads need you: the Safari fix wants approval to push.".into() },
        ],
    }
}

impl Notch {
    /// Shhh on sample data.
    pub fn demo(notch: (f32, f32)) -> Notch {
        Notch {
            inbox: vec![
                sample_row(Channel::GoogleMessages, "Priya", "Cabin weekend is the 9th–11th. Can you confirm by tonight?", 2),
                sample_row(Channel::Discord, "Jordan · #dinner", "Thursday at 7 works, booking now", 14),
                sample_row(Channel::Email, "GitHub", "Review requested on nvsd/shhh#5", 60),
            ],
            agents: vec![
                sample_project(),
                sample_agent("Claude Code", "shhh: wire plugins into the app", "Running tests", true, 5),
                sample_agent("Codex", "shhh-voice: Gemini Live session", "Waiting for you", false, 30),
            ],
            alerts: vec![Alert {
                brand: Brand::of(Channel::Email, ""),
                name: "Work mail".into(),
                why: "Signed out. Sign in again to keep it syncing.".into(),
                spec: None,
            }],
            directory: std::sync::Arc::new(crate::directory::Directory::sample()),
            ..Notch::new(
                notch,
                Source::Demo {
                    answers: Vec::new(),
                    arrival: Some((
                        2.0,
                        sample_row(Channel::GoogleMessages, "Jordan Ellis", "are we still doing dinner thursday?", 0),
                    )),
                },
            )
        }
    }

    pub(super) fn staged() -> Notch {
        Notch { stage: true, canvas_w: STAGE.0, ..Notch::demo(FALLBACK_NOTCH) }
    }

    pub(super) fn scene(name: &str) -> Notch {
        let mut s = Notch::staged();
        s.island = match name {
            "peek" => Island::Peek { at: 0.0 },
            "open" => Island::Open { drawer: None, pointer: Pointer::Inside, call: OnCall::No },
            "feed" => {
                s.chat.push(Said { mine: true, text: "What's left before the demo?".into() });
                s.chat.push(Said { mine: false, text: answer("What's left before the demo?") });
                s.chat_at = ago(20);
                Island::Open { drawer: Some(Drawer::Feed), pointer: Pointer::Inside, call: OnCall::No }
            }
            "reply" => {
                s.to = To::Person { name: "Priya".into(), thread: s.inbox[0].thread.clone() };
                Island::Open { drawer: Some(Drawer::Feed), pointer: Pointer::Inside, call: OnCall::No }
            }
            // The voice model opened the inbox mid-conversation.
            "on-call" => Island::Open { drawer: Some(Drawer::Feed), pointer: Pointer::Inside, call: OnCall::Yes },
            "detail" => {
                let thread = s.inbox[0].thread.clone();
                s.to = To::Person { name: "Priya".into(), thread: thread.clone() };
                s.pages = vec![Page::Thread {
                    title: "Priya".into(),
                    brand: s.inbox[0].brand,
                    thread,
                    lines: vec![
                        Said { mine: false, text: "Are you coming to the cabin?".into() },
                        Said { mine: true, text: "Probably! Which weekend?".into() },
                        Said { mine: false, text: s.inbox[0].body.clone() },
                    ],
                }];
                Island::Open { drawer: Some(Drawer::Feed), pointer: Pointer::Inside, call: OnCall::No }
            }
            // Later was pressed on Priya's row: how long?
            "later" => {
                let item = super::ItemId::Thread(s.inbox[0].thread.clone());
                s.acting = act::Acting::Picking { item, times: crate::ui::time::later_choices(shhh_core::now_unix()), at: 0 };
                Island::Open { drawer: Some(Drawer::Feed), pointer: Pointer::Inside, call: OnCall::No }
            }
            // Priya's row was just archived.
            "undo" => {
                let row = s.inbox.remove(0);
                s.acting = act::Acting::Done { said: "Archived".into(), gone: Box::new(act::Gone::Message { at: 0, row }), until: f64::MAX };
                Island::Open { drawer: Some(Drawer::Feed), pointer: Pointer::Inside, call: OnCall::No }
            }
            // A Claude Project opened: its coordinator and its threads.
            "project" => {
                s.pages = vec![sample_project_page()];
                s.to = To::Person { name: "the coordinator".into(), thread: shhh_core::ThreadId("ai:claude-projects/chan_sample".into()) };
                Island::Open { drawer: Some(Drawer::Feed), pointer: Pointer::Inside, call: OnCall::No }
            }
            // One of the project's threads opened from it.
            "project-thread" => {
                let thread = shhh_core::ThreadId("ai:claude-code/sample-1".into());
                s.to = To::Person { name: "Fix Safari export button".into(), thread: thread.clone() };
                s.pages = vec![
                    sample_project_page(),
                    Page::Thread {
                        title: "Fix Safari export button".into(),
                        brand: s.agents[0].brand,
                        thread,
                        lines: vec![
                            Said { mine: false, text: "The fix works in Safari and Chrome. Can I push it to main?".into() },
                            Said { mine: true, text: "Yes, push it.".into() },
                        ],
                    },
                ];
                Island::Open { drawer: Some(Drawer::Feed), pointer: Pointer::Inside, call: OnCall::No }
            }
            "chat" => {
                s.chat.push(Said { mine: true, text: "What's left before the demo?".into() });
                s.chat.push(Said { mine: false, text: answer("What's left before the demo?") });
                Island::Open { drawer: Some(Drawer::Chat), pointer: Pointer::Inside, call: OnCall::No }
            }
            "listening" => Island::Listening,
            "talking" => Island::Talking,
            "arrival" => Island::Arrival { at: 0.0 },
            "problem" => {
                s.problem = "Couldn't reach Discord: the connection timed out".into();
                Island::Problem { at: 0.0 }
            }
            "slash" => {
                s.input.replace_text("/");
                Island::Open { drawer: Some(Drawer::Feed), pointer: Pointer::Inside, call: OnCall::No }
            }
            "at" => {
                s.input.replace_text("@");
                Island::Open { drawer: Some(Drawer::Feed), pointer: Pointer::Inside, call: OnCall::No }
            }
            "at-search" => {
                s.input.replace_text("@cl");
                Island::Open { drawer: Some(Drawer::Feed), pointer: Pointer::Inside, call: OnCall::No }
            }
            "at-server" => {
                s.input.replace_text("@");
                s.at = super::at::Scope::Server { id: "rune".into(), name: "Rune".into() };
                Island::Open { drawer: Some(Drawer::Feed), pointer: Pointer::Inside, call: OnCall::No }
            }
            "sign-in" => {
                s.sign_in = SignIn::Active {
                    who: "Discord",
                    step: sign_in::Step::Qr { data: "https://discord.com/ra/sample".into(), hint: "Scan with the Discord app on your phone.".into() },
                };
                Island::Open { drawer: Some(Drawer::Chat), pointer: Pointer::Inside, call: OnCall::No }
            }
            _ => Island::Rest,
        };
        if let Source::Demo { arrival, .. } = &mut s.source {
            *arrival = None;
        }
        s.input.focused = matches!(s.island, Island::Open { .. });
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

