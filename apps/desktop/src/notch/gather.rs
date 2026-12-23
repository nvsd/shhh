//! Turns a snapshot of accounts and conversations into the feed's items: what needs the person,
//! and what came in lately. Coding agents' sessions that ran for a Claude Project show inside
//! it, except the ones that need the person, which have rows of their own.

use shhh_core::Channel;
use shhh_core::model::AccountState;
use shhh_store::Triage;

use super::item::{Coordinator, Item, ItemId, Kind, Project, ProjectThread, Stand, ThreadState};
use crate::model::{Activity, AccountView, Convo};
use crate::ui::icons::Brand;

/// How many items that don't need the person are listed.
const LATELY: usize = 50;
/// How long something nobody has to answer stays listed.
const LATELY_FOR: u64 = 24 * 3_600;
/// How long an unread message nothing was got ready for counts as needing the person.
const FRESH_FOR: u64 = 3 * 24 * 3_600;
/// The most threads one project keeps.
const PROJECT_THREADS: usize = 40;

/// Every item, those that need the person first, each part newest first.
pub fn items(accounts: &[AccountView], convos: &[Convo]) -> Vec<Item> {
    let now = shhh_core::now_unix();
    let here = || convos.iter().filter(|c| !c.away());
    let mut all: Vec<Item> = here()
        .filter(|c| c.channel != Channel::Ai && c.agent.is_none() && !c.muted)
        .filter(|c| waiting(c) || c.failed || c.triage.stays() || now.saturating_sub(c.feed_at()) < LATELY_FOR)
        .map(|c| conversation(c, now))
        .collect();
    let connected = accounts.iter().any(|a| crate::connectors::by_account(&a.id).is_some_and(|s| s.id == "claude-projects"));
    projects(here().collect(), connected, now, &mut all);
    all.extend(here().filter(|c| c.claude_project.is_none()).filter_map(|c| session(c, None, now)));
    all.sort_by_key(|it| std::cmp::Reverse((it.needs, it.at)));
    let needing = all.iter().take_while(|it| it.needs).count();
    all.truncate(needing + LATELY);
    all.extend(alerts(accounts));
    all
}

/// Unread, with the last word not the person's.
pub fn waiting(c: &Convo) -> bool {
    c.unread > 0 && !c.preview_from_me
}

/// Whether a conversation waits on the person. What an AI made of its newest message decides;
/// without that, a fresh unread message does. Mail doesn't, since most of it asks nothing.
fn needs(c: &Convo, now: u64) -> bool {
    if c.failed {
        return true;
    }
    match &c.prepared {
        Some(p) => p.needs,
        None => waiting(c) && !c.is_email() && now.saturating_sub(c.feed_at()) < FRESH_FOR,
    }
}

fn agent_needs(c: &Convo) -> bool {
    c.failed || (c.agent == Some(Activity::Waiting) && c.prepared.as_ref().map_or(c.unread > 0, |p| p.needs))
}

fn stand(c: &Convo) -> Stand {
    Stand { thread: c.id.clone(), triage: c.triage }
}

/// What it says in a line: the question it asks, when that's known.
fn line(c: &Convo) -> String {
    if let Some(p) = c.prepared.as_ref().filter(|p| p.needs && !p.ask.trim().is_empty()) {
        return p.ask.to_string();
    }
    let text = if c.preview.trim().is_empty() { c.subject.as_str() } else { c.preview.as_str() };
    match (c.preview_from_me, c.preview_who.as_str()) {
        (true, _) => format!("You: {text}"),
        (false, "") => text.to_owned(),
        (false, who) => format!("{who}: {text}"),
    }
}

/// How long ago it last did something, or that it came back from Later.
fn since(c: &Convo, now: u64) -> String {
    let age = crate::ui::time::age(c.feed_at(), now);
    match c.triage {
        Triage::Returned { at } if at >= c.last_activity => format!("Later · {age}"),
        _ => age,
    }
}

fn conversation(c: &Convo, now: u64) -> Item {
    let brand = c.brand();
    let source = match (&c.subject, c.is_group(), c.subtitle.is_empty()) {
        (subject, ..) if !subject.is_empty() => subject.clone(),
        (_, true, false) => format!("{} · {}", brand.name(), c.subtitle),
        _ => brand.name().to_owned(),
    };
    Item {
        id: ItemId::Thread(c.id.clone()),
        brand,
        who: c.title.clone(),
        source,
        line: line(c),
        time: since(c, now),
        at: c.feed_at(),
        needs: needs(c, now),
        busy: false,
        prepared: c.prepared.clone(),
        stands: vec![stand(c)],
        thread: Some(c.id.clone()),
        kind: Kind::Conversation { mail: c.is_email(), failed: c.failed, private: c.private },
    }
}

/// A coding agent's session. `project`: the Claude Project it runs for, as (key, name).
fn session(c: &Convo, project: Option<(&str, &str)>, now: u64) -> Option<Item> {
    let activity = c.agent?;
    let task = c.subtitle.strip_suffix(activity.label()).map_or(c.subtitle.as_str(), |t| t.trim_end_matches(" · "));
    Some(Item {
        id: ItemId::Thread(c.id.clone()),
        brand: c.brand(),
        who: c.title.clone(),
        source: project.map_or_else(|| task.to_owned(), |(_, name)| format!("{name} project")),
        line: line(c),
        time: since(c, now),
        at: c.feed_at(),
        needs: agent_needs(c),
        busy: activity == Activity::Working,
        prepared: c.prepared.clone(),
        stands: vec![stand(c)],
        thread: Some(c.id.clone()),
        kind: Kind::Session { failed: c.failed, private: c.private, project: project.map(|(key, _)| key.into()) },
    })
}

