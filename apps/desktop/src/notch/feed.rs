//! The island on your accounts: turns the backend's snapshots into inbox rows, agent sessions
//! and the conversation with Shhh, and sends what you type.

use std::collections::HashMap;

use rune::Waker;
use shhh_core::model::AccountState;
use shhh_core::{AccountId, Channel, LoginStep, ThreadId};
use shhh_store::Triage;

use super::{Agent, AgentKind, Alert, CHAT_CAP, Project, ProjectThread, Row, Said, Stand, ThreadState, To};
use crate::directory::Go;
use crate::live::{Bridge, Cmd, Update};
use crate::model::{Activity, AccountView, Convo, Msg};

/// The most inbox rows or agent sessions kept from a snapshot.
const KEEP: usize = 20;

/// Which waiting conversations the inbox has shown, so a newer message can drop the island (a
/// conversation you just acted on is no arrival).
enum Seen {
    /// No snapshot yet: the first one fills the inbox without any arrivals.
    Nothing,
    /// Each conversation in the last snapshot that was unread or back from Later, with when it
    /// got there.
    Waiting(HashMap<ThreadId, u64>),
}

/// Your conversation with Shhh: an AI chat on the first AI account.
enum Chat {
    /// Nothing sent yet: the first message starts a chat.
    Fresh,
    /// The chat is being made; what you send meanwhile waits for it.
    Starting { queued: Vec<String> },
    /// The chat exists and its messages fill the Shhh drawer.
    Open(ThreadId),
}

/// The conversation the backend follows (it follows one at a time).
enum Following {
    /// The Shhh chat, once there is one.
    Chat,
    /// A conversation opened in a panel.
    Thread(ThreadId),
}

pub struct Feed {
    bridge: Bridge,
    following: Following,
    /// The AI account new chats start on, once one is signed in.
    ai: Option<AccountId>,
    /// The AI accounts that can answer, as (account, name, detail), for the picker.
    answerers: Vec<(AccountId, String, String)>,
    /// The one the person picked ([`crate::choices`]), if any.
    ask: Option<AccountId>,
    chat: Chat,
    seen: Seen,
    lookup: Lookup,
    /// Accounts that were having trouble at the last snapshot, and why, so each new trouble
    /// is reported once.
    troubled: Vec<(AccountId, String)>,
}

/// Whether the `@` directory matches the store.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Lookup {
    /// Something changed since it was built (or it never was).
    Stale,
    /// Asked for; the answer is on its way.
    Asked,
    /// Asked for, and the store changed after.
    Outdated,
    Current,
}

/// What came in since the last poll.
#[derive(Default)]
pub struct Got {
    pub changed: bool,
    /// Another launch of Shhh asked to be shown.
    pub show: bool,
    /// Lines from Shhh itself (errors) for the Shhh drawer.
    pub notes: Vec<String>,
    /// Something new is waiting in the inbox.
    pub arrived: bool,
    /// The sign-in's next steps.
    pub login: Vec<LoginStep>,
    /// An AI draft for a reply to this conversation.
    pub draft: Option<(ThreadId, String)>,
    pub inbox: Option<Vec<Row>>,
    /// A fresh `@` directory.
    pub directory: Option<std::sync::Arc<crate::directory::Directory>>,
    pub alerts: Option<Vec<Alert>>,
    pub agents: Option<Vec<Agent>>,
    pub chat: Option<Vec<Said>>,
    /// When Shhh's conversation last moved, from the store.
    pub chat_at: Option<u64>,
    /// Messages of the conversation open in a panel.
    pub followed: Option<(ThreadId, Vec<Said>)>,
    /// What a voice conversation needs to connect.
    pub voice_auth: Option<Result<crate::talk::VoiceAuth, String>>,
    /// Answers to the voice conversation's tool calls, by call id.
    pub voice_tools: Vec<(String, serde_json::Value)>,
}

impl Feed {
    pub fn start() -> Feed {
        let ask = crate::choices::load().ask.map(|id| AccountId(id.into()));
        Feed { bridge: Bridge::start(), following: Following::Chat, ai: None, answerers: Vec::new(), ask, chat: Chat::Fresh, seen: Seen::Nothing, lookup: Lookup::Stale, troubled: Vec::new() }
    }

    /// Load a conversation for a panel, and follow its changes.
    pub fn follow(&mut self, thread: ThreadId) {
        self.bridge.send(Cmd::Open(thread.clone(), true));
        self.following = Following::Thread(thread);
    }

