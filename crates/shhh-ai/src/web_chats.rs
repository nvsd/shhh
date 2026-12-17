//! Your existing ChatGPT chats, read the way chatgpt.com's own page reads them.
//!
//! Signing in picks up the chatgpt.com session from the person's own browser (opening
//! chatgpt.com there when they aren't signed in yet); the session cookie is kept in the keychain
//! with the account. Where browsers can't be read, Shhh's web window (`shhh-web`) is the
//! fallback, and its own storage holds the session. The connector keeps a hidden
//! web window on chatgpt.com and, every minute, runs a small script there that asks the site's
//! own endpoints (`/api/auth/session`, `/backend-api/conversations`, `/backend-api/conversation/<id>`)
//! for what changed. Running inside the site's own page means the same cookies, the same
//! browser and no separate client for the site to tell apart. Read-only: replying from Shhh
//! isn't offered, because sending through the website is what gets accounts flagged.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use serde_json::{Value, json};
use shhh_core::connector::{Backfill, Connector, ConnectorError, EventSink, Outgoing, SendReceipt};
use shhh_core::event::{Event, MessageUpsert, ThreadUpsert};
use shhh_core::login::{Login, LoginInput, LoginStep, NewAccount};
use shhh_core::model::{AccountState, MessageStatus, Part, Participant, ThreadKind};
use shhh_core::{Channel, now_unix};
use shhh_sync::web_window::WebWindow;
use tokio::sync::Mutex;

use crate::agents::iso_time;

pub const CHATGPT_KEY: &str = "chatgpt-web";
const HOME: &str = "https://chatgpt.com/";
const POLL: Duration = Duration::from_secs(60);
/// Chats fetched in full on the first look; the rest arrive as they change.
const FIRST_CHATS: usize = 40;

/// Lists recent chats and reads those whose `update_time` differs from `known` (id to time).
/// Only the visible conversation path is kept: the user's turns and the assistant's final text.
const SYNC_JS: &str = r#"(async (known, first) => {
  const s = await fetch("/api/auth/session", { credentials: "include" }).then(r => r.json()).catch(() => ({}));
  if (!s || !s.accessToken) return { result: JSON.stringify({ signed_out: true }) };
  const h = { Authorization: "Bearer " + s.accessToken };
  const list = await fetch("/backend-api/conversations?offset=0&limit=" + (first ? 60 : 28) + "&order=updated", { headers: h }).then(r => r.json());
  const items = (list.items || []).map(c => ({ id: c.id, title: c.title || "", updated: c.update_time }));
  const changed = items.filter(c => known[c.id] !== c.updated).slice(0, first ? FIRST : 20);
  const chats = {};
  for (const c of changed) {
    const d = await fetch("/backend-api/conversation/" + c.id, { headers: h }).then(r => r.json()).catch(() => null);
    if (!d || !d.mapping) continue;
    const path = [];
    for (let id = d.current_node; id && d.mapping[id]; id = d.mapping[id].parent) path.push(d.mapping[id]);
    path.reverse();
    chats[c.id] = path.map(n => n.message).filter(m => m && m.author && (m.author.role === "user" || m.author.role === "assistant")
        && m.content && m.content.content_type === "text" && !m.metadata?.is_visually_hidden_from_conversation
        && m.channel !== "commentary" && m.channel !== "analysis")
      .map(m => ({ id: m.id, me: m.author.role === "user", text: (m.content.parts || []).filter(p => typeof p === "string").join("\n").trim(), t: m.create_time || 0 }))
      .filter(m => m.text);
    await new Promise(r => setTimeout(r, 250));
  }
  return { result: JSON.stringify({ items, chats }) };
})(KNOWN, FIRST_RUN)"#;

pub struct ChatGptLogin {
    started: bool,
}

impl ChatGptLogin {
    pub fn new() -> Self {
        ChatGptLogin { started: false }
    }
}

impl Default for ChatGptLogin {
    fn default() -> Self {
        Self::new()
    }
}

/// The session cookie chatgpt.com sets; large sessions are split into `.0`, `.1`, ….
const SESSION_COOKIE: &str = "__Secure-next-auth.session-token";

/// The session cookies kept in an account's secret (`{"web": …, "cookies": {…}}`).
pub fn session_cookies(secret: &Value) -> Vec<(String, String, String)> {
    secret["cookies"]
        .as_object()
        .into_iter()
        .flatten()
        .filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_owned(), ".chatgpt.com".to_owned())))
        .collect()
}

