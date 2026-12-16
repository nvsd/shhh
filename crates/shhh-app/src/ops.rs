//! Everything you can do to the backend without a window, as calls that take and return JSON.
//! `shhh-cli` prints the results (as text, or raw with `--json`) and `shhh-cli mcp` serves them
//! as MCP tools, so a person and an agent drive exactly the same code.

use std::collections::BTreeSet;
use std::time::Duration;

use serde_json::{Value, json};
use shhh_ai::Provider;
use shhh_core::model::MessageStatus;
use shhh_core::{Account, AccountId, Channel, Event, LoginStep, MessageId, ThreadId, ThreadKind};
use shhh_sync::{EngineHandle, InboxQuery};

pub type OpResult = Result<Value, String>;

fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}

pub fn account_json(a: &Account) -> Value {
    json!({
        "id": a.id.as_str(),
        "channel": a.channel.key(),
        "label": a.label,
        "handle": a.handle,
        "state": a.state.key(),
        "detail": a.state.detail(),
    })
}

/// A sign-in step, for printing or for an agent to act on. Secrets never appear in it.
pub fn step_json(step: &LoginStep) -> Value {
    match step {
        LoginStep::OpenBrowser { url } => json!({"step": "open_browser", "url": url}),
        LoginStep::ShowQr { data, hint } => json!({"step": "show_qr", "data": data, "hint": hint}),
        LoginStep::Confirming { who } => json!({"step": "confirming", "who": who}),
        LoginStep::WebSignIn { url, cookies, extract_js } => json!({
            "step": "web_sign_in", "url": url,
            "cookies": cookies.iter().map(|c| json!({"name": c.name, "domain": c.domain, "required": c.required})).collect::<Vec<_>>(),
            "needs_botguard": extract_js.is_some(),
        }),
        LoginStep::ConfirmEmoji { emoji } => json!({"step": "confirm_emoji", "emoji": emoji}),
        LoginStep::AskSecret { label, hint, url } => json!({"step": "ask_secret", "label": label, "hint": hint, "url": url}),
        LoginStep::Done(a) => json!({"step": "done", "channel": a.channel.key(), "who": a.who, "label": a.label, "handle": a.handle}),
        LoginStep::Failed { reason } => json!({"step": "failed", "reason": reason}),
    }
}

/// Which network `add` means, from a friendly name.
pub fn network(name: &str) -> Result<(Channel, Option<&'static str>), String> {
    Ok(match name.to_lowercase().as_str() {
        "gmail" | "email" => (Channel::Email, None),
        "discord" => (Channel::Discord, None),
        "messages" | "gm" | "fi" | "sms" => (Channel::GoogleMessages, None),
        "sandbox" | "test" => (Channel::Other, None),
        "chatgpt" | "openai" => (Channel::Ai, Some("openai")),
        p => match Provider::from_key(p) {
            Some(p) => (Channel::Ai, Some(p.key())),
            None => return Err("unknown network: use gmail, discord, messages, claude, openai, gemini or sandbox".into()),
        },
    })
}

pub struct Ops {
    pub engine: EngineHandle,
}

impl Ops {
    pub async fn status(&self) -> OpResult {
        let accounts = self.engine.accounts().await.map_err(err)?;
        let (stats, outbox) = self
            .engine
            .query(|s| (s.stats().unwrap_or_default(), s.outbox().unwrap_or_default()))
            .await;
        let accounts: Vec<Value> = accounts
            .iter()
            .map(|a| {
                let mut v = account_json(a);
                if let Some((_, threads, unread, messages)) = stats.iter().find(|s| s.0 == a.id) {
                    v["threads"] = json!(threads);
                    v["unread_threads"] = json!(unread);
                    v["messages"] = json!(messages);
                }
                v
            })
            .collect();
        let outbox: Vec<Value> = outbox
            .iter()
            .map(|(o, state)| json!({"local_id": o.local_id, "thread": o.thread.as_str(), "body": o.body, "attempts": o.attempts, "state": state}))
            .collect();
        Ok(json!({
            "data_dir": crate::backend::data_dir().display().to_string(),
            "accounts": accounts,
            "outbox": outbox,
        }))
    }

