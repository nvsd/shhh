//! A pretend network for driving the whole backend with no accounts and no internet.
//!
//! `shhh-cli add sandbox` adds it. It fills the inbox with sample threads labelled with their
//! real channels, answers every message you send after a moment (typing first), and loads
//! older history when asked. A few words in a message steer it, to exercise the error paths:
//!
//! - `#fail`: the send fails with a temporary error (the outbox retries it, then gives up)
//! - `#fatal`: the send fails for good
//! - `#quiet`: no reply
//!
//! `shhh-cli sandbox say <thread> <text>` makes someone write to you, as if from the network.
//! `SHHH_SANDBOX_CHATTER=<seconds>` makes a random contact write every so often.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use shhh_core::connector::{Backfill, Connector, ConnectorError, ConnectorInit, EventSink, Outgoing, SendReceipt};
use shhh_core::event::{Event, MessageUpsert};
use shhh_core::login::{Login, LoginInput, LoginStep, NewAccount};
use shhh_core::model::{AccountState, MessageStatus, Part};
use shhh_core::{AccountId, Channel, mock, now_unix};
use shhh_sync::ConnectorFactory;

pub const SANDBOX_WHO: &str = "sandbox";

pub fn account_id() -> AccountId {
    AccountId::new(Channel::Other, SANDBOX_WHO)
}

#[derive(Default)]
pub struct SandboxFactory;

impl ConnectorFactory for SandboxFactory {
    fn channel(&self) -> Channel {
        Channel::Other
    }

    fn build(&self, init: ConnectorInit) -> Result<Arc<dyn Connector>, ConnectorError> {
        Ok(Arc::new(Sandbox::new(init.sink)))
    }

    fn login(&self, _variant: Option<&str>) -> Box<dyn Login> {
        Box::new(SandboxLogin::default())
    }

    fn needs_secret(&self) -> bool {
        false
    }
}

/// Walks through the same kinds of steps a real sign-in shows: a QR code, a confirmation, done.
#[derive(Default)]
pub struct SandboxLogin {
    step: u8,
}

#[async_trait]
impl Login for SandboxLogin {
    async fn next(&mut self, input: Option<LoginInput>) -> LoginStep {
        if matches!(input, Some(LoginInput::Cancel)) {
            return LoginStep::Failed { reason: "Cancelled".into() };
        }
        self.step += 1;
        match self.step {
            1 => LoginStep::ShowQr { data: "shhh-sandbox://pair".into(), hint: "Nothing to scan: the sandbox pairs itself.".into() },
            2 => {
                tokio::time::sleep(Duration::from_millis(200)).await;
                LoginStep::Confirming { who: "Sandbox".into() }
            }
            _ => LoginStep::Done(NewAccount {
                channel: Channel::Other,
                who: SANDBOX_WHO.into(),
                label: "Sandbox".into(),
                handle: "offline test network".into(),
                secret: b"{}".to_vec(),
            }),
        }
    }
}

pub struct Sandbox {
    sink: EventSink,
    /// Remote thread id to the name that answers in it.
    contacts: Mutex<HashMap<String, String>>,
    /// Older pages handed out per thread.
    pages: Mutex<HashMap<String, u32>>,
    counter: AtomicU64,
}

impl Sandbox {
    pub fn new(sink: EventSink) -> Self {
        let contacts = mock::sample_threads(now_unix())
            .into_iter()
            .map(|t| {
                let who = t
                    .messages
                    .iter()
                    .find(|m| !m.from_me)
                    .map(|m| m.author.clone())
                    .unwrap_or_else(|| t.title.clone());
                (t.id.0, who)
            })
            .collect();
        Sandbox {
            sink,
            contacts: Mutex::new(contacts),
            pages: Mutex::default(),
            counter: AtomicU64::new(now_unix() * 1000),
        }
    }

    fn next_id(&self) -> String {
        format!("sb{}", self.counter.fetch_add(1, Ordering::Relaxed))
    }

    fn contact(&self, thread: &str) -> String {
        self.contacts.lock().unwrap().get(thread).cloned().unwrap_or_else(|| "Someone".into())
    }
}