#[async_trait]
impl Login for ChatGptLogin {
    async fn next(&mut self, input: Option<LoginInput>) -> LoginStep {
        match input {
            Some(LoginInput::Cancel) => LoginStep::Failed { reason: "Cancelled".into() },
            Some(LoginInput::Cookies(found)) => {
                let session: serde_json::Map<String, Value> = found
                    .iter()
                    .filter(|(k, _)| k.starts_with(SESSION_COOKIE))
                    .map(|(k, v)| (k.clone(), Value::String(v.clone())))
                    .collect();
                // From the web window: the page itself answered (email, name) and keeps the session.
                let email = found.get("email").cloned().unwrap_or_default();
                let name = found.get("name").cloned().unwrap_or_default();
                if session.is_empty() && email.is_empty() && name.is_empty() {
                    return LoginStep::Failed { reason: "ChatGPT didn't hand over a session. Sign in at chatgpt.com, then try again.".into() };
                }
                let handle = if !email.is_empty() { email } else if !name.is_empty() { name } else { "chatgpt.com".into() };
                LoginStep::Done(NewAccount {
                    channel: Channel::Ai,
                    who: CHATGPT_KEY.into(),
                    label: "ChatGPT".into(),
                    handle,
                    secret: serde_json::to_vec(&json!({ "web": CHATGPT_KEY, "cookies": session })).unwrap_or_default(),
                })
            }
            _ if !self.started => {
                self.started = true;
                // Cookies only: the app takes them from the person's own browser.
                LoginStep::WebSignIn {
                    url: HOME.into(),
                    cookies: vec![shhh_core::login::CookieWanted {
                        name: format!("{SESSION_COOKIE}*"),
                        domain: ".chatgpt.com".into(),
                        required: true,
                    }],
                    extract_js: None,
                    local_storage: Vec::new(),
                    visible: true,
                }
            }
            _ => LoginStep::Failed { reason: "Waiting for the sign-in window".into() },
        }
    }
}

#[derive(Default)]
struct State {
    /// Conversation id to the `update_time` last read.
    known: HashMap<String, String>,
    /// Messages per conversation, for "load older".
    messages: HashMap<String, Vec<MessageUpsert>>,
}

pub struct ChatGptConnector {
    sink: EventSink,
    web: Mutex<Option<WebWindow>>,
    state: Mutex<State>,
    /// The session picked up from the person's browser, set in the hidden window.
    session: Vec<(String, String, String)>,
}

impl ChatGptConnector {
    pub fn new(sink: EventSink) -> Self {
        ChatGptConnector { sink, web: Mutex::new(None), state: Mutex::default(), session: Vec::new() }
    }

    pub fn with_session(mut self, session: Vec<(String, String, String)>) -> Self {
        self.session = session;
        self
    }

    async fn sync(&self, first: bool) -> Result<(), ConnectorError> {
        let known = serde_json::to_string(&self.state.lock().await.known).unwrap_or_else(|_| "{}".into());
        let js = SYNC_JS
            .replace("KNOWN", &known)
            .replace("FIRST_RUN", if first { "true" } else { "false" })
            .replace("FIRST", &FIRST_CHATS.to_string());
        let answer = {
            let mut web = self.web.lock().await;
            let fresh = web.is_none();
            if fresh {
                let mut w = WebWindow::open().map_err(ConnectorError::Fatal)?;
                w.set_session(self.session.clone());
                *web = Some(w);
            }
            let w = web.as_mut().expect("opened");
            // Load the site once; later runs reuse the open page.
            let url = if first || fresh { HOME } else { "" };
            match w.ask("ChatGPT", url, &[], Some(&js), false).await {
                Ok(a) => a,
                Err(e) => {
                    // A crashed or closed window is opened again next time.
                    *web = None;
                    return Err(ConnectorError::Transient(format!("ChatGPT: {e}")));
                }
            }
        };
        let v: Value = answer.get("result").and_then(|r| serde_json::from_str(r).ok()).unwrap_or_default();
        if v["signed_out"].as_bool() == Some(true) {
            return Err(ConnectorError::NeedsSignIn("Sign in to ChatGPT again".into()));
        }
        let events = self.apply(&v, first).await;
        for e in events {
            self.sink.emit(e).await?;
        }
        Ok(())
    }

    /// Turns one sync answer into events, remembering what was read.
    async fn apply(&self, v: &Value, first: bool) -> Vec<Event> {
        let mut st = self.state.lock().await;
        let mut events = Vec::new();
        let chats = v["chats"].as_object().cloned().unwrap_or_default();
        for item in v["items"].as_array().into_iter().flatten() {
            let Some(id) = item["id"].as_str() else { continue };
            let Some(msgs) = chats.get(id).and_then(Value::as_array) else { continue };
            let updated = item["updated"].as_str().unwrap_or_default();
            let historical = first || !st.known.contains_key(id);
            st.known.insert(id.to_owned(), updated.to_owned());
            let last = iso_time(updated).unwrap_or_else(now_unix);
            events.push(Event::Thread(ThreadUpsert {
                remote_id: id.to_owned(),
                kind: ThreadKind::AiChat,
                title: Some(item["title"].as_str().filter(|t| !t.is_empty()).unwrap_or("ChatGPT chat").to_owned()),
                subtitle: Some("ChatGPT".into()),
                participants: vec![Participant { remote_id: "chatgpt".into(), name: "ChatGPT".into(), handle: None, is_me: false }],
                last_activity: Some(last),
                ..Default::default()
            }));
            let seen = st.messages.entry(id.to_owned()).or_default();
            for m in msgs {
                let Some(mid) = m["id"].as_str() else { continue };
                if seen.iter().any(|s| s.remote_id == mid) {
                    continue;
                }
                let me = m["me"].as_bool().unwrap_or(false);
                let up = MessageUpsert {
                    remote_id: mid.to_owned(),
                    thread: id.to_owned(),
                    sender: (!me).then(|| "chatgpt".to_owned()),
                    sender_name: if me { String::new() } else { "ChatGPT".into() },
                    from_me: me,
                    sent_at: (m["t"].as_f64().unwrap_or(0.0) as u64).max(1),
                    parts: vec![Part::text(m["text"].as_str().unwrap_or_default())],
                    status: MessageStatus::Sent,
                    ai: !me,
                    historical,
                    ..Default::default()
                };
                seen.push(up.clone());
                events.push(Event::Message(up));
            }
        }
        events
    }
}