    pub async fn accounts(&self) -> OpResult {
        let list = self.engine.accounts().await.map_err(err)?;
        Ok(json!(list.iter().map(account_json).collect::<Vec<_>>()))
    }

    pub async fn inbox(&self, unread_only: bool, channel: Option<&str>, text: &str, limit: u32) -> OpResult {
        let channel = match channel {
            Some(c) => Some(Channel::from_key(c).ok_or_else(|| format!("no channel called {c}"))?),
            None => None,
        };
        let q = InboxQuery { unread_only, channel, text: text.to_owned(), limit, ..Default::default() };
        let rows = self.engine.query(move |s| s.inbox(&q)).await.map_err(err)?;
        Ok(json!(rows
            .iter()
            .map(|t| json!({
                "id": t.id.as_str(), "channel": t.channel.key(), "kind": t.kind.key(),
                "title": t.title, "subtitle": t.subtitle, "unread": t.unread, "pinned": t.pinned,
                "last_activity": t.last_activity, "preview": t.preview, "preview_from_me": t.preview_from_me,
            }))
            .collect::<Vec<_>>()))
    }

    pub async fn read(&self, thread: &str, limit: u32, mark_read: bool) -> OpResult {
        let id = ThreadId(thread.to_owned());
        let tid = id.clone();
        let (summary, people, msgs) = self
            .engine
            .query(move |s| (s.thread(&tid), s.participants(&tid), s.messages(&tid, None, limit)))
            .await;
        let summary = summary.map_err(err)?.ok_or_else(|| format!("no thread {thread}"))?;
        let messages: Vec<Value> = msgs
            .map_err(err)?
            .iter()
            .map(|m| {
                json!({
                    "id": m.id.as_str(), "remote_id": m.remote_id, "from_me": m.from_me,
                    "sender": if m.from_me { "Me".to_owned() } else { m.sender_name.clone() },
                    "sent_at": m.sent_at, "text": m.text, "status": m.status.key(),
                    "error": match &m.status { MessageStatus::Failed(w) => Some(w.clone()), _ => None },
                    "local_id": m.local_id, "reply_to": m.reply_to, "ai": m.ai,
                    "attachments": m.parts.iter().filter_map(|p| match p {
                        shhh_core::Part::Attachment { name, mime, size, .. } => Some(json!({"name": name, "mime": mime, "size": size})),
                        _ => None,
                    }).collect::<Vec<_>>(),
                    "reactions": m.reactions.iter().map(|r| json!({"emoji": r.emoji, "count": r.by.len()})).collect::<Vec<_>>(),
                })
            })
            .collect();
        if mark_read {
            self.engine.mark_read(&id).await.map_err(err)?;
        }
        Ok(json!({
            "thread": {"id": summary.id.as_str(), "channel": summary.channel.key(), "title": summary.title,
                       "subtitle": summary.subtitle, "unread": summary.unread},
            "participants": people.unwrap_or_default().iter().map(|p| json!({"name": p.name, "handle": p.handle, "me": p.is_me})).collect::<Vec<_>>(),
            "messages": messages,
        }))
    }

    /// Queues a message, then waits up to `wait` for the outbox to send it.
    pub async fn send(&self, thread: &str, text: &str, reply_to: Option<&str>, wait: Duration) -> OpResult {
        if text.trim().is_empty() {
            return Err("nothing to send".into());
        }
        let id = self.engine.send(&ThreadId(thread.to_owned()), text, reply_to).await.map_err(err)?;
        let local = self.local_id(&id).await;
        let status = match &local {
            Some(l) => self.wait_sent(l, wait).await,
            None => MessageStatus::Pending,
        };
        Ok(json!({"local_id": local, "status": status.key(),
                  "error": match &status { MessageStatus::Failed(w) => Some(w.clone()), _ => None }}))
    }

