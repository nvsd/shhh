//! The window's link to the backend: a thread running the engine on tokio, taking commands
//! from the window and sending back snapshots it can draw.
//!
//! The window never waits on it. Everything it does shows at once in the window's own model
//! (`State`), and the snapshots that follow confirm it.

use std::sync::mpsc;
use std::sync::{Arc, Mutex};

use rune::Waker;
use shhh_core::{AccountId, Channel, LoginInput, LoginStep, ThreadId, ThreadKind};
use shhh_store::{InboxQuery, Triage};
use shhh_sync::{EngineHandle, LoginFlow};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};

use crate::model::{AccountView, Convo, Hit, Msg};
use crate::ops::Ops;

/// What the window asks of the backend.
#[derive(Clone, Debug)]
pub enum Cmd {
    /// The conversation on screen: load its messages and follow its changes.
    Open(ThreadId, Reads),
    /// Nothing from the feed is on screen.
    Close,
    /// Look for other conversations about the same thing ([`crate::related`]).
    Related(ThreadId),
    /// Load a conversation's messages once, without showing it.
    Peek(ThreadId),
    /// Send a message with optional local file attachments.
    Send(ThreadId, String, Vec<shhh_core::connector::OutgoingAttachment>),
    /// Send a reply after [`HOLD`], so undo can still take it back.
    SendHeld(ThreadId, String),
    /// Take back the last reply sent to this conversation ([`Update::Recalled`]).
    Recall(ThreadId),
    /// Keep a conversation away from every AI, or let it back.
    Private(ThreadId, bool),
    Retry(String),
    /// Send this conversation's newest message that couldn't be sent again.
    RetryLast(ThreadId),
    Discard(String),
    Read(ThreadId),
    Unread(ThreadId),
    Pin(ThreadId, bool),
    Mute(ThreadId, bool),
    /// Archive conversations, put them off until later, or put them back as undo does.
    Triage(Vec<(ThreadId, Triage)>),
    /// The composer's text, kept with its conversation (`true`: AI wrote it).
    Draft(ThreadId, String, bool),
    /// A new conversation with these addresses or numbers on this account.
    Compose(AccountId, Vec<String>),
    /// A new AI chat, sending `text` when there is some.
    NewChat(AccountId, String),
    Search(String),
    Summarize(ThreadId),
    AiDraft(ThreadId),
    CatchUp,
    Login(Channel, Option<&'static str>),
    /// An API key for `provider`.
    LoginKey(&'static str, String),
    /// The answer to the sign-in's text field (an `AskSecret` step).
    LoginSecret(String),
    CancelLogin,
    Remove(AccountId),
    Restart(AccountId),
    /// An attachment's bytes (photo or video thumbnail to show inline), by its remote id.
    Fetch { thread: ThreadId, remote: String, name: String, video: bool },
    /// Download (if needed) and open an attachment in its native viewer (Preview, QuickTime, etc.).
    OpenAttachment { thread: ThreadId, remote: String, name: String },
    /// Open the native OS file picker and return selected files.
    PickFiles,
    /// What a voice conversation needs to connect ([`crate::talk::auth`]).
    VoiceAuth,
    /// Run one of the app's tools for a voice conversation.
    VoiceTool { id: String, name: String, args: serde_json::Value },
    /// Stop these voice tool calls: the conversation ended or the model moved on.
    VoiceCancel(Vec<String>),
    /// What `@` searches ([`crate::directory`]).
    Directory,
    /// Send `text` to where `@` pointed: a server channel or a new email.
    SendTo(crate::directory::Go, String),
    /// Hand `task` to a coding agent, by its worker key.
    Delegate(&'static str, String),
}

/// When the conversation on screen counts as read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reads {
    /// Now: it was opened on purpose.
    Now,
    /// Once it has been on screen for [`DWELL`], so one passed over stays unread.
    Dwelling,
    /// Not from being looked at: it waits on the person until they answer it or put it away.
    Never,
}

/// The conversation on screen, as the backend follows it.
enum Shown {
    Nothing,
    Open { thread: ThreadId, read: Read },
}

/// Whether the conversation on screen counts as read.
#[derive(Clone, Copy)]
enum Read {
    Yes,
    At(tokio::time::Instant),
    Never,
}

impl Shown {
    fn thread(&self) -> Option<&ThreadId> {
        match self {
            Shown::Nothing => None,
            Shown::Open { thread, .. } => Some(thread),
        }
    }

    /// When it starts to count as read, if it will.
    fn due(&self) -> Option<tokio::time::Instant> {
        match self {
            Shown::Open { read: Read::At(at), .. } => Some(*at),
            _ => None,
        }
    }
}

/// What the backend sends back.
#[derive(Debug)]
pub enum Update {
    /// Another launch of Shhh asked this window to come forward.
    Show,
    Data { accounts: Vec<AccountView>, convos: Vec<Convo> },
    Messages { thread: ThreadId, msgs: Vec<Msg> },
    Hits { query: String, hits: Vec<Hit> },
    Login(LoginStep),
    Summary { thread: ThreadId, result: Result<String, String> },
    Draft { thread: ThreadId, result: Result<String, String> },
    CatchUp(Result<String, String>),
    /// A conversation started from New message is ready: open it.
    Started(ThreadId),
    /// A conversation started here now lives under the network's id.
    Moved { from: ThreadId, to: ThreadId },
    /// What looks related to a conversation, the best match first.
    Related { thread: ThreadId, related: Vec<crate::related::Found> },
    /// Undo took a reply back, or it had already gone out (`false`).
    Recalled(bool),
    /// The conversation on screen stayed long enough to count as read, and was marked read.
    Read(ThreadId),
    /// An attachment's bytes arrived (`None`: it couldn't be fetched).
    Blob { remote: String, bytes: Option<Vec<u8>> },
    /// Files chosen from the native picker to attach to the draft.
    PickedFiles(Vec<shhh_core::connector::OutgoingAttachment>),
    VoiceAuth(Result<crate::talk::VoiceAuth, String>),
    /// A voice conversation's tool call finished.
    VoiceTool { id: String, answer: serde_json::Value },
    /// What a delegated voice task is doing now, for Shhh's own item.
    VoiceProgress(String),
    Directory(Arc<crate::directory::Directory>),
    Error(String),
}

/// How long a conversation must stay on screen before Shhh marks it read on its network.
pub const DWELL: std::time::Duration = std::time::Duration::from_millis(1500);

/// How long a reply sent from the notch waits before it goes out, so undo can take it back.
pub const HOLD: std::time::Duration = std::time::Duration::from_secs(5);

pub struct Bridge {
    cmds: Option<UnboundedSender<Cmd>>,
    updates: Mutex<mpsc::Receiver<Update>>,
    waker: Arc<Mutex<Option<Waker>>>,
}

impl Bridge {
    /// Starts the engine on its own thread.
    pub fn start() -> Bridge {
        let (cmd_tx, cmd_rx) = unbounded_channel();
        let (up_tx, up_rx) = mpsc::channel();
        let waker: Arc<Mutex<Option<Waker>>> = Arc::default();
        let out = Out { tx: up_tx, waker: waker.clone() };
        std::thread::Builder::new()
            .name("shhh-backend".into())
            .spawn(move || {
                let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().expect("tokio runtime");
                rt.block_on(run(cmd_rx, out));
            })
            .expect("backend thread");
        Bridge { cmds: Some(cmd_tx), updates: Mutex::new(up_rx), waker }
    }

    /// A bridge with no backend behind it (the first-run scene).
    pub fn detached() -> Bridge {
        let (_tx, rx) = mpsc::channel();
        Bridge { cmds: None, updates: Mutex::new(rx), waker: Arc::default() }
    }

    pub fn send(&self, c: Cmd) {
        if let Some(tx) = &self.cmds {
            let _ = tx.send(c);
        }
    }

    pub fn set_waker(&self, w: Waker) {
        *self.waker.lock().unwrap() = Some(w);
    }

    pub fn drain(&self) -> Vec<Update> {
        self.updates.lock().unwrap().try_iter().collect()
    }
}

#[derive(Clone)]
struct Out {
    tx: mpsc::Sender<Update>,
    waker: Arc<Mutex<Option<Waker>>>,
}

impl Out {
    fn send(&self, u: Update) {
        let _ = self.tx.send(u);
        if let Some(w) = self.waker.lock().unwrap().as_ref() {
            w();
        }
    }
}

fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}

/// The last snapshot sent, so an unchanged one isn't sent again.
type Last = Option<(Vec<AccountView>, Vec<Convo>)>;

async fn snapshot(engine: &EngineHandle, out: &Out, last: &mut Last) {
    let accounts = engine.accounts().await.unwrap_or_default().into_iter().map(AccountView::from).collect();
    let convos = engine
        .query(|s| s.inbox(&InboxQuery { archived: None, limit: 1000, ..Default::default() }))
        .await
        .unwrap_or_default()
        .into_iter()
        .map(Convo::from)
        .collect::<Vec<_>>();
    let accounts: Vec<AccountView> = accounts;
    if last.as_ref().is_some_and(|(a, c)| a == &accounts && c == &convos) {
        return;
    }
    *last = Some((accounts.clone(), convos.clone()));
    out.send(Update::Data { accounts, convos });
}

/// A better text for a stored email whose text part reads badly, from its HTML part.
fn reread_html(m: &shhh_store::StoredMessage) -> Option<String> {
    use shhh_core::model::Part;
    let text = m.parts.iter().find_map(|p| match p {
        Part::Text { text } => Some(text.as_str()),
        _ => None,
    })?;
    if !shhh_gmail::html::looks_generated(text) {
        return None;
    }
    let html = m.parts.iter().find_map(|p| match p {
        Part::Html { html } => Some(html.as_str()),
        _ => None,
    })?;
    let fresh = shhh_gmail::html::html_to_text(html);
    (!fresh.is_empty()).then_some(fresh)
}

/// An email's body as structure: from its HTML part when it has one, else from its text.
fn mail_doc(m: &shhh_store::StoredMessage, text: &str) -> Option<shhh_gmail::doc::Doc> {
    use shhh_core::model::Part;
    use shhh_gmail::doc::{Block, from_html, from_plain};
    let html = m.parts.iter().find_map(|p| match p {
        Part::Html { html } => Some(html.as_str()),
        _ => None,
    });
    if let Some(h) = html {
        let mut d = from_html(h);
        // Mail stored before styles were kept lost what hid its preheader. A short first
        // paragraph that the text part (read with the styles) doesn't have is that preheader.
        if !h.contains("style=")
            && d.body.len() > 1
            && let Some(Block::Para(p)) = d.body.first()
            && p.text.len() < 200
        {
            let norm = |s: &str| s.split_whitespace().collect::<Vec<_>>().join(" ");
            if !norm(text).contains(&norm(&p.text)) {
                d.body.remove(0);
            }
        }
        if !d.body.is_empty() {
            return Some(d);
        }
    }
    let d = from_plain(text);
    (!d.is_empty()).then_some(d)
}

async fn messages(engine: &EngineHandle, thread: &ThreadId, out: &Out) {
    let id = thread.clone();
    let (stored, email) = engine
        .query(move |s| {
            let email = s.thread(&id).ok().flatten().is_some_and(|t| t.channel == Channel::Email);
            (s.messages(&id, None, 300).unwrap_or_default(), email)
        })
        .await;
    let msgs = stored
        .iter()
        .cloned()
        .map(|m| {
            // Mail synced before the HTML reader improved kept link soup or raw entities; read
            // its stored HTML again.
            let html = if email { reread_html(&m) } else { None };
            let raw = m.clone();
            let mut m = Msg::from_stored(m, &stored);
            if email {
                if let Some(text) = html {
                    m.text = text;
                }
                m.doc = mail_doc(&raw, &m.text).map(std::sync::Arc::new);
                m.text = crate::model::clean_mail(&m.text);
            }
            m
        })
        .collect();
    out.send(Update::Messages { thread: thread.clone(), msgs });
}

async fn run(mut cmds: UnboundedReceiver<Cmd>, out: Out) {
    let engine = match crate::backend::start(true).await {
        Ok(e) => e,
        Err(e) => {
            out.send(Update::Error(format!("Shhh couldn't open its database: {e}")));
            out.send(Update::Data { accounts: Vec::new(), convos: Vec::new() });
            return;
        }
    };
    // Agents (shhh-cli mcp) drive this engine through a socket while the window is open.
    crate::mcp::listen(crate::ops::Ops::new(engine.clone()));
    // Tells shhh-cli the app is open, so it reports these accounts' states as live.
    let _presence = crate::presence::announce(&crate::backend::data_dir());
    // A second launch knocks here instead of running its own engine.
    let knock = Out { tx: out.tx.clone(), waker: out.waker.clone() };
    crate::single::listen(&crate::backend::data_dir(), move || knock.send(Update::Show));
    tokio::spawn(crate::later::run(engine.clone()));
    tokio::spawn(crate::prepare::run(engine.clone()));
    let mut changes = engine.subscribe();
    let mut last: Last = None;
    snapshot(&engine, &out, &mut last).await;
    let mut shown = Shown::Nothing;
    // Older messages of the conversation on screen being fetched; moving on stops it.
    let mut older: Option<tokio::task::JoinHandle<()>> = None;
    let mut login: Option<tokio::task::JoinHandle<()>> = None;
    // Voice tool calls still running, by call id, so a hang-up can stop them.
    let mut voice_runs: std::collections::HashMap<String, tokio::task::AbortHandle> = Default::default();
    let login_input: Arc<tokio::sync::Mutex<Option<UnboundedSender<LoginInput>>>> = Arc::default();
    loop {
        tokio::select! {
            c = changes.recv() => {
                match c {
                    Ok(ch) => {
                        for (from, to) in &ch.moved {
                            if let Shown::Open { thread, .. } = &mut shown
                                && thread == from
                            {
                                *thread = to.clone();
                            }
                            out.send(Update::Moved { from: from.clone(), to: to.clone() });
                        }
                        if let Shown::Open { thread: t, read } = &shown && (ch.threads.contains(t) || ch.gone.contains(t)) {
                            messages(&engine, t, &out).await;
                            // The open conversation stays read while new messages arrive, once
                            // it counts as read.
                            let id = t.clone();
                            let unread = matches!(read, Read::Yes) && engine.query(move |s| s.thread(&id)).await.ok().flatten().is_some_and(|x| x.unread > 0);
                            if unread {
                                let _ = engine.mark_read(t).await;
                            }
                        }
                        snapshot(&engine, &out, &mut last).await;
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                        snapshot(&engine, &out, &mut last).await;
                        if let Some(t) = shown.thread() { messages(&engine, t, &out).await; }
                    }
                    Err(_) => return,
                }
            }
            _ = async { tokio::time::sleep_until(shown.due().unwrap()).await }, if shown.due().is_some() => {
                if let Shown::Open { thread, read } = &mut shown {
                    *read = Read::Yes;
                    let t = thread.clone();
                    let id = t.clone();
                    let unread = engine.query(move |s| s.thread(&id)).await.ok().flatten().is_some_and(|x| x.unread > 0);
                    let marked = if unread { engine.mark_read(&t).await } else { Ok(()) };
                    match marked {
                        Ok(()) => out.send(Update::Read(t)),
                        Err(x) => out.send(Update::Error(err(x))),
                    }
                }
            }
            c = cmds.recv() => {
                let Some(c) = c else { engine.shutdown(); return };
                let e = engine.clone();
                let o = out.clone();
                let r: Result<(), String> = match c {
                    Cmd::Open(t, reads) => {
                        let was = std::mem::replace(&mut shown, Shown::Nothing);
                        let read = match (reads, &was) {
                            (Reads::Now, _) => Read::Yes,
                            (Reads::Never, _) => Read::Never,
                            // Asked for again while it waits, it keeps waiting.
                            (Reads::Dwelling, Shown::Open { thread, read: read @ (Read::Yes | Read::At(_)) }) if *thread == t => *read,
                            (Reads::Dwelling, _) => Read::At(tokio::time::Instant::now() + DWELL),
                        };
                        // A conversation started here and left with nothing written goes away.
                        if let Shown::Open { thread: prev, .. } = &was
                            && *prev != t
                            && prev.split().is_some_and(|(_, r)| shhh_core::is_new_thread(r))
                        {
                            let _ = e.drop_if_unused(prev).await;
                        }
                        messages(&e, &t, &o).await;
                        if was.thread() != Some(&t) {
                            if let Some(run) = older.take() {
                                run.abort();
                            }
                            let (e, t) = (e.clone(), t.clone());
                            older = Some(tokio::spawn(async move {
                                let _ = e.backfill(&t, 50).await;
                            }));
                        }
                        shown = Shown::Open { thread: t.clone(), read };
                        if reads == Reads::Now { e.mark_read(&t).await.map_err(err) } else { Ok(()) }
                    }
                    Cmd::Close => {
                        shown = Shown::Nothing;
                        if let Some(run) = older.take() {
                            run.abort();
                        }
                        Ok(())
                    }
                    Cmd::Related(t) => {
                        tokio::spawn(async move {
                            let of = t.clone();
                            let related = e.query(move |s| crate::related::find(s, &of)).await;
                            o.send(Update::Related { thread: t, related });
                        });
                        Ok(())
                    }
                    Cmd::Peek(t) => {
                        messages(&e, &t, &o).await;
                        Ok(())
                    }
                    Cmd::Send(t, body, attachments) => e
                        .send_with_attachments(&t, &body, None, attachments)
                        .await
                        .map(|_| ())
                        .map_err(|x| format!("Couldn't send: {x}")),
                    Cmd::SendHeld(t, body) => e.send_held(&t, &body, HOLD).await.map_err(|x| format!("Couldn't send: {x}")),
                    Cmd::Recall(t) => {
                        let taken = e.recall(&t).await.map_err(err);
                        o.send(Update::Recalled(matches!(taken, Ok(Some(_)))));
                        // The window drew it as taken back already: show how it really is.
                        last = None;
                        snapshot(&e, &o, &mut last).await;
                        taken.map(|_| ())
                    }
                    Cmd::Private(t, v) => e.set_private(&t, v).await.map_err(err),
                    Cmd::Retry(l) => e.retry(&l).await.map_err(err),
                    Cmd::RetryLast(t) => {
                        let failed = e.query(move |s| s.messages(&t, None, 50)).await.unwrap_or_default();
                        let last = failed.into_iter().rev().find(|m| matches!(m.status, shhh_core::MessageStatus::Failed(_)));
                        match last.and_then(|m| m.local_id) {
                            Some(l) => e.retry(&l).await.map_err(err),
                            None => Ok(()),
                        }
                    }
                    Cmd::Discard(l) => e.discard(&l).await.map_err(err),
                    Cmd::Read(t) => e.mark_read(&t).await.map_err(err),
                    Cmd::Unread(t) => e.mark_unread(&t).await.map_err(err),
                    Cmd::Pin(t, v) => e.set_pinned(&t, v).await.map_err(err),
                    Cmd::Mute(t, v) => e.set_muted(&t, v).await.map_err(err),
                    Cmd::Triage(threads) => {
                        let mut done = Ok(());
                        for (t, triage) in threads {
                            done = done.and(e.set_triage(&t, triage).await.map_err(err));
                        }
                        done
                    }
                    Cmd::Draft(t, body, ai) => e.set_draft(&t, &body, ai).await.map_err(err),
                    Cmd::Compose(account, to) => match e.start_conversation(&account, &to).await {
                        Ok(t) => {
                            snapshot(&e, &o, &mut last).await;
                            o.send(Update::Started(t));
                            Ok(())
                        }
                        Err(x) => Err(format!("Couldn't start the conversation: {x}")),
                    },
                    Cmd::NewChat(account, text) => match e.start_thread(&account, ThreadKind::AiChat, shhh_ai::NEW_CHAT_TITLE).await {
                        Ok(t) => {
                            let sent = if text.trim().is_empty() { Ok(()) } else { e.send(&t, text.trim(), None).await.map(|_| ()).map_err(|x| format!("Couldn't send: {x}")) };
                            snapshot(&e, &o, &mut last).await;
                            o.send(Update::Started(t));
                            sent
                        }
                        Err(x) => Err(format!("Couldn't start a chat: {x}")),
                    },
                    Cmd::Search(q) => {
                        tokio::spawn(async move {
                            let query = q.clone();
                            let found = e.query(move |s| s.search(&q, 60)).await.unwrap_or_default();
                            let hits = found
                                .into_iter()
                                .map(|h| Hit::from_snippet(h.thread, h.message.0, h.sender_name, h.from_me, h.sent_at, &h.snippet))
                                .collect();
                            o.send(Update::Hits { query, hits });
                        });
                        Ok(())
                    }
                    Cmd::Fetch { thread: t, remote, name, video } => {
                        tokio::spawn(async move {
                            let bytes = match e.attachment(&t, &remote).await {
                                Ok(b) if video => {
                                    let name_c = name.clone();
                                    tokio::task::spawn_blocking(move || video_thumbnail(&b, &name_c))
                                        .await
                                        .ok()
                                        .flatten()
                                }
                                Ok(b) => Some(b),
                                Err(err) => {
                                    tracing::warn!(error = %err, "attachment fetch failed");
                                    None
                                }
                            };
                            o.send(Update::Blob { remote, bytes });
                        });
                        Ok(())
                    }
                    Cmd::OpenAttachment { thread: t, remote, name } => {
                        tokio::spawn(async move {
                            let res = if let Some(path) = remote.strip_prefix("file:") {
                                open_local_file(std::path::Path::new(path))
                            } else {
                                match e.attachment(&t, &remote).await {
                                    Ok(bytes) => {
                                        let r = remote.clone();
                                        let n = name.clone();
                                        tokio::task::spawn_blocking(move || save_and_open(&r, &n, &bytes))
                                            .await
                                            .unwrap_or_else(|e| Err(e.to_string()))
                                    }
                                    Err(err) => Err(format!("Couldn't download {name}: {err}")),
                                }
                            };
                            if let Err(msg) = res {
                                o.send(Update::Error(msg));
                            }
                        });
                        Ok(())
                    }
                    Cmd::PickFiles => {
                        tokio::spawn(async move {
                            let files = tokio::task::spawn_blocking(pick_files_native)
                                .await
                                .unwrap_or_default();
                            if !files.is_empty() {
                                o.send(Update::PickedFiles(files));
                            }
                        });
                        Ok(())
                    }
                    Cmd::VoiceAuth => {
                        tokio::spawn(async move {
                            // New plugins list their tools first (bounded), so the voice model gets them.
                            crate::plugins::warm().await;
                            o.send(Update::VoiceAuth(crate::talk::auth(&e).await))
                        });
                        Ok(())
                    }
                    Cmd::VoiceTool { id, name, args } => {
                        voice_runs.retain(|_, run| !run.is_finished());
                        let key = id.clone();
                        let run = tokio::spawn(async move {
                            let p = o.clone();
                            let answer = crate::talk::tool(e, &name, args, std::sync::Arc::new(move |line| p.send(Update::VoiceProgress(line)))).await;
                            o.send(Update::VoiceTool { id, answer });
                        });
                        voice_runs.insert(key, run.abort_handle());
                        Ok(())
                    }
                    Cmd::Directory => {
                        tokio::spawn(async move { o.send(Update::Directory(crate::directory::from_engine(&e).await)) });
                        Ok(())
                    }
                    Cmd::SendTo(go, text) => match crate::directory::send(&e, go, &text).await {
                        Ok(()) => {
                            snapshot(&e, &o, &mut last).await;
                            Ok(())
                        }
                        Err(x) => Err(format!("Couldn't send: {x}")),
                    },
                    Cmd::Delegate(worker, task) => {
                        tokio::spawn(async move {
                            let p = o.clone();
                            let args = serde_json::json!({ "task": task, "worker": worker });
                            let answer = crate::harness::delegate(e, &args, Arc::new(move |line| p.send(Update::VoiceProgress(line)))).await;
                            let said = answer["answer"].as_str().or(answer["error"].as_str()).unwrap_or("Done.").to_owned();
                            o.send(Update::VoiceProgress(said));
                        });
                        Ok(())
                    }
                    Cmd::VoiceCancel(ids) => {
                        for id in ids {
                            if let Some(run) = voice_runs.remove(&id) { run.abort(); }
                        }
                        Ok(())
                    }
                    Cmd::Summarize(t) => {
                        tokio::spawn(async move {
                            let ops = Ops::new(e);
                            let result = ops.summarise(t.as_str(), None).await
                                .map(|v| v["summary"].as_str().unwrap_or("").to_owned());
                            o.send(Update::Summary { thread: t, result });
                        });
                        Ok(())
                    }
                    Cmd::AiDraft(t) => {
                        tokio::spawn(async move {
                            let ops = Ops::new(e);
                            let result = ops.draft(t.as_str(), None, None).await
                                .map(|v| v["draft"].as_str().unwrap_or("").to_owned());
                            o.send(Update::Draft { thread: t, result });
                        });
                        Ok(())
                    }
                    Cmd::CatchUp => {
                        tokio::spawn(async move {
                            let ops = Ops::new(e);
                            let result = ops.ask("What came in that I haven't read yet? Answer in two or three short sentences.", None).await
                                .map(|v| v["answer"].as_str().unwrap_or("").to_owned());
                            o.send(Update::CatchUp(result));
                        });
                        Ok(())
                    }
                    Cmd::Login(channel, variant) => {
                        if let Some(h) = login.take() { h.abort(); }
                        crate::backend::note_added(channel, variant);
                        match e.login(channel, variant) {
                            Ok(flow) => {
                                let (itx, irx) = unbounded_channel();
                                *login_input.lock().await = Some(itx);
                                login = Some(tokio::spawn(drive(flow, None, irx, o)));
                                Ok(())
                            }
                            Err(x) => { o.send(Update::Login(LoginStep::Failed { reason: x.to_string() })); Ok(()) }
                        }
                    }
                    Cmd::LoginKey(provider, key) => {
                        if let Some(h) = login.take() { h.abort(); }
                        match e.login(Channel::Ai, Some(provider)) {
                            Ok(flow) => {
                                let (itx, irx) = unbounded_channel();
                                *login_input.lock().await = Some(itx);
                                login = Some(tokio::spawn(drive(flow, Some(key), irx, o)));
                                Ok(())
                            }
                            Err(x) => { o.send(Update::Login(LoginStep::Failed { reason: x.to_string() })); Ok(()) }
                        }
                    }
                    Cmd::LoginSecret(text) => {
                        if let Some(tx) = login_input.lock().await.as_ref() { let _ = tx.send(LoginInput::Secret(text)); }
                        Ok(())
                    }
                    Cmd::CancelLogin => {
                        if let Some(tx) = login_input.lock().await.take() { let _ = tx.send(LoginInput::Cancel); }
                        if let Some(h) = login.take() { h.abort(); }
                        Ok(())
                    }
                    Cmd::Remove(a) => {
                        let r = e.remove_account(&a, true).await.map_err(err);
                        crate::backend::note_removed(&a);
                        r
                    }
                    Cmd::Restart(a) => { e.stop_account(&a); e.start_account(&a); Ok(()) }
                };
                if let Err(x) = r {
                    out.send(Update::Error(x));
                }
            }
        }
    }
}

/// Walks one sign-in to its end, sending each step to the window. A key given up front
/// answers the first secret the sign-in asks for.
/// `signing-in` in the data folder while a sign-in is open, holding this process's id. Tools that
/// restart the app (the local rebuild watcher) wait while it's there. Removed when the sign-in
/// ends, fails, is cancelled or aborted, since the guard drops with the sign-in's task.
struct SigningIn(std::path::PathBuf);

impl SigningIn {
    fn start() -> SigningIn {
        let path = crate::backend::data_dir().join("signing-in");
        let _ = std::fs::write(&path, std::process::id().to_string());
        SigningIn(path)
    }
}

impl Drop for SigningIn {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

async fn drive(mut flow: LoginFlow, key: Option<String>, mut input: UnboundedReceiver<LoginInput>, out: Out) {
    let _busy = SigningIn::start();
    // A key handed over up front (pasted into the composer) answers before anything is asked.
    let mut answer: Option<LoginInput> = key.map(LoginInput::Secret);
    // Opened by the first step that needs a web page; kept for the rest of this sign-in.
    let mut web: Option<(shhh_sync::web_window::WebWindow, String)> = None;
    // A session picked up from the person's browser, set in the window if a later step needs it.
    let mut picked: Vec<(String, String, String)> = Vec::new();
    loop {
        let step = flow.next(answer.take()).await;
        if let LoginStep::WebSignIn { url, cookies, extract_js, local_storage, visible } = &step {
            out.send(Update::Login(step.clone()));
            // Cookies come from the person's own browser, where they're likely signed in;
            // open the page there and wait. The built-in window is the fallback when their
            // browsers can't be read.
            if !cookies.is_empty() {
                let cookies_wanted = cookies.clone();
                match shhh_sync::browser_sign_in::sign_in(&crate::backend::data_dir(), url, cookies, |_| {}).await {
                    Ok(shhh_sync::browser_sign_in::Outcome::Found { browser, cookies }) => {
                        tracing::info!(%browser, "picked up a browser session");
                        for (name, value) in &cookies {
                            let base = name.trim_end_matches(|c: char| c.is_ascii_digit() || c == '.');
                            if let Some(w) = cookies_wanted.iter().find(|w| w.name == *name || w.name.trim_end_matches('*') == base) {
                                picked.push((name.clone(), value.clone(), w.domain.clone()));
                            }
                        }
                        answer = Some(LoginInput::Cookies(cookies));
                        continue;
                    }
                    Ok(shhh_sync::browser_sign_in::Outcome::Unavailable) => {}
                    Err(reason) => {
                        out.send(Update::Login(LoginStep::Failed { reason }));
                        return;
                    }
                }
            } else if !local_storage.is_empty() {
                // A local-storage token (Discord). Read it from the person's own browser
                // WITHOUT opening a tab: Discord erases the token from localStorage while a
                // tab is open, so they close the tab and Shhh picks the session straight up.
                // The built-in window is only a last resort, when no browser can be read.
                match shhh_sync::browser_sign_in::pick_up_storage(&crate::backend::data_dir(), url, local_storage).await {
                    Ok(shhh_sync::browser_sign_in::Outcome::Found { browser, cookies }) => {
                        tracing::info!(%browser, "picked up a Discord session from the browser");
                        answer = Some(LoginInput::Cookies(cookies));
                        continue;
                    }
                    Ok(shhh_sync::browser_sign_in::Outcome::Unavailable) => {
                        out.send(Update::Login(LoginStep::WebSignIn {
                            url: url.clone(),
                            cookies: cookies.clone(),
                            extract_js: extract_js.clone(),
                            local_storage: Vec::new(),
                            visible: *visible,
                        }));
                    }
                    Err(reason) => {
                        out.send(Update::Login(LoginStep::Failed { reason }));
                        return;
                    }
                }
            }
            if web.is_none() {
                let prof = format!("acct-{}", shhh_core::local_id());
                match shhh_sync::web_window::WebWindow::open_profile(&prof) {
                    Ok(mut w) => {
                        w.set_session(std::mem::take(&mut picked));
                        web = Some((w, prof));
                    }
                    Err(reason) => {
                        out.send(Update::Login(LoginStep::Failed { reason }));
                        return;
                    }
                }
            }
            let (w, prof) = web.as_mut().expect("opened");
            match w.ask(&shhh_sync::browser_sign_in::sign_in_title(url), url, cookies, extract_js.as_deref(), *visible).await {
                Ok(mut map) => {
                    map.insert("__shhh_profile".into(), prof.clone());
                    answer = Some(LoginInput::Cookies(map));
                }
                Err(reason) => {
                    tracing::warn!(%url, %reason, "sign-in window failed");
                    out.send(Update::Login(LoginStep::Failed { reason }));
                    return;
                }
            }
            continue;
        }
        if let LoginStep::Failed { reason } = &step {
            tracing::warn!(%reason, "sign-in flow failed");
        }
        let waits = matches!(step, LoginStep::AskSecret { .. });
        let done = matches!(step, LoginStep::Done(_) | LoginStep::Failed { .. });
        out.send(Update::Login(step));
        if done {
            return;
        }
        if waits {
            match input.recv().await {
                Some(i) => answer = Some(i),
                None => return,
            }
        }
    }
}

/// Generates a PNG poster thumbnail for a video using macOS QuickLook (`qlmanage -t`).
fn video_thumbnail(bytes: &[u8], name: &str) -> Option<Vec<u8>> {
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (bytes, name);
        None
    }
    #[cfg(target_os = "macos")]
    {
        let tmp = std::env::temp_dir().join(format!("shhh-thumb-{}", shhh_core::local_id()));
        std::fs::create_dir_all(&tmp).ok()?;
        let safe: String = name
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') { c } else { '_' })
            .collect();
        let fname = if safe.is_empty() { "video.mp4".to_owned() } else { safe };
        let vid_path = tmp.join(&fname);
        std::fs::write(&vid_path, bytes).ok()?;
        let _ = std::process::Command::new("/usr/bin/qlmanage")
            .args(["-t", "-s", "640", "-o"])
            .arg(&tmp)
            .arg(&vid_path)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status();
        let thumb_path = tmp.join(format!("{fname}.png"));
        let out = std::fs::read(&thumb_path).ok();
        let _ = std::fs::remove_dir_all(&tmp);
        out
    }
}

/// Saves downloaded attachment bytes into a cache folder with its real filename and opens it.
fn save_and_open(remote: &str, name: &str, bytes: &[u8]) -> Result<(), String> {
    let base = std::env::var_os("HOME")
        .map(|h| std::path::PathBuf::from(h).join("Library/Caches/Shhh/attachments"))
        .unwrap_or_else(|| std::env::temp_dir().join("shhh-attachments"));
    std::fs::create_dir_all(&base).map_err(|e| format!("Couldn't create cache folder: {e}"))?;
    let mut hash: u64 = 14695981039346656037;
    for b in remote.as_bytes() {
        hash ^= *b as u64;
        hash = hash.wrapping_mul(1099511628211);
    }
    let safe: String = name
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | ' ') { c } else { '_' })
        .collect();
    let fname = if safe.trim().is_empty() { "attachment".to_owned() } else { safe.trim().to_owned() };
    let dest = base.join(format!("{hash:016x}-{fname}"));
    std::fs::write(&dest, bytes).map_err(|e| format!("Couldn't save {fname}: {e}"))?;
    open_local_file(&dest)
}

