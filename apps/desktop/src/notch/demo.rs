//! Shhh on sample data (`--demo`), and the scenes headless renders draw.

use shhh_core::Channel;

use super::{Agent, Alert, Drawer, FALLBACK_NOTCH, Island, Notch, OnCall, Pointer, Row, STAGE, Said, Source, To, sign_in};
use crate::ui::icons::Brand;
use sign_in::SignIn;

/// What the demo pretends it heard while listening.
pub const HEARD: &str = "Tell Priya I'm in for the cabin, and ask Claude Code how the tests are going";
pub const CATCH_UP: &str = "Priya needs a cabin answer tonight and Jordan booked dinner Thursday at 7. Codex is waiting on you in shhh-voice.";
pub const DEMO_DRAFT: &str = "Yes, I'm in for the 9th to 11th!";

pub fn sample_row(channel: Channel, title: &str, body: &str, time: &str) -> Row {
    Row { brand: Brand::of(channel, ""), title: title.into(), body: body.into(), time: time.into(), thread: None }
}

fn sample_agent(name: &str, task: &str, status: &str, busy: bool) -> Agent {
    Agent { brand: Brand::of(Channel::Ai, name), name: name.into(), task: task.into(), status: status.into(), busy, thread: None }
}

impl Notch {
    /// Shhh on sample data.
    pub fn demo(notch: (f32, f32)) -> Notch {
        Notch {
            inbox: vec![
                sample_row(Channel::GoogleMessages, "Priya", "Cabin weekend is the 9th–11th. Can you confirm by tonight?", "2m"),
                sample_row(Channel::Discord, "Jordan · #dinner", "Thursday at 7 works, booking now", "14m"),
                sample_row(Channel::Email, "GitHub", "Review requested on nvsd/shhh#5", "1h"),
            ],
            agents: vec![
                sample_agent("Claude Code", "shhh: wire plugins into the app", "Running tests", true),
                sample_agent("Codex", "shhh-voice: Gemini Live session", "Waiting for you", false),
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
                        sample_row(Channel::GoogleMessages, "Jordan Ellis", "are we still doing dinner thursday?", "now"),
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
            "inbox" => Island::Open { drawer: Some(Drawer::Inbox), pointer: Pointer::Inside, call: OnCall::No },
            "reply" => {
                s.to = To::Person { name: "Priya".into(), thread: None };
                Island::Open { drawer: Some(Drawer::Inbox), pointer: Pointer::Inside, call: OnCall::No }
            }
            "agents" => Island::Open { drawer: Some(Drawer::Agents), pointer: Pointer::Inside, call: OnCall::No },
            // The voice model opened the inbox mid-conversation.
            "on-call" => Island::Open { drawer: Some(Drawer::Inbox), pointer: Pointer::Inside, call: OnCall::Yes },
            "detail" => {
                s.to = To::Person { name: "Priya".into(), thread: None };
                s.panel = super::detail::Panel::Detail {
                    drawer: Drawer::Inbox,
                    index: 0,
                    title: "Priya".into(),
                    brand: s.inbox[0].brand,
                    thread: None,
                    lines: vec![
                        Said { mine: false, text: "Are you coming to the cabin?".into() },
                        Said { mine: true, text: "Probably! Which weekend?".into() },
                        Said { mine: false, text: s.inbox[0].body.clone() },
                    ],
                };
                Island::Open { drawer: Some(Drawer::Inbox), pointer: Pointer::Inside, call: OnCall::No }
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
                Island::Open { drawer: Some(Drawer::Inbox), pointer: Pointer::Inside, call: OnCall::No }
            }
            "at" => {
                s.input.replace_text("@");
                Island::Open { drawer: Some(Drawer::Inbox), pointer: Pointer::Inside, call: OnCall::No }
            }
            "at-search" => {
                s.input.replace_text("@cl");
                Island::Open { drawer: Some(Drawer::Inbox), pointer: Pointer::Inside, call: OnCall::No }
            }
            "at-server" => {
                s.input.replace_text("@");
                s.at = super::at::Scope::Server { id: "rune".into(), name: "Rune".into() };
                Island::Open { drawer: Some(Drawer::Inbox), pointer: Pointer::Inside, call: OnCall::No }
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