/// An incoming message as the sandbox network would deliver it.
pub fn incoming(thread: &str, id: String, from: &str, text: &str, sent_at: u64, historical: bool) -> Event {
    Event::Message(MessageUpsert {
        remote_id: id,
        thread: thread.into(),
        sender: Some(from.to_lowercase().replace(' ', "-")),
        sender_name: from.into(),
        sent_at,
        parts: vec![Part::text(text)],
        status: MessageStatus::Sent,
        historical,
        ..Default::default()
    })
}

#[async_trait]
impl Connector for Sandbox {
    fn channel(&self) -> Channel {
        Channel::Other
    }

    async fn run(self: Arc<Self>, cursor: Option<String>) -> Result<(), ConnectorError> {
        self.sink.emit(Event::Account { state: AccountState::Live }).await?;
        if cursor.is_none() {
            for t in mock::sample_threads(now_unix()) {
                let channel = t.channel;
                for mut e in mock::connector::thread_events(&t) {
                    if let Event::Thread(th) = &mut e {
                        th.channel_hint = Some(channel);
                    }
                    self.sink.emit(e).await?;
                }
            }
            self.sink.emit(Event::Cursor { cursor: "seeded".into() }).await?;
        }
        let chatter: u64 = std::env::var("SHHH_SANDBOX_CHATTER").ok().and_then(|s| s.parse().ok()).unwrap_or(0);
        if chatter == 0 {
            std::future::pending::<()>().await;
        }
        let threads: Vec<String> = self.contacts.lock().unwrap().keys().cloned().collect();
        let lines = ["you around?", "quick question when you have a sec", "lol", "sent you the file", "see you at 7"];
        loop {
            tokio::time::sleep(Duration::from_secs(chatter)).await;
            let n = self.counter.load(Ordering::Relaxed) as usize;
            let thread = &threads[n % threads.len()];
            let who = self.contact(thread);
            let e = incoming(thread, self.next_id(), &who, lines[n % lines.len()], now_unix(), false);
            self.sink.emit(e).await?;
        }
    }

    async fn send(&self, out: Outgoing) -> Result<SendReceipt, ConnectorError> {
        if out.body.contains("#fatal") {
            return Err(ConnectorError::Fatal("the sandbox refused this one (#fatal)".into()));
        }
        if out.body.contains("#fail") {
            return Err(ConnectorError::Transient("the sandbox dropped this one (#fail)".into()));
        }
        let id = self.next_id();
        if !out.body.contains("#quiet") {
            let sink = self.sink.clone();
            let thread = out.thread.clone();
            let who = self.contact(&thread);
            let reply_id = self.next_id();
            let text = format!("Got it: {}", out.body);
            tokio::spawn(async move {
                tokio::time::sleep(Duration::from_millis(600)).await;
                let _ = sink.emit(Event::Typing { thread: thread.clone(), who: who.to_lowercase() }).await;
                tokio::time::sleep(Duration::from_millis(900)).await;
                let _ = sink.emit(incoming(&thread, reply_id, &who, &text, now_unix(), false)).await;
            });
        }
        Ok(SendReceipt { thread: None, remote_id: Some(id), sent_at: now_unix() })
    }

    async fn backfill(&self, thread: &str, _before: Option<&str>, limit: u32) -> Result<Backfill, ConnectorError> {
        let page = {
            let mut pages = self.pages.lock().unwrap();
            let p = pages.entry(thread.to_owned()).or_default();
            *p += 1;
            *p
        };
        if page > 3 {
            return Ok(Backfill::default());
        }
        let who = self.contact(thread);
        // Each page reaches further back: page 1 is 30 days ago, page 2 is 60, …
        let base = now_unix().saturating_sub(u64::from(page) * 30 * 86_400);
        let messages = (0..limit.min(20))
            .map(|i| {
                let at = base.saturating_sub(u64::from(i) * 3600);
                let Event::Message(m) = incoming(thread, format!("old-{thread}-{page}-{i}"), &who, &format!("older message {page}.{i}"), at, true) else {
                    unreachable!()
                };
                m
            })
            .collect();
        Ok(Backfill { messages, more: page < 3 })
    }
}
