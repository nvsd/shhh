//! The island on your accounts: turns the backend's snapshots into inbox rows, agent sessions
//! and the conversation with Shhh, and sends what you type.

use rune::Waker;
use shhh_core::{AccountId, Channel, ThreadId};

use super::{Agent, CHAT_CAP, Row, Said, To};
use crate::live::{Bridge, Cmd, Update};
use crate::model::{Activity, AccountView, Convo, Msg};

/// The most inbox rows or agent sessions kept from a snapshot.
const KEEP: usize = 20;

/// Your conversation with Shhh: an AI chat on the first AI account.
enum Chat {
    /// Nothing sent yet: the first message starts a chat.
    Fresh,
    /// The chat is being made; what you send meanwhile waits for it.
    Starting { queued: Vec<String> },
    /// The chat exists and its messages fill the Shhh drawer.
    Open(ThreadId),
}

pub struct Feed {
    bridge: Bridge,
    /// The AI account new chats start on, once one is signed in.
    ai: Option<AccountId>,
    chat: Chat,
}

/// What came in since the last poll.
#[derive(Default)]
pub struct Got {
    pub changed: bool,
    /// Another launch of Shhh asked to be shown.
    pub show: bool,
    /// Lines from Shhh itself (errors) for the Shhh drawer.
    pub notes: Vec<String>,
    pub inbox: Option<Vec<Row>>,
    pub agents: Option<Vec<Agent>>,
    pub chat: Option<Vec<Said>>,
}

impl Feed {
    pub fn start() -> Feed {
        Feed { bridge: Bridge::start(), ai: None, chat: Chat::Fresh }
    }

    pub fn set_waker(&self, waker: Waker) {
        self.bridge.set_waker(waker);
    }

    /// Sends `text`. Returns a line for the Shhh drawer when it couldn't go anywhere.
    pub fn send(&mut self, to: &To, text: String) -> Option<&'static str> {
        match to {
            To::Person { thread: Some(thread), .. } => {
                self.bridge.send(Cmd::Send(thread.clone(), text, Vec::new()));
                self.bridge.send(Cmd::Read(thread.clone()));
                None
            }
            To::Person { thread: None, .. } => Some("That conversation isn't on this Mac any more."),
            To::Shhh => {
                let Some(ai) = self.ai.clone() else {
                    return Some("Add an AI account first: run `shhh-cli add claude` (or openai, gemini).");
                };
                match &mut self.chat {
                    Chat::Fresh => {
                        self.bridge.send(Cmd::NewChat(ai, text));
                        self.chat = Chat::Starting { queued: Vec::new() };
                    }
                    Chat::Starting { queued } => queued.push(text),
                    Chat::Open(thread) => self.bridge.send(Cmd::Send(thread.clone(), text, Vec::new())),
                }
                None
            }
        }
    }

    pub fn drain(&mut self) -> Got {
        let mut got = Got::default();
        for update in self.bridge.drain() {
            match update {
                Update::Data { accounts, convos } => {
                    self.ai = first_ai(&accounts);
                    got.inbox = Some(inbox(&convos));
                    got.agents = Some(agents(&convos));
                    got.changed = true;
                }
                Update::Started(thread) => {
                    if let Chat::Starting { queued } = std::mem::replace(&mut self.chat, Chat::Open(thread.clone())) {
                        for text in queued {
                            self.bridge.send(Cmd::Send(thread.clone(), text, Vec::new()));
                        }
                    }
                    self.bridge.send(Cmd::Open(thread, true));
                }
                Update::Moved { from, to } => {
                    if matches!(&self.chat, Chat::Open(t) if *t == from) {
                        self.chat = Chat::Open(to);
                    }
                }
                Update::Messages { thread, msgs } => {
                    if matches!(&self.chat, Chat::Open(t) if *t == thread) {
                        got.chat = Some(said(&msgs));
                        got.changed = true;
                    }
                }
                Update::Show => got.show = true,
                Update::Error(e) => got.notes.push(e),
                _ => {}
            }
        }
        got
    }
}

fn first_ai(accounts: &[AccountView]) -> Option<AccountId> {
    accounts
        .iter()
        .find(|a| a.channel == Channel::Ai && crate::model::chat_name(&a.id).is_some())
        .map(|a| a.id.clone())
}

fn newest_first<'a>(convos: &'a [Convo], keep: impl Fn(&Convo) -> bool) -> Vec<&'a Convo> {
    let mut list: Vec<&Convo> = convos.iter().filter(|c| !c.archived && keep(c)).collect();
    list.sort_by_key(|c| std::cmp::Reverse(c.last_activity));
    list.truncate(KEEP);
    list
}

/// Unread conversations whose last word wasn't yours, newest first.
fn inbox(convos: &[Convo]) -> Vec<Row> {
    let now = shhh_core::now_unix();
    newest_first(convos, |c| {
        c.unread > 0 && !c.muted && !c.preview_from_me && c.channel != Channel::Ai && c.agent.is_none()
    })
    .into_iter()
    .map(|c| {
        let text = if c.preview.trim().is_empty() { c.subject.as_str() } else { c.preview.as_str() };
        let body = if c.preview_who.is_empty() { text.to_owned() } else { format!("{}: {text}", c.preview_who) };
        Row {
            brand: c.brand(),
            title: c.title.clone(),
            body,
            time: crate::ui::time::age(c.last_activity, now),
            thread: Some(c.id.clone()),
        }
    })
    .collect()
}

/// Coding agents' sessions (Claude Code, Codex), newest first.
fn agents(convos: &[Convo]) -> Vec<Agent> {
    newest_first(convos, |c| c.agent.is_some())
        .into_iter()
        .filter_map(|c| {
            let activity = c.agent?;
            let task = c.subtitle.strip_suffix(activity.label()).map_or(c.subtitle.as_str(), |t| t.trim_end_matches(" · "));
            Some(Agent {
                brand: c.brand(),
                name: c.title.clone(),
                task: task.to_owned(),
                status: status(activity).to_owned(),
                busy: activity == Activity::Working,
            })
        })
        .collect()
}

fn status(activity: Activity) -> &'static str {
    match activity {
        Activity::Working => "Working",
        Activity::Waiting => "Waiting for you",
        Activity::Idle => "Idle",
    }
}

/// The chat's newest messages with text, as lines in the Shhh drawer.
fn said(msgs: &[Msg]) -> Vec<Said> {
    let mut lines: Vec<Said> = msgs
        .iter()
        .rev()
        .filter(|m| !m.text.trim().is_empty())
        .take(CHAT_CAP)
        .map(|m| Said { mine: m.from_me, text: m.text.trim().to_owned() })
        .collect();
    lines.reverse();
    lines
}
