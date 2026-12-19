//! Everything `@` finds: people (with their email addresses, numbers and Discord usernames),
//! conversations, AI chats and providers, coding agents, and Discord servers with their text
//! and voice channels. Built in the backend from the store, searched in the notch.

use std::sync::{Arc, OnceLock};

use shhh_core::{AccountId, Channel, PlaceKind, ThreadId, ThreadKind};
use shhh_store::directory::{Contact, PlaceRow};
use shhh_sync::EngineHandle;

use crate::model::{AccountView, Convo, chat_name};
use crate::ui::icons::Brand;

/// The most rows one search shows.
pub const SHOWN: usize = 60;

/// Where picking an entry goes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Go {
    /// A conversation that exists.
    Thread(ThreadId),
    /// A new email to this address.
    Address { account: AccountId, address: Box<str> },
    /// A Discord server: opens into its channels.
    Server { account: AccountId, id: Box<str> },
    /// A server's text channel: messages go there.
    Text { account: AccountId, id: Box<str>, title: Box<str>, subtitle: Box<str> },
    /// A server's voice channel: joins it in Discord.
    Voice { server: Box<str>, id: Box<str> },
    /// A new chat with this AI account.
    Chat(AccountId),
    /// A coding agent, by its worker key: what you write becomes its task.
    Agent(&'static str),
}

/// One thing `@` can find.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub brand: Brand,
    pub name: Box<str>,
    /// Where or what it is: "Gmail · ana@example.com", "Discord · Rune · voice".
    pub sub: Box<str>,
    /// Lowercased name, sub and handle, for matching.
    key: Box<str>,
    /// The server a channel is in, so the top level can leave channels to the server.
    pub server: Option<Box<str>>,
    pub go: Go,
}

impl Entry {
    fn new(brand: Brand, name: &str, sub: String, extra: &str, server: Option<Box<str>>, go: Go) -> Entry {
        let key = format!("{name}\n{sub}\n{extra}").to_lowercase().into_boxed_str();
        Entry { brand, name: name.into(), sub: sub.into_boxed_str(), key, server, go }
    }

    /// How well `q` (lowercase) matches: 0 best; `None` when it doesn't. The name matches
    /// anywhere; where it is and its handle match at the start of a word.
    fn rank(&self, q: &str) -> Option<u8> {
        let (name, rest) = self.key.split_once('\n').unwrap_or((&self.key, ""));
        let words = |s: &str| s.split([' ', '\n', '-', '_', '.', '@', '#', '·']).any(|w| w.starts_with(q));
        if name.trim_start_matches(['#', '@']).starts_with(q) {
            Some(0)
        } else if words(name) {
            Some(1)
        } else if name.contains(q) {
            Some(2)
        } else if words(rest) {
            Some(3)
        } else {
            None
        }
    }
}

/// Everything `@` searches, frozen.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Directory {
    entries: Box<[Entry]>,
}

impl Directory {
    /// The top level: everything but server channels when `q` is empty, everything that
    /// matches otherwise, best first, at most [`SHOWN`].
    pub fn search(&self, q: &str) -> Vec<&Entry> {
        let q = q.to_lowercase();
        if q.is_empty() {
            return self.entries.iter().filter(|e| e.server.is_none()).take(SHOWN).collect();
        }
        let mut hits: Vec<(u8, usize, &Entry)> =
            self.entries.iter().enumerate().filter_map(|(i, e)| e.rank(&q).map(|r| (r, i, e))).collect();
        hits.sort_unstable_by_key(|(r, i, _)| (*r, *i));
        hits.into_iter().take(SHOWN).map(|(.., e)| e).collect()
    }