    /// The outbox id of a message just queued. Its own id changes when the network assigns
    /// one, so sends are followed by this.
    pub async fn local_id(&self, id: &MessageId) -> Option<String> {
        let m = id.clone();
        self.engine.query(move |s| s.message(&m).ok().flatten().and_then(|m| m.local_id)).await
    }

    /// Follows a send until it's sent or failed, or `wait` runs out.
    pub async fn wait_sent(&self, local: &str, wait: Duration) -> MessageStatus {
        let until = tokio::time::Instant::now() + wait;
        loop {
            let l = local.to_owned();
            let status = self.engine.query(move |s| s.message_by_local(&l).ok().flatten().map(|m| m.status)).await;
            match status {
                Some(MessageStatus::Pending) | None if tokio::time::Instant::now() < until => {
                    tokio::time::sleep(Duration::from_millis(100)).await
                }
                Some(s) => return s,
                None => return MessageStatus::Pending,
            }
        }
    }

    pub async fn retry(&self, local_id: &str) -> OpResult {
        self.engine.retry(local_id).await.map_err(err)?;
        Ok(json!({"requeued": local_id}))
    }

    pub async fn search(&self, text: &str, limit: u32) -> OpResult {
        let q = text.to_owned();
        let hits = self.engine.query(move |s| s.search(&q, limit)).await.map_err(err)?;
        Ok(json!(hits
            .iter()
            .map(|h| json!({
                "message": h.message.as_str(), "thread": h.thread.as_str(), "thread_title": h.thread_title,
                "channel": h.channel.key(), "sender": if h.from_me { "Me" } else { &h.sender_name },
                "sent_at": h.sent_at, "snippet": h.snippet,
            }))
            .collect::<Vec<_>>()))
    }

    pub async fn backfill(&self, thread: &str, limit: u32) -> OpResult {
        let more = self.engine.backfill(&ThreadId(thread.to_owned()), limit).await.map_err(err)?;
        Ok(json!({"more": more}))
    }

    pub async fn mark_read(&self, thread: &str) -> OpResult {
        self.engine.mark_read(&ThreadId(thread.to_owned())).await.map_err(err)?;
        Ok(json!({"read": thread}))
    }

    pub async fn pin(&self, thread: &str, pinned: bool) -> OpResult {
        self.engine.set_pinned(&ThreadId(thread.to_owned()), pinned).await.map_err(err)?;
        Ok(json!({"thread": thread, "pinned": pinned}))
    }

    pub async fn remove(&self, account: &str, delete_data: bool) -> OpResult {
        self.engine.remove_account(&AccountId(account.to_owned()), delete_data).await.map_err(err)?;
        Ok(json!({"removed": account, "deleted_data": delete_data}))
    }

    /// Everything that changed in the next `seconds` (or until `max` changes arrive):
    /// accounts, threads, new messages with their text, typing.
    pub async fn events(&self, seconds: u64, max: usize) -> OpResult {
        let mut rx = self.engine.subscribe();
        let until = tokio::time::Instant::now() + Duration::from_secs(seconds);
        let mut threads = BTreeSet::new();
        let mut accounts = BTreeSet::new();
        let mut fresh = Vec::new();
        let mut typing = Vec::new();
        let mut gone = BTreeSet::new();
        let mut batches = 0;
        while batches < max {
            match tokio::time::timeout_at(until, rx.recv()).await {
                Ok(Ok(c)) => {
                    batches += 1;
                    threads.extend(c.threads.iter().cloned());
                    accounts.extend(c.accounts.iter().cloned());
                    gone.extend(c.gone.iter().cloned());
                    fresh.extend(c.fresh.iter().cloned());
                    typing.extend(c.typing.iter().map(|(t, w)| json!({"thread": t.as_str(), "who": w})));
                }
                Ok(Err(tokio::sync::broadcast::error::RecvError::Lagged(_))) => continue,
                _ => break,
            }
        }
        let msgs = self
            .engine
            .query(move |s| fresh.iter().filter_map(|m| s.message(m).ok().flatten()).collect::<Vec<_>>())
            .await;
        let all = self.engine.accounts().await.map_err(err)?;
        Ok(json!({
            "accounts": all.iter().filter(|a| accounts.contains(&a.id)).map(account_json).collect::<Vec<_>>(),
            "threads": threads.iter().map(|t| t.as_str()).collect::<Vec<_>>(),
            "gone": gone.iter().map(|t| t.as_str()).collect::<Vec<_>>(),
            "new_messages": msgs.iter().map(|m| json!({"thread": m.thread.as_str(), "id": m.id.as_str(), "sender": m.sender_name, "text": m.text, "sent_at": m.sent_at})).collect::<Vec<_>>(),
            "typing": typing,
        }))
    }