    /// The panel closed: follow the Shhh chat again.
    pub fn unfollow(&mut self) {
        self.following = Following::Chat;
        if let Chat::Open(thread) = &self.chat {
            self.bridge.send(Cmd::Open(thread.clone(), true));
        }
    }

    pub fn cmd(&self, cmd: Cmd) {
        self.bridge.send(cmd);
    }

    /// `@` is being typed: rebuild the directory if the store changed since.
    pub fn want_directory(&mut self) {
        if self.lookup == Lookup::Stale {
            self.bridge.send(Cmd::Directory);
            self.lookup = Lookup::Asked;
        }
    }

    pub fn set_waker(&self, waker: Waker) {
        self.bridge.set_waker(waker);
    }

    /// Sends `text`. Returns a line for the Shhh drawer when it couldn't go anywhere.
    pub fn send(&mut self, to: &To, text: String) -> Option<&'static str> {
        match to {
            To::Person { thread, .. } => {
                self.bridge.send(Cmd::Send(thread.clone(), text, Vec::new()));
                self.bridge.send(Cmd::Read(thread.clone()));
                None
            }
            To::New { go: Go::Agent(worker), .. } => {
                self.bridge.send(Cmd::Delegate(worker, text));
                None
            }
            To::New { go: Go::Chat(account), .. } => {
                self.bridge.send(Cmd::NewChat(account.clone(), text));
                self.chat = Chat::Starting { queued: Vec::new() };
                None
            }
            To::New { go, .. } => {
                self.bridge.send(Cmd::SendTo(go.clone(), text));
                None
            }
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

    /// An account that just started having trouble ("phone offline", retrying after an
    /// error) is a problem worth showing; one that stays in trouble isn't shown again.
    fn report_trouble(&mut self, accounts: &[AccountView]) {
        let now: Vec<(AccountId, String)> = accounts
            .iter()
            .filter_map(|a| match &a.state {
                AccountState::Degraded(why) => Some((a.id.clone(), why.clone())),
                _ => None,
            })
            .collect();
        for (id, why) in &now {
            if !self.troubled.iter().any(|(was, said)| was == id && said == why) {
                let name = accounts.iter().find(|a| a.id == *id).map_or("An account", |a| a.label.as_str());
                crate::problems::report(format!("{name}: {why}"));
            }
        }
        self.troubled = now;
    }

    /// The AI accounts that can answer typed questions, and the one that does.
    pub fn answerers(&self) -> (&[(AccountId, String, String)], Option<&AccountId>) {
        (&self.answerers, self.ai.as_ref())
    }

    /// Answer typed questions with `account` from now on, in a new chat.
    pub fn ask_with(&mut self, account: AccountId) {
        let mut choices = crate::choices::load();
        choices.ask = Some(account.as_str().into());
        crate::choices::save(&choices);
        self.ai = Some(account.clone());
        self.ask = Some(account);
        self.chat = Chat::Fresh;
    }

    pub fn drain(&mut self) -> Got {
        let mut got = Got::default();
        for update in self.bridge.drain() {
            match update {
                Update::Data { accounts, convos } => {
                    self.answerers = accounts
                        .iter()
                        .filter(|a| a.channel == Channel::Ai && crate::model::chat_name(&a.id).is_some())
                        .map(|a| (a.id.clone(), a.label.clone(), a.handle.clone()))
                        .collect();
                    let picked = self.ask.as_ref().filter(|id| self.answerers.iter().any(|(a, ..)| a == *id));
                    self.ai = picked.cloned().or_else(|| first_ai(&accounts));
                    self.report_trouble(&accounts);
                    let rows = inbox(&convos);
                    got.arrived |= self.arrived(&rows, &convos);
                    got.inbox = Some(rows);
                    got.agents = Some(agents(&convos));
                    self.lookup = match self.lookup {
                        Lookup::Asked | Lookup::Outdated => Lookup::Outdated,
                        Lookup::Stale | Lookup::Current => Lookup::Stale,
                    };
                    got.alerts = Some(alerts(&accounts));
                    if let Chat::Open(thread) = &self.chat {
                        got.chat_at = convos.iter().find(|c| c.id == *thread).map(|c| c.last_activity);
                    }
                    got.changed = true;
                }
                Update::Started(thread) => {
                    if let Chat::Starting { queued } = std::mem::replace(&mut self.chat, Chat::Open(thread.clone())) {
                        for text in queued {
                            self.bridge.send(Cmd::Send(thread.clone(), text, Vec::new()));
                        }
                    }
                    if matches!(self.following, Following::Chat) {
                        self.bridge.send(Cmd::Open(thread, true));
                    }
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
                    } else if matches!(&self.following, Following::Thread(t) if *t == thread) {
                        got.followed = Some((thread, said(&msgs)));
                        got.changed = true;
                    }
                }
                Update::Show => got.show = true,
                Update::Login(step) => got.login.push(step),
                Update::Draft { thread, result } => match result {
                    Ok(draft) => got.draft = Some((thread, draft)),
                    Err(e) => got.notes.push(plain(&e)),
                },
                Update::CatchUp(result) => got.notes.push(result.unwrap_or_else(|e| plain(&e))),
                Update::Error(e) => crate::problems::report(e),
                Update::VoiceAuth(auth) => got.voice_auth = Some(auth),
                Update::VoiceTool { id, answer } => got.voice_tools.push((id, answer)),
                Update::VoiceProgress(line) => got.notes.push(line),
                Update::Directory(dir) => {
                    // Something changed while it was built: build again next time.
                    self.lookup = if self.lookup == Lookup::Outdated { Lookup::Stale } else { Lookup::Current };
                    got.directory = Some(dir);
                    got.changed = true;
                }

                _ => {}
            }
        }
        got
    }
}