    /// A server's channels that match `q`, text first, in the server's order.
    pub fn channels(&self, server: &str, q: &str) -> Vec<&Entry> {
        let q = q.to_lowercase();
        self.entries
            .iter()
            .filter(|e| e.server.as_deref() == Some(server) && (q.is_empty() || e.rank(&q).is_some()))
            .collect()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

/// The coding agents on this Mac, looked up once.
fn agents() -> &'static [(&'static str, &'static str)] {
    static HERE: OnceLock<Vec<(&'static str, &'static str)>> = OnceLock::new();
    HERE.get_or_init(crate::harness::agents_here)
}

/// Builds the directory from the store. Runs on the backend.
pub async fn from_engine(engine: &EngineHandle) -> Arc<Directory> {
    let accounts: Vec<AccountView> = engine.accounts().await.unwrap_or_default().into_iter().map(AccountView::from).collect();
    let convos: Vec<Convo> = engine
        .query(|s| s.inbox(&shhh_store::InboxQuery { archived: None, limit: 1000, ..Default::default() }))
        .await
        .unwrap_or_default()
        .into_iter()
        .map(Convo::from)
        .collect();
    let found = engine.query(|s| s.directory()).await.unwrap_or_default();
    let agents = tokio::task::spawn_blocking(agents).await.unwrap_or_default();
    Arc::new(build(&accounts, &convos, &found.places, &found.contacts, agents))
}

/// Sends `text` where `go` points when that isn't a conversation yet: a server channel, or a
/// new email.
pub async fn send(engine: &EngineHandle, go: Go, text: &str) -> Result<(), String> {
    let thread = match go {
        Go::Thread(t) => t,
        Go::Text { account, id, title, subtitle } => engine.open_channel(&account, &id, &title, &subtitle).await.map_err(|e| e.to_string())?,
        Go::Address { account, address } => engine.start_conversation(&account, &[address.into()]).await.map_err(|e| e.to_string())?,
        Go::Server { .. } | Go::Voice { .. } | Go::Chat(_) | Go::Agent(_) => return Err("that isn't somewhere to write".into()),
    };
    engine.send(&thread, text, None).await.map(drop).map_err(|e| e.to_string())
}

/// Opens a voice channel in the Discord app, where joining it is one click.
pub fn join_voice(server: &str, channel: &str) {
    let link = format!("discord://-/channels/{server}/{channel}");
    #[cfg(target_os = "macos")]
    let opener = "open";
    #[cfg(not(target_os = "macos"))]
    let opener = "xdg-open";
    // Waited on off the UI thread, so it doesn't linger as a zombie.
    let opened = std::process::Command::new(opener).arg(&link).spawn().map(|mut child| {
        std::thread::spawn(move || child.wait());
    });
    if let Err(e) = opened {
        tracing::warn!(error = %e, "couldn't open Discord");
    }
}

fn build(accounts: &[AccountView], convos: &[Convo], places: &[PlaceRow], contacts: &[Contact], agents: &[(&'static str, &'static str)]) -> Directory {
    let mut out: Vec<Entry> = Vec::new();
    // Names already listed, per service.
    let mut named: rustc_hash::FxHashSet<(Brand, String)> = rustc_hash::FxHashSet::default();
    // Where each conversation's entry is.
    let mut threads: rustc_hash::FxHashMap<&ThreadId, usize> = rustc_hash::FxHashMap::default();
    // Conversations, newest first: people you talk with one to one, groups, AI chats.
    // Server channels are listed with their server below.
    let mut list: Vec<&Convo> = convos.iter().filter(|c| c.agent.is_none() && c.kind != ThreadKind::Channel).collect();
    list.sort_by_key(|c| (c.archived(), std::cmp::Reverse(c.last_activity)));
    for c in list {
        let brand = c.brand();
        let what = match c.kind {
            ThreadKind::AiChat => "chat".to_owned(),
            _ if c.subtitle.is_empty() => String::new(),
            _ => c.subtitle.clone(),
        };
        let sub = if what.is_empty() { brand.name().to_owned() } else { format!("{} · {what}", brand.name()) };
        threads.insert(&c.id, out.len());
        named.insert((brand, c.title.to_lowercase()));
        out.push(Entry::new(brand, &c.title, sub, "", None, Go::Thread(c.id.clone())));
    }
    // People: their own conversation when there is one, else a new email, else where you
    // share one.
    for p in contacts {
        let brand = Brand::of(p.channel, p.account.as_str());
        let handle = p.handle.as_deref().unwrap_or_default();
        let name = if p.name.is_empty() { handle } else { &p.name };
        let (sub, go) = if p.direct {
            (join(brand.name(), handle), Go::Thread(p.thread.clone()))
        } else if p.channel == Channel::Email && handle.contains('@') {
            (join(brand.name(), handle), Go::Address { account: p.account.clone(), address: handle.into() })
        } else {
            (format!("{} · in {}", brand.name(), p.thread_title), Go::Thread(p.thread.clone()))
        };
        // A one-to-one conversation already listed under their name: add the handle to it.
        if p.direct && let Some(&i) = threads.get(&p.thread) {
            let e = &mut out[i];
            if !handle.is_empty() && !e.key.contains(&handle.to_lowercase()) {
                e.key = format!("{}\n{}", e.key, handle.to_lowercase()).into_boxed_str();
                e.sub = join(brand.name(), handle).into_boxed_str();
            }
            continue;
        }
        // Already listed by name (a conversation titled after them, or them on another
        // thread): one row is enough.
        if !p.direct && named.contains(&(brand, name.to_lowercase())) {
            continue;
        }
        named.insert((brand, name.to_lowercase()));
        out.push(Entry::new(brand, name, sub, handle, None, go));
    }
    // AI: a new chat on each AI account, and the coding agents here.
    for a in accounts.iter().filter(|a| a.channel == Channel::Ai) {
        let Some(name) = chat_name(&a.id) else { continue };
        out.push(Entry::new(Brand::of(Channel::Ai, a.id.as_str()), name, "New chat".into(), "ai", None, Go::Chat(a.id.clone())));
    }
    for (key, name) in agents {
        let brand = Brand::of(Channel::Ai, if *key == "agy" { "antigravity" } else { key });
        out.push(Entry::new(brand, name, "Coding agent · give it a task".into(), "agent ai", None, Go::Agent(key)));
    }
    let channel_threads: rustc_hash::FxHashSet<&ThreadId> =
        convos.iter().filter(|c| c.kind == ThreadKind::Channel).map(|c| &c.id).collect();
    // Discord servers, then their channels (searched, and listed inside the server).
    let server_name = |account: &AccountId, id: &str| {
        places.iter().find(|p| p.account == *account && p.parent.is_none() && &*p.remote_id == id).map_or("", |p| &*p.name)
    };
    for p in places {
        let brand = Brand::of(Channel::Discord, "");
        match (&p.parent, p.kind) {
            (None, _) => out.push(Entry::new(
                brand,
                &p.name,
                "Discord server".into(),
                "",
                None,
                Go::Server { account: p.account.clone(), id: p.remote_id.clone() },
            )),
            (Some(server), PlaceKind::Voice) => {
                let sname = server_name(&p.account, server);
                out.push(Entry::new(
                    brand,
                    &p.name,
                    format!("{sname} · voice channel"),
                    "",
                    Some(server.clone()),
                    Go::Voice { server: server.clone(), id: p.remote_id.clone() },
                ));
            }
            (Some(server), _) => {
                let sname = server_name(&p.account, server);
                let title = format!("#{}", p.name);
                let subtitle = format!("{sname} · #{}", p.name);
                let made = ThreadId::scoped(&p.account, &p.remote_id);
                let go = if channel_threads.contains(&made) {
                    Go::Thread(made)
                } else {
                    Go::Text { account: p.account.clone(), id: p.remote_id.clone(), title: title.clone().into(), subtitle: subtitle.into() }
                };
                out.push(Entry::new(brand, &title, format!("{sname} · text channel"), "", Some(server.clone()), go));
            }
        }
    }
    Directory { entries: out.into_boxed_slice() }
}

fn join(a: &str, b: &str) -> String {
    if b.is_empty() { a.to_owned() } else { format!("{a} · {b}") }
}

impl Directory {
    /// The demo's: a few people, a server with channels, AI.
    pub fn sample() -> Directory {
        let t = |id: &str| Go::Thread(ThreadId(format!("demo/{id}")));
        let messages = Brand::of(Channel::GoogleMessages, "");
        let discord = Brand::of(Channel::Discord, "");
        let gmail = Brand::of(Channel::Email, "");
        let account = AccountId("discord:demo".into());
        let server: Box<str> = "rune".into();
        let text = |id: &str, name: &str| {
            let go = Go::Text {
                account: account.clone(),
                id: id.into(),
                title: format!("#{name}").into(),
                subtitle: format!("Rune · #{name}").into(),
            };
            Entry::new(discord, &format!("#{name}"), "Rune · text channel".into(), "", Some(server.clone()), go)
        };
        let voice = |id: &str, name: &str| {
            let go = Go::Voice { server: server.clone(), id: id.into() };
            Entry::new(discord, name, "Rune · voice channel".into(), "", Some(server.clone()), go)
        };
        let entries = vec![
            Entry::new(messages, "Priya", "Google Messages · +1 555 0100".into(), "", None, t("priya")),
            Entry::new(messages, "Jordan Ellis", "Google Messages · +1 555 0101".into(), "", None, t("jordan")),
            Entry::new(discord, "Mika", "Discord · @mika".into(), "", None, t("mika")),
            Entry::new(gmail, "Ana Ruiz", "Gmail · ana@example.com".into(), "", None, Go::Address {
                account: AccountId("email:demo".into()),
                address: "ana@example.com".into(),
            }),
            Entry::new(discord, "Rune", "Discord server".into(), "", None, Go::Server { account: account.clone(), id: server.clone() }),
            Entry::new(Brand::Claude, "Claude", "New chat".into(), "ai", None, Go::Chat(AccountId("ai:claude".into()))),
            Entry::new(Brand::Claude, "Claude Code", "Coding agent · give it a task".into(), "agent ai", None, Go::Agent("claude-code")),
            Entry::new(Brand::OpenAi, "Codex", "Coding agent · give it a task".into(), "agent ai", None, Go::Agent("codex")),
            text("1", "general"),
            text("2", "help"),
            text("3", "design-crit"),
            voice("4", "Lounge"),
            voice("5", "Pairing"),
        ];
        Directory { entries: entries.into_boxed_slice() }
    }
}