    async fn model(&self, provider: Option<&str>) -> Result<shhh_ai::Client, String> {
        let provider = match provider {
            Some(p) => Provider::from_key(if p == "chatgpt" { "openai" } else { p }).ok_or_else(|| format!("no AI called {p}"))?,
            None => {
                let list = self.engine.accounts().await.map_err(err)?;
                list.iter()
                    .filter(|a| a.channel == Channel::Ai)
                    .find_map(|a| Provider::from_key(a.id.who()))
                    .ok_or("Add an AI first: shhh-cli add claude")?
            }
        };
        shhh_ai::client_for(&self.engine, provider).await.map_err(err)
    }

    pub async fn ask(&self, question: &str, provider: Option<&str>) -> OpResult {
        let model = self.model(provider).await?;
        let r = shhh_ai::layer::ask_inbox(&model, &self.engine, question).await.map_err(err)?;
        Ok(json!({"answer": r.text, "used": r.used.iter().map(|m| m.as_str()).collect::<Vec<_>>()}))
    }

    pub async fn draft(&self, thread: &str, instruction: Option<&str>, provider: Option<&str>) -> OpResult {
        let model = self.model(provider).await?;
        let id = ThreadId(thread.to_owned());
        let r = shhh_ai::layer::draft_reply(&model, &self.engine, &id, instruction).await.map_err(err)?;
        self.engine.set_draft(&id, &r.text, true).await.map_err(err)?;
        Ok(json!({"draft": r.text}))
    }

    pub async fn summarise(&self, thread: &str, provider: Option<&str>) -> OpResult {
        let model = self.model(provider).await?;
        let r = shhh_ai::layer::summarise(&model, &self.engine, &ThreadId(thread.to_owned())).await.map_err(err)?;
        Ok(json!({"summary": r.text}))
    }

    /// Starts a new AI chat, sends `text`, and waits for the answer.
    pub async fn chat(&self, provider: &str, text: &str, wait: Duration) -> OpResult {
        let p = Provider::from_key(if provider == "chatgpt" { "openai" } else { provider })
            .ok_or_else(|| format!("no AI called {provider}"))?;
        let account = AccountId::new(Channel::Ai, p.key());
        let thread = self
            .engine
            .start_thread(&account, ThreadKind::AiChat, shhh_ai::NEW_CHAT_TITLE)
            .await
            .map_err(err)?;
        let sent = self.engine.send(&thread, text, None).await.map_err(err)?;
        let local = self.local_id(&sent).await.unwrap_or_default();
        if let MessageStatus::Failed(why) = self.wait_sent(&local, wait).await {
            return Err(format!("not sent: {why}"));
        }
        let until = tokio::time::Instant::now() + wait;
        while tokio::time::Instant::now() < until {
            let t = thread.clone();
            let reply = self
                .engine
                .query(move |s| s.messages(&t, None, 10).ok().and_then(|m| m.into_iter().rev().find(|m| !m.from_me)))
                .await;
            if let Some(r) = reply {
                return Ok(json!({"thread": thread.as_str(), "from": r.sender_name, "reply": r.text}));
            }
            tokio::time::sleep(Duration::from_millis(400)).await;
        }
        Err(format!("no reply yet; read thread {} later", thread.as_str()))
    }