impl Feed {
    /// Whether a conversation came in, has news, or came back from Later since the last
    /// snapshot.
    fn arrived(&mut self, rows: &[Row], convos: &[Convo]) -> bool {
        let here: HashMap<ThreadId, u64> = convos
            .iter()
            .filter(|c| (waiting(c) || matches!(c.triage, Triage::Returned { .. })) && rows.iter().any(|r| r.thread == c.id))
            .map(|c| (c.id.clone(), c.feed_at()))
            .collect();
        let new = match &self.seen {
            Seen::Nothing => false,
            Seen::Waiting(before) => here.iter().any(|(id, at)| before.get(id).is_none_or(|b| at > b)),
        };
        self.seen = Seen::Waiting(here);
        new
    }
}

fn plain(raw: &str) -> String {
    crate::plain::plain(None, raw, crate::plain::Context::App)
}

/// Accounts that need you to sign in again.
fn alerts(accounts: &[AccountView]) -> Vec<Alert> {
    accounts
        .iter()
        .filter_map(|a| {
            let AccountState::NeedsSignIn(why) = &a.state else { return None };
            let spec = crate::connectors::by_account(&a.id);
            let name = if a.label.is_empty() { spec.map_or("An account", |s| s.name).to_owned() } else { a.label.clone() };
            Some(Alert {
                brand: crate::ui::icons::Brand::of(a.channel, a.id.as_str()),
                why: crate::plain::plain(spec.map(|s| s.name), why, crate::plain::Context::Account),
                name,
                spec,
            })
        })
        .collect()
}

/// Everyone you've talked to lately, for the `@` list.
fn first_ai(accounts: &[AccountView]) -> Option<AccountId> {
    accounts
        .iter()
        .find(|a| a.channel == Channel::Ai && crate::model::chat_name(&a.id).is_some())
        .map(|a| a.id.clone())
}

fn newest_first(convos: &[Convo], keep: impl Fn(&Convo) -> bool) -> Vec<&Convo> {
    let mut list: Vec<&Convo> = convos.iter().filter(|c| !c.away() && keep(c)).collect();
    list.sort_by_key(|c| std::cmp::Reverse(c.feed_at()));
    list.truncate(KEEP);
    list
}

/// Waiting on you: unread with the last word not yours.
fn waiting(c: &Convo) -> bool {
    c.unread > 0 && !c.preview_from_me
}

/// Conversations waiting on you, and the ones you acted on until you archive them, newest
/// first.
fn inbox(convos: &[Convo]) -> Vec<Row> {
    let now = shhh_core::now_unix();
    newest_first(convos, |c| {
        (waiting(c) || c.triage.stays()) && !c.muted && c.channel != Channel::Ai && c.agent.is_none()
    })
    .into_iter()
    .map(|c| {
        let text = if c.preview.trim().is_empty() { c.subject.as_str() } else { c.preview.as_str() };
        let body = if c.preview_who.is_empty() { text.to_owned() } else { format!("{}: {text}", c.preview_who) };
        Row {
            brand: c.brand(),
            title: c.title.clone(),
            body,
            time: since(c, now),
            at: c.feed_at(),
            thread: c.id.clone(),
            unread: c.unread > 0,
            triage: c.triage,
        }
    })
    .collect()
}

/// How long ago it last did something, or that it came back from Later.
fn since(c: &Convo, now: u64) -> String {
    let age = crate::ui::time::age(c.feed_at(), now);
    match c.triage {
        Triage::Returned { at } if at >= c.last_activity => format!("Later · {age}"),
        _ => age,
    }
}