#[async_trait]
impl Connector for ChatGptConnector {
    fn channel(&self) -> Channel {
        Channel::Ai
    }

    async fn run(self: Arc<Self>, _cursor: Option<String>) -> Result<(), ConnectorError> {
        self.sync(true).await?;
        self.sink.emit(Event::Account { state: AccountState::Live }).await?;
        loop {
            tokio::time::sleep(POLL).await;
            self.sync(false).await?;
        }
    }

    async fn send(&self, _out: Outgoing) -> Result<SendReceipt, ConnectorError> {
        Err(ConnectorError::Fatal(
            "Your ChatGPT chats are read-only in Shhh: replying through the website risks the \
             account. Reply in ChatGPT, or start a new chat with an API key."
                .into(),
        ))
    }

    async fn backfill(&self, thread: &str, before: Option<&str>, limit: u32) -> Result<Backfill, ConnectorError> {
        let st = self.state.lock().await;
        let all = st.messages.get(thread).cloned().unwrap_or_default();
        let end = before.and_then(|b| all.iter().position(|m| m.remote_id == b)).unwrap_or(all.len());
        let start = end.saturating_sub(limit as usize);
        let messages = all[start..end].iter().cloned().map(|mut m| {
            m.historical = true;
            m
        });
        Ok(Backfill { messages: messages.collect(), more: start > 0 })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use shhh_core::AccountId;

    #[tokio::test]
    async fn a_sync_answer_becomes_threads_and_messages_once() {
        let (sink, _rx) = EventSink::channel(AccountId::new(Channel::Ai, CHATGPT_KEY), 64);
        let c = ChatGptConnector::new(sink);
        let v = json!({
            "items": [{"id": "c1", "title": "Trip plan", "updated": "2026-12-17T08:00:00.000000Z"},
                      {"id": "c2", "title": "", "updated": "2026-12-17T07:00:00Z"}],
            "chats": {"c1": [{"id": "m1", "me": true, "text": "plan a trip", "t": 1797494400.5},
                             {"id": "m2", "me": false, "text": "Sure.", "t": 1797494401.0}]}
        });
        let ev = c.apply(&v, true).await;
        assert_eq!(ev.len(), 3, "{ev:?}");
        match &ev[0] {
            Event::Thread(t) => {
                assert_eq!(t.title.as_deref(), Some("Trip plan"));
                assert_eq!(t.last_activity, Some(1_797_494_400));
            }
            e => panic!("{e:?}"),
        }
        match &ev[2] {
            Event::Message(m) => {
                assert!(!m.from_me && m.ai && m.historical);
                assert_eq!(m.sent_at, 1_797_494_401);
            }
            e => panic!("{e:?}"),
        }
        // The same chat again, with one new reply: only the reply, and it counts as new.
        let v2 = json!({
            "items": [{"id": "c1", "title": "Trip plan", "updated": "2026-12-17T08:05:00Z"}],
            "chats": {"c1": [{"id": "m1", "me": true, "text": "plan a trip", "t": 1.0},
                             {"id": "m2", "me": false, "text": "Sure.", "t": 2.0},
                             {"id": "m3", "me": false, "text": "Here's day one.", "t": 3.0}]}
        });
        let ev = c.apply(&v2, false).await;
        let msgs: Vec<_> = ev.iter().filter_map(|e| if let Event::Message(m) = e { Some(m) } else { None }).collect();
        assert_eq!(msgs.len(), 1);
        assert!(!msgs[0].historical);
        let b = c.backfill("c1", Some("m3"), 10).await.unwrap();
        assert_eq!(b.messages.len(), 2);
    }

    #[test]
    fn the_sync_script_is_filled_in() {
        let js = SYNC_JS.replace("KNOWN", "{}").replace("FIRST_RUN", "true").replace("FIRST", "40");
        assert!(js.ends_with("})({}, true)"));
        assert!(js.contains("slice(0, first ? 40 : 20)"));
    }
}
