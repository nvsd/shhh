//! The island on your accounts: takes in the backend's snapshots ([`super::gather`] turns them
//! into items) and the conversation with Shhh, and sends what you write.

use std::collections::HashMap;

use rune::Waker;
use shhh_core::model::AccountState;
use shhh_core::{AccountId, Channel, LoginStep, ThreadId};
use shhh_store::Triage;

use super::gather;
use super::item::{Item, ItemId};
use super::said::Said;
use super::{CHAT_CAP, To};
use crate::directory::Go;
use crate::live::{Bridge, Cmd, Reads, Update};
use crate::model::{AccountView, Convo, Msg};

/// Which waiting conversations the feed has shown, so a newer message can drop the island (a
/// conversation you just acted on is no arrival).
enum Seen {
    /// No snapshot yet: the first one fills the feed without any arrivals.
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
    /// The chat exists; its messages are Shhh's own item.
    Open(ThreadId),
}

/// The conversation the backend follows (it follows one at a time).
enum Following {
    /// The Shhh chat, once there is one.
    Chat,
    /// The conversation on screen.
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
    /// When it last moved, at the last snapshot.
    chat_at: Option<u64>,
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
    /// Lines from Shhh itself (errors) for its own conversation.
    pub notes: Vec<String>,
    /// Something new came in.
    pub arrived: bool,
    /// Undo took a reply back, or it had already gone out (`false`).
    pub recalled: Option<bool>,
    /// The sign-in's next steps.
    pub login: Vec<LoginStep>,
    /// An AI draft for a reply to this conversation.
    pub draft: Option<(ThreadId, String)>,
    pub items: Option<Vec<Item>>,
    /// What was written and not sent, by conversation.
    pub drafts: Option<HashMap<ThreadId, String>>,
    /// A fresh `@` directory.
    pub directory: Option<std::sync::Arc<crate::directory::Directory>>,
    pub chat: Option<Vec<Said>>,
    /// When Shhh's conversation last moved, from the store.
    pub chat_at: Option<u64>,
    /// Messages of the conversation on screen.
    pub followed: Option<(ThreadId, Vec<Msg>)>,
    /// What looks related to a conversation on screen.
    pub related: Option<(ThreadId, Vec<super::page::Related>)>,
    /// What a voice conversation needs to connect.
    pub voice_auth: Option<Result<crate::talk::VoiceAuth, String>>,
    /// Answers to the voice conversation's tool calls, by call id.
    pub voice_tools: Vec<(String, serde_json::Value)>,
}

impl Feed {
    pub fn start() -> Feed {
        let ask = crate::choices::load().ask.map(|id| AccountId(id.into()));
        Feed { bridge: Bridge::start(), following: Following::Chat, ai: None, answerers: Vec::new(), ask, chat: Chat::Fresh, chat_at: None, seen: Seen::Nothing, lookup: Lookup::Stale, troubled: Vec::new() }
    }

    /// Load the conversation on screen, and follow its changes.
    pub fn follow(&mut self, thread: ThreadId, reads: Reads) {
        self.bridge.send(Cmd::Open(thread.clone(), reads));
        self.following = Following::Thread(thread);
    }

    /// No conversation is on screen: follow the Shhh chat again.
    pub fn unfollow(&mut self) {
        self.following = Following::Chat;
        self.bridge.send(match &self.chat {
            Chat::Open(thread) => Cmd::Open(thread.clone(), Reads::Now),
            Chat::Fresh | Chat::Starting { .. } => Cmd::Close,
        });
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

    /// Sends `text`. Returns a line for Shhh's conversation when it couldn't go anywhere. A reply
    /// waits a few seconds first, so undo can take it back.
    pub fn send(&mut self, to: &To, text: String) -> Option<&'static str> {
        match to {
            To::Person { thread, .. } => {
                self.bridge.send(Cmd::SendHeld(thread.clone(), text));
                self.bridge.send(Cmd::Read(thread.clone()));
                None
            }
            // Answers to a job go to whoever asked ([`crate::harness::asks`]).
            To::Job { .. } => None,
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
                    let items = gather::items(&accounts, &convos);
                    got.arrived |= self.arrived(&items, &convos);
                    got.items = Some(items);
                    got.drafts = Some(convos.iter().filter_map(|c| Some((c.id.clone(), c.draft.clone()?))).collect());
                    self.lookup = match self.lookup {
                        Lookup::Asked | Lookup::Outdated => Lookup::Outdated,
                        Lookup::Stale | Lookup::Current => Lookup::Stale,
                    };
                    if let Chat::Open(thread) = &self.chat {
                        let at = convos.iter().find(|c| c.id == *thread).map(|c| c.last_activity);
                        // Shhh answered while something else is on screen.
                        if at > self.chat_at && matches!(self.following, Following::Thread(_)) {
                            self.bridge.send(Cmd::Peek(thread.clone()));
                        }
                        self.chat_at = at;
                        got.chat_at = at;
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
                        self.bridge.send(Cmd::Open(thread, Reads::Now));
                    }
                }
                Update::Moved { from, to } => {
                    if matches!(&self.chat, Chat::Open(t) if *t == from) {
                        self.chat = Chat::Open(to);
                    }
                }
                Update::Messages { thread, msgs } => {
                    if matches!(&self.chat, Chat::Open(t) if *t == thread) {
                        got.chat = Some(said(&msgs, false));
                        got.changed = true;
                    } else if matches!(&self.following, Following::Thread(t) if *t == thread) {
                        got.followed = Some((thread, msgs));
                        got.changed = true;
                    }
                }
                Update::Related { thread, related } => {
                    got.related = Some((thread, related.into_iter().map(super::page::Related::from).collect()));
                    got.changed = true;
                }
                Update::Recalled(taken) => got.recalled = Some(taken),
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
    /// snapshot. A coding agent counts once it needs the person.
    fn arrived(&mut self, items: &[Item], convos: &[Convo]) -> bool {
        let here: HashMap<ThreadId, u64> = convos
            .iter()
            .filter(|c| gather::waiting(c) || matches!(c.triage, Triage::Returned { .. }))
            .filter(|c| items.iter().any(|it| (it.needs || c.agent.is_none()) && matches!(&it.id, ItemId::Thread(t) if *t == c.id)))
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

/// The first AI account that can answer.
fn first_ai(accounts: &[AccountView]) -> Option<AccountId> {
    accounts
        .iter()
        .find(|a| a.channel == Channel::Ai && crate::model::chat_name(&a.id).is_some())
        .map(|a| a.id.clone())
}

/// A conversation's newest messages, as the notch draws them. `group`: they name their sender.
pub(super) fn said(msgs: &[Msg], group: bool) -> Vec<Said> {
    let mut lines: Vec<Said> = msgs.iter().rev().filter_map(|m| Said::read(m, group)).take(CHAT_CAP).collect();
    lines.reverse();
    lines
}