fn stand(c: &Convo) -> Stand {
    Stand { thread: c.id.clone(), unread: c.unread > 0, triage: c.triage }
}

/// The most threads one project keeps.
const PROJECT_THREADS: usize = 40;

/// Coding agents' sessions (Claude Code, Codex) and Claude Projects, newest first. A project's
/// threads that ran on this Mac show inside the project, with its coordinator, instead of as
/// rows of their own.
fn agents(convos: &[Convo]) -> Vec<Agent> {
    let now = shhh_core::now_unix();
    // Each project's coordinator conversation and threads, in first-seen order.
    let mut projects: Vec<(&str, Option<&Convo>, Vec<&Convo>)> = Vec::new();
    let mut sessions: Vec<(u64, Agent)> = Vec::new();
    for c in convos.iter().filter(|c| !c.away()) {
        if let Some(key) = c.claude_project.as_deref() {
            let i = match projects.iter().position(|(k, ..)| *k == key) {
                Some(i) => i,
                None => {
                    projects.push((key, None, Vec::new()));
                    projects.len() - 1
                }
            };
            if c.agent.is_some() {
                projects[i].2.push(c);
            } else {
                projects[i].1 = Some(c);
            }
            continue;
        }
        let Some(activity) = c.agent else { continue };
        let task = c.subtitle.strip_suffix(activity.label()).map_or(c.subtitle.as_str(), |t| t.trim_end_matches(" · "));
        sessions.push((
            c.feed_at(),
            Agent {
                brand: c.brand(),
                name: c.title.clone(),
                task: task.to_owned(),
                status: status(activity).to_owned(),
                busy: activity == Activity::Working,
                at: c.feed_at(),
                stands: vec![stand(c)],
                kind: AgentKind::Session(c.id.clone()),
            },
        ));
    }
    for (key, coordinator, mut threads) in projects {
        threads.sort_by_key(|c| std::cmp::Reverse(c.last_activity));
        let stands: Vec<Stand> = coordinator.iter().chain(threads.iter()).map(|c| stand(c)).collect();
        threads.truncate(PROJECT_THREADS);
        let last = threads.iter().chain(coordinator.iter()).map(|c| c.feed_at()).max().unwrap_or(0);
        // The coordinator's conversation names the project; a thread's subtitle starts with it.
        let name = coordinator
            .map(|c| c.title.clone())
            .or_else(|| threads.iter().find_map(|c| c.subtitle.split(" · ").next().filter(|n| !n.is_empty()).map(str::to_owned)))
            .unwrap_or_else(|| "Claude project".to_owned());
        let project = Project {
            key: key.into(),
            coordinator: coordinator.map(|c| c.id.clone()),
            threads: threads
                .iter()
                .map(|c| ProjectThread {
                    title: c.title.clone(),
                    state: match c.agent {
                        Some(Activity::Waiting) => ThreadState::WaitingOnYou,
                        Some(Activity::Working) => ThreadState::Working,
                        _ => ThreadState::Idle,
                    },
                    age: crate::ui::time::age(c.last_activity, now),
                    brand: c.brand(),
                    thread: c.id.clone(),
                    unread: c.unread > 0,
                })
                .collect(),
        };
        let working = project.count(ThreadState::Working);
        let waiting = project.count(ThreadState::WaitingOnYou);
        let status = if waiting > 0 {
            "Waiting for you"
        } else if working > 0 {
            "Working"
        } else {
            "Idle"
        };
        sessions.push((
            last,
            Agent {
                brand: crate::ui::icons::Brand::of(Channel::Ai, "ai:claude-projects"),
                name,
                task: project_summary(&project),
                status: status.to_owned(),
                busy: working > 0,
                at: last,
                stands,
                kind: AgentKind::Project(Box::new(project)),
            },
        ));
    }
    sessions.sort_by_key(|(at, _)| std::cmp::Reverse(*at));
    sessions.truncate(KEEP);
    sessions.into_iter().map(|(_, a)| a).collect()
}

/// A project's line under its name: "Claude project · 2 waiting on you · 3 working".
pub(super) fn project_summary(p: &Project) -> String {
    let mut parts = vec!["Claude project".to_owned()];
    for (state, word) in [(ThreadState::WaitingOnYou, "waiting on you"), (ThreadState::Working, "working")] {
        let n = p.count(state);
        if n > 0 {
            parts.push(format!("{n} {word}"));
        }
    }
    if parts.len() == 1 {
        let n = p.threads.len();
        parts.push(if n == 1 { "1 thread".to_owned() } else { format!("{n} threads") });
    }
    parts.join(" · ")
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