/// Claude Projects: one item each, and one for each of their threads that needs the person.
/// `connected`: whether the account their own chats come from is.
fn projects(convos: Vec<&Convo>, connected: bool, now: u64, all: &mut Vec<Item>) {
    // Each project's coordinator conversation and threads, in first-seen order.
    let mut found: Vec<(&str, Option<&Convo>, Vec<&Convo>)> = Vec::new();
    for c in convos {
        let Some(key) = c.claude_project.as_deref() else { continue };
        let i = found.iter().position(|(k, ..)| *k == key).unwrap_or_else(|| {
            found.push((key, None, Vec::new()));
            found.len() - 1
        });
        if c.agent.is_some() {
            found[i].2.push(c);
        } else {
            found[i].1 = Some(c);
        }
    }
    for (key, coordinator, mut threads) in found {
        threads.sort_by_key(|c| std::cmp::Reverse(c.last_activity));
        let mut stands: Vec<Stand> = coordinator.iter().chain(threads.iter()).map(|c| stand(c)).collect();
        // The coordinator's conversation names the project; a thread's subtitle starts with it.
        let name = coordinator
            .map(|c| c.title.clone())
            .or_else(|| threads.iter().find_map(|c| c.subtitle.split(" · ").next().filter(|n| !n.is_empty()).map(str::to_owned)))
            .unwrap_or_else(|| "Claude project".to_owned());
        for c in threads.iter().filter(|c| agent_needs(c)) {
            all.extend(session(c, Some((key, &name)), now));
            // A row of its own is archived on its own.
            stands.retain(|s| s.thread != c.id);
        }
        threads.truncate(PROJECT_THREADS);
        let newest = threads.iter().chain(coordinator.iter()).max_by_key(|c| c.feed_at());
        let at = newest.map_or(0, |c| c.feed_at());
        let project = Project {
            coordinator: match (coordinator, connected) {
                (Some(_), _) => Coordinator::Here,
                (None, false) => Coordinator::SignIn,
                (None, true) => Coordinator::Unknown,
            },
            threads: threads.iter().map(|c| project_thread(c, now)).collect(),
        };
        all.push(Item {
            id: ItemId::Project(key.into()),
            brand: Brand::of(Channel::Ai, "ai:claude-projects"),
            who: name,
            source: "Claude project".into(),
            line: summary(&project),
            time: crate::ui::time::age(at, now),
            at,
            needs: coordinator.is_some_and(|c| c.failed),
            busy: project.count(ThreadState::Working) > 0,
            prepared: None,
            stands,
            thread: coordinator.map(|c| c.id.clone()),
            kind: Kind::Project(Box::new(project)),
        });
    }
}

fn project_thread(c: &Convo, now: u64) -> ProjectThread {
    ProjectThread {
        title: c.title.clone(),
        state: match c.agent {
            _ if agent_needs(c) => ThreadState::WaitingOnYou,
            Some(Activity::Working) => ThreadState::Working,
            Some(Activity::Resolved) => ThreadState::Resolved,
            _ => ThreadState::Idle,
        },
        age: crate::ui::time::age(c.last_activity, now),
        brand: c.brand(),
        thread: c.id.clone(),
        line: line(c),
        progress: shhh_ai::activity::progress_in(&c.subtitle),
    }
}

/// A project in a line: "2 waiting on you, 3 working", or what its newest thread last said.
pub fn summary(p: &Project) -> String {
    let mut parts = Vec::new();
    for (state, word) in [(ThreadState::WaitingOnYou, "waiting on you"), (ThreadState::Working, "working")] {
        let n = p.count(state);
        if n > 0 {
            parts.push(format!("{n} {word}"));
        }
    }
    if parts.is_empty() {
        parts.push(p.threads.first().map_or_else(|| "No threads on this Mac".to_owned(), |t| format!("{}: {}", t.title, t.line)));
    }
    parts.join(", ")
}

/// Accounts that need you to sign in again.
fn alerts(accounts: &[AccountView]) -> impl Iterator<Item = Item> {
    accounts.iter().filter_map(|a| {
        let AccountState::NeedsSignIn(why) = &a.state else { return None };
        let spec = crate::connectors::by_account(&a.id);
        let name = if a.label.is_empty() { spec.map_or("An account", |s| s.name).to_owned() } else { a.label.clone() };
        let why = crate::plain::plain(spec.map(|s| s.name), why, crate::plain::Context::Account);
        Some(alert(Brand::of(a.channel, a.id.as_str()), name, why, spec))
    })
}

pub fn alert(brand: Brand, name: String, why: String, spec: Option<&'static crate::connectors::ConnectorSpec>) -> Item {
    Item {
        id: ItemId::Alert(name.as_str().into()),
        brand,
        who: name,
        source: "Signed out".into(),
        line: why.clone(),
        time: String::new(),
        at: 0,
        needs: true,
        busy: false,
        prepared: None,
        stands: Vec::new(),
        thread: None,
        kind: Kind::Alert { why, spec },
    }
}

/// A question from one of Shhh's own jobs.
pub fn ask(ask: crate::harness::asks::Ask) -> Item {
    let source = ask.page.as_ref().map_or_else(String::new, |p| p.address.to_string());
    Item {
        id: ItemId::Ask(ask.id),
        brand: Brand::Other,
        who: "Shhh".into(),
        source,
        line: ask.question.to_string(),
        time: crate::ui::time::age(ask.at, shhh_core::now_unix()),
        at: ask.at,
        needs: true,
        busy: false,
        prepared: None,
        stands: Vec::new(),
        thread: None,
        kind: Kind::Ask(Box::new(ask)),
    }
}