fn open_local_file(path: &std::path::Path) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    let status = std::process::Command::new("/usr/bin/open").arg(path).status();
    #[cfg(not(target_os = "macos"))]
    let status = std::process::Command::new("xdg-open").arg(path).status();
    match status {
        Ok(s) if s.success() => Ok(()),
        Ok(s) => Err(format!("Couldn't open file (exit {})", s.code().unwrap_or(-1))),
        Err(e) => Err(format!("Couldn't open file: {e}")),
    }
}

/// Opens the native macOS file picker (`choose file with multiple selections allowed`).
fn pick_files_native() -> Vec<shhh_core::connector::OutgoingAttachment> {
    #[cfg(not(target_os = "macos"))]
    {
        Vec::new()
    }
    #[cfg(target_os = "macos")]
    {
        let script = r#"
set chosen to choose file with prompt "Attach images, videos, or files" with multiple selections allowed
set out to ""
repeat with f in chosen
    set out to out & (POSIX path of f) & linefeed
end repeat
return out
"#;
        let Ok(output) = std::process::Command::new("/usr/bin/osascript")
            .arg("-e")
            .arg(script)
            .output()
        else {
            return Vec::new();
        };
        if !output.status.success() {
            return Vec::new();
        }
        String::from_utf8_lossy(&output.stdout)
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .map(|p| {
                let path = std::path::Path::new(p);
                let name = path
                    .file_name()
                    .and_then(|s| s.to_str())
                    .unwrap_or("file")
                    .to_owned();
                let mime = crate::model::guess_mime(&name).to_owned();
                shhh_core::connector::OutgoingAttachment { name, mime, path: p.to_owned() }
            })
            .collect()
    }
}