    /// Makes someone write to you on the sandbox network.
    pub async fn sandbox_say(&self, thread: &str, text: &str, from: Option<&str>) -> OpResult {
        let id = ThreadId(thread.to_owned());
        let (account, remote) = id.split().ok_or("not a thread id")?;
        if account != crate::sandbox::account_id() {
            return Err("sandbox say only works on sandbox threads (other:sandbox/…)".into());
        }
        let remote = remote.to_owned();
        let who = match from {
            Some(f) => f.to_owned(),
            None => {
                let t = id.clone();
                self.engine
                    .query(move |s| s.participants(&t).ok().and_then(|p| p.into_iter().find(|p| !p.is_me).map(|p| p.name)))
                    .await
                    .unwrap_or_else(|| "Someone".into())
            }
        };
        let msg_id = format!("say{}", shhh_core::local_id());
        let e: Event = crate::sandbox::incoming(&remote, msg_id.clone(), &who, text, shhh_core::now_unix(), false);
        self.engine.ingest(&account, vec![e]).await.map_err(err)?;
        Ok(json!({"thread": thread, "from": who, "message": ThreadId::scoped(&account, &msg_id).as_str()}))
    }

    /// Checks everything a connection depends on, without signing in to anything.
    pub async fn doctor(&self) -> OpResult {
        let keychain = crate::backend::KeychainSecrets::default();
        let google = shhh_sync::oauth::google(&[]).is_some();
        let helper = shhh_gm::helper::locate();
        let http = reqwest::Client::builder().timeout(Duration::from_secs(6)).build().map_err(err)?;
        let mut reach = serde_json::Map::new();
        for (name, url) in [
            ("google_oauth", "https://oauth2.googleapis.com/"),
            ("gmail_api", "https://gmail.googleapis.com/"),
            ("gmail_imap", "https://imap.gmail.com/"),
            ("google_messages", "https://instantmessaging-pa.googleapis.com/"),
            ("discord", "https://discord.com/api/v9/gateway"),
            ("anthropic", "https://api.anthropic.com/"),
            ("openai", "https://api.openai.com/"),
            ("gemini", "https://generativelanguage.googleapis.com/"),
        ] {
            let r = http.get(url).send().await;
            reach.insert(name.into(), json!(match r {
                Ok(resp) => format!("ok ({})", resp.status().as_u16()),
                Err(e) => format!("unreachable: {}", short_error(&e)),
            }));
        }
        let accounts = self.engine.accounts().await.map_err(err)?;
        Ok(json!({
            "data_dir": crate::backend::data_dir().display().to_string(),
            "keychain": if keychain.is_persistent() { "system keychain" } else { "none: secrets last for this run only, database unencrypted" },
            "google_sign_in": if google { "configured" } else { "missing: build with SHHH_GOOGLE_CLIENT_ID / SHHH_GOOGLE_CLIENT_SECRET" },
            "gemini_google_project": std::env::var("SHHH_GOOGLE_PROJECT").ok().or(option_env!("SHHH_GOOGLE_PROJECT").map(str::to_owned)),
            "google_messages_helper": helper.map(|p| p.display().to_string()).unwrap_or_else(|| "missing: install Go and rebuild, or set SHHH_GM_BIN".into()),
            "network": reach,
            "accounts_needing_attention": accounts.iter().filter(|a| a.state.detail().is_some()).map(account_json).collect::<Vec<_>>(),
        }))
    }
}

fn short_error(e: &reqwest::Error) -> String {
    let mut s = e.to_string();
    let mut src = std::error::Error::source(e);
    while let Some(inner) = src {
        s = inner.to_string();
        src = inner.source();
    }
    s.chars().take(120).collect()
}
