//! The sync engine: the only thing that writes to the store.
//!
//! * Each account's [`Connector`] runs on its own task under a supervisor that restarts it with
//!   exponential backoff and records why in the account's state.
//! * Every connector sends [`Envelope`]s into one bounded channel. A single writer thread drains
//!   it, applies events in batches (one transaction every few milliseconds), and publishes what
//!   changed as [`Changes`], which the UI turns into a redraw of only those rows.
//! * Sends go through the outbox: the composer writes a pending message at once, the outbox task
//!   hands it to the connector, and the reply marks it sent or failed.
//! * Signing in runs a connector's [`Login`] through a [`LoginFlow`] that, when it finishes,
//!   saves the secret in the keychain, the account in the store, and starts the connector.
//!
//! The UI never waits on any of this: it reads the store through [`EngineHandle::query`].

#![forbid(unsafe_code)]

pub mod browser_sign_in;
pub mod oauth;
pub mod thread_tools;
pub mod web_window;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

use shhh_core::connector::{Connector, ConnectorError, ConnectorInit, EventSink, Outgoing};
use shhh_core::event::{Envelope, Event};
use shhh_core::login::{Login, LoginInput, LoginStep, NewAccount};
use shhh_core::model::{Account, AccountId, AccountState, MessageId};
use shhh_core::secrets::SecretStore;
use shhh_core::{Channel, ThreadId};
pub use shhh_store::{Changes, InboxQuery, Store, StoreError};
use tokio::sync::{Notify, broadcast, mpsc, oneshot};
use tokio::task::JoinHandle;

/// Builds connectors and sign-in flows for one channel. The app registers one per network.
pub trait ConnectorFactory: Send + Sync {
    fn channel(&self) -> Channel;

    fn build(&self, init: ConnectorInit)
    -> std::result::Result<Arc<dyn Connector>, ConnectorError>;

    /// Starts adding an account. `variant` picks among flavours of one channel (the AI
    /// provider: `claude`, `openai`, `gemini`).
    fn login(&self, variant: Option<&str>) -> Box<dyn Login>;

    /// Whether the account can't start without its keychain entry. Only test networks say no.
    fn needs_secret(&self) -> bool {
        true
    }

    /// The same, for one account: some accounts of a channel have nothing to sign in to.
    fn needs_secret_for(&self, _account: &AccountId) -> bool {
        self.needs_secret()
    }

    /// Whether a message may wait in the outbox for the account to connect. Networks whose
    /// connector never retries a send ([`Connector::retries_sends`]) say no: their sends fail
    /// right away when the account isn't connected, rather than going out later by surprise.
    fn queues_sends(&self) -> bool {
        true
    }
}

#[derive(Default, Clone)]
pub struct Registry(HashMap<Channel, Arc<dyn ConnectorFactory>>);

impl Registry {
    pub fn new() -> Self {
        Registry::default()
    }

    pub fn with(mut self, factory: impl ConnectorFactory + 'static) -> Self {
        self.0.insert(factory.channel(), Arc::new(factory));
        self
    }

    pub fn get(&self, channel: Channel) -> Option<Arc<dyn ConnectorFactory>> {
        self.0.get(&channel).cloned()
    }

    pub fn channels(&self) -> Vec<Channel> {
        let mut c: Vec<_> = self.0.keys().copied().collect();
        c.sort();
        c
    }
}

pub struct EngineConfig {
    /// The database file; `blobs/` goes beside it.
    pub db_path: PathBuf,
    pub secrets: Arc<dyn SecretStore>,
    pub registry: Registry,
    /// Encrypt the database with a key kept in `secrets` (generated on first launch).
    pub encrypt: bool,
    /// Start every saved account's connector right away.
    pub autostart: bool,
}

#[derive(Debug, thiserror::Error)]
pub enum EngineError {
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error("keychain: {0}")]
    Secrets(String),
    #[error("no connector for {0:?}")]
    NoConnector(Channel),
    #[error("{0}")]
    Connector(#[from] ConnectorError),
    #[error("the engine has stopped")]
    Stopped,
}

pub type Result<T> = std::result::Result<T, EngineError>;

/// Where the database key lives in the secret store.
pub const DB_KEY_ID: &str = "shhh:database";

type Job = Box<dyn FnOnce(&mut Store) -> Changes + Send>;

struct Running {
    connector: Option<Arc<dyn Connector>>,
    task: JoinHandle<()>,
}

struct Inner {
    jobs: mpsc::UnboundedSender<Job>,
    /// Asks the writer to finish what's queued and close the database ([`EngineHandle::close`]).
    stop: mpsc::Sender<oneshot::Sender<()>>,
    events: mpsc::Sender<Envelope>,
    reader: Mutex<Store>,
    changes: broadcast::Sender<Arc<Changes>>,
    running: RwLock<HashMap<AccountId, Running>>,
    registry: Registry,
    secrets: Arc<dyn SecretStore>,
    outbox_wake: Notify,
    background: Mutex<Vec<JoinHandle<()>>>,
    /// This process started every saved account, so the states in the store are its own.
    autostart: bool,
}

/// A cheap, cloneable handle to the running engine.
#[derive(Clone)]
pub struct EngineHandle {
    inner: Arc<Inner>,
}

pub struct Engine;

impl Engine {
    /// Opens the store and starts the writer, the outbox, and (with `autostart`) every saved
    /// account. Call from inside a Tokio runtime.
    pub async fn start(cfg: EngineConfig) -> Result<EngineHandle> {
        let secrets = cfg.secrets.clone();
        let key = if cfg.encrypt {
            Some(blocking(move || database_key(&*secrets)).await?)
        } else {
            None
        };
        let path = cfg.db_path.clone();
        let key2 = key.clone();
        let (writer, reader) = blocking(move || -> Result<(Store, Store)> {
            let w = Store::open(&path, key2.as_deref())?;
            w.requeue_in_flight()?;
            let r = Store::open(&path, key2.as_deref())?;
            Ok((w, r))
        })
        .await?;

        let (jobs_tx, jobs_rx) = mpsc::unbounded_channel::<Job>();
        let (stop_tx, stop_rx) = mpsc::channel::<oneshot::Sender<()>>(1);
        let (events_tx, events_rx) = mpsc::channel::<Envelope>(4096);
        let (changes_tx, _) = broadcast::channel(256);
        let inner = Arc::new(Inner {
            jobs: jobs_tx,
            stop: stop_tx,
            events: events_tx,
            reader: Mutex::new(reader),
            changes: changes_tx,
            running: RwLock::new(HashMap::new()),
            registry: cfg.registry,
            secrets: cfg.secrets,
            outbox_wake: Notify::new(),
            background: Mutex::new(Vec::new()),
            autostart: cfg.autostart,
        });
        let handle = EngineHandle { inner };

        let rt = tokio::runtime::Handle::current();
        let weak = Arc::downgrade(&handle.inner);
        std::thread::Builder::new()
            .name("shhh-writer".into())
            .spawn(move || writer_loop(rt, writer, jobs_rx, events_rx, stop_rx, weak))
            .map_err(|e| EngineError::Secrets(e.to_string()))?;

        let outbox = tokio::spawn(outbox_loop(Arc::downgrade(&handle.inner)));
        handle.inner.background.lock().unwrap().push(outbox);

        // Statuses from the last run are stale until each connector says otherwise. Only the
        // process that runs the accounts resets them: a reader (shhh-cli status, while the app is
        // open) would otherwise overwrite the app's live states in the shared database.
        let accounts = handle.accounts().await?;
        if cfg.autostart {
            for a in &accounts {
                if !matches!(a.state, AccountState::NeedsSignIn(_)) {
                    handle.set_state(&a.id, AccountState::Offline).await?;
                }
            }
        }
        if cfg.autostart {
            for a in accounts {
                handle.start_account(&a.id);
            }
        }
        Ok(handle)
    }
}

fn database_key(secrets: &dyn SecretStore) -> Result<Vec<u8>> {
    if let Some(k) = secrets.get(DB_KEY_ID).map_err(EngineError::Secrets)? {
        return Ok(k);
    }
    use rand::RngCore;
    let mut key = vec![0u8; 32];
    rand::rngs::OsRng.fill_bytes(&mut key);
    secrets.put(DB_KEY_ID, &key).map_err(EngineError::Secrets)?;
    Ok(key)
}

async fn blocking<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> T {
    tokio::task::spawn_blocking(f)
        .await
        .expect("blocking task panicked")
}

/// The single writer. Runs on its own thread so SQLite never blocks an async worker.
fn writer_loop(
    rt: tokio::runtime::Handle,
    mut store: Store,
    mut jobs: mpsc::UnboundedReceiver<Job>,
    mut events: mpsc::Receiver<Envelope>,
    mut stop: mpsc::Receiver<oneshot::Sender<()>>,
    inner: std::sync::Weak<Inner>,
) {
    enum Next {
        Job(Job),
        Events(Vec<Envelope>),
        /// Nothing is queued and the engine is closing: close the database, then say so.
        Stop(oneshot::Sender<()>),
        Done,
    }
    const MAX_BATCH: usize = 1000;
    // Each account's last state from its connector, so a repeat isn't stored or logged again.
    let mut states: HashMap<AccountId, AccountState> = HashMap::new();
    loop {
        let next = rt.block_on(async {
            tokio::select! {
                biased;
                j = jobs.recv() => j.map_or(Next::Done, Next::Job),
                e = events.recv() => match e {
                    None => Next::Done,
                    Some(first) => {
                        let mut batch = vec![first];
                        // Gather what arrives in the next few milliseconds into one transaction.
                        let deadline = tokio::time::Instant::now() + Duration::from_millis(8);
                        while batch.len() < MAX_BATCH {
                            match tokio::time::timeout_at(deadline, events.recv()).await {
                                Ok(Some(e)) => batch.push(e),
                                _ => break,
                            }
                        }
                        Next::Events(batch)
                    }
                },
                // Last, so everything already queued is written first.
                Some(done) = stop.recv() => Next::Stop(done),
            }
        });
        let changes = match next {
            Next::Done => return,
            Next::Stop(done) => {
                drop(store);
                let _ = done.send(());
                return;
            }
            Next::Job(job) => {
                let c = job(&mut store);
                // A job may have set the state itself (add, sign out, restart): forget ours.
                for a in &c.accounts {
                    states.remove(a);
                }
                c
            }
            Next::Events(mut batch) => {
                drop_repeated_states(&mut states, &mut batch);
                for env in &batch {
                    if let Event::Account { state } = &env.event {
                        tracing::info!(account = %env.account, state = state.key(), detail = state.detail().unwrap_or(""), "account state");
                    }
                }
                match store.apply(&batch) {
                    Ok(c) => c,
                    Err(e) => {
                        tracing::error!(error = %e, n = batch.len(), "applying events failed");
                        // Retry one by one so one bad event doesn't drop a whole batch.
                        let mut all = Changes::default();
                        for env in batch {
                            match store.apply(std::slice::from_ref(&env)) {
                                Ok(c) => all.merge(c),
                                // Never log the event itself: it can hold message text or a secret.
                                Err(e) => {
                                    tracing::error!(error = %e, account = %env.account, kind = event_kind(&env.event), "dropped event")
                                }
                            }
                        }
                        all
                    }
                }
            }
        };
        let Some(inner) = inner.upgrade() else { return };
        publish(&inner, changes);
    }
}

fn event_kind(e: &Event) -> &'static str {
    match e {
        Event::Account { .. } => "account",
        Event::Profile { .. } => "profile",
        Event::Thread(_) => "thread",
        Event::ThreadGone { .. } => "thread_gone",
        Event::Message(_) => "message",
        Event::MessageGone { .. } => "message_gone",
        Event::Read { .. } => "read",
        Event::Typing { .. } => "typing",
        Event::Cursor { .. } => "cursor",
        Event::Secret { .. } => "secret",
        Event::Places { .. } => "places",
    }
}

fn publish(inner: &Inner, mut changes: Changes) {
    for (account, secret) in std::mem::take(&mut changes.secrets) {
        if let Err(e) = inner.secrets.put(account.as_str(), &secret) {
            tracing::error!(%account, error = %e, "couldn't save a refreshed secret");
        }
    }
    if !changes.accounts.is_empty() {
        inner.outbox_wake.notify_one();
    }
    if !changes.is_empty() || !changes.fresh.is_empty() {
        let _ = inner.changes.send(Arc::new(changes));
    }
}

impl EngineHandle {
    /// Runs `f` on the writer thread and returns its result.
    async fn write<T: Send + 'static>(
        &self,
        f: impl FnOnce(&mut Store) -> (T, Changes) + Send + 'static,
    ) -> Result<T> {
        let (tx, rx) = oneshot::channel();
        self.inner
            .jobs
            .send(Box::new(move |s: &mut Store| {
                let (out, changes) = f(s);
                let _ = tx.send(out);
                changes
            }))
            .map_err(|_| EngineError::Stopped)?;
        rx.await.map_err(|_| EngineError::Stopped)
    }

    /// Reads the store off the async workers. Readers never block the writer (WAL).
    pub async fn query<T: Send + 'static>(
        &self,
        f: impl FnOnce(&Store) -> T + Send + 'static,
    ) -> T {
        let inner = self.inner.clone();
        blocking(move || f(&inner.reader.lock().unwrap())).await
    }

    /// Every batch of changes, as it commits. Slow receivers skip ahead (`Lagged`): re-read.
    /// Whether this engine started every saved account (so the stored states are its own),
    /// rather than only reading the database another process may be running.
    pub fn runs_accounts(&self) -> bool {
        self.inner.autostart
    }

    pub fn subscribe(&self) -> broadcast::Receiver<Arc<Changes>> {
        self.inner.changes.subscribe()
    }

    pub fn registry(&self) -> &Registry {
        &self.inner.registry
    }

    pub async fn accounts(&self) -> Result<Vec<Account>> {
        Ok(self.query(|s| s.accounts()).await?)
    }

    async fn set_state(&self, id: &AccountId, state: AccountState) -> Result<()> {
        let id = id.clone();
        self.write(move |s| {
            let r = s.set_account_state(&id, &state);
            let mut ch = Changes::default();
            ch.accounts.insert(id);
            (r, ch)
        })
        .await??;
        Ok(())
    }

    /// Writes events as if a connector had sent them (backfill results, tests, imports).
    /// Applies events as if `account`'s connector had sent them, and returns once they're
    /// stored (backfill pages, test tools).
    pub async fn ingest(&self, account: &AccountId, events: Vec<Event>) -> Result<()> {
        let batch: Vec<Envelope> = events
            .into_iter()
            .map(|event| Envelope { account: account.clone(), event })
            .collect();
        self.write(move |s| match s.apply(&batch) {
            Ok(ch) => (Ok(()), ch),
            Err(e) => (Err(e), Changes::default()),
        })
        .await??;
        Ok(())
    }

    // ---- accounts ------------------------------------------------------------------------

    /// Starts a sign-in for a new account (or to sign an existing one in again).
    pub fn login(&self, channel: Channel, variant: Option<&str>) -> Result<LoginFlow> {
        let factory = self
            .inner
            .registry
            .get(channel)
            .ok_or(EngineError::NoConnector(channel))?;
        Ok(LoginFlow {
            inner: factory.login(variant),
            engine: self.clone(),
            finished: false,
        })
    }

    /// Saves a signed-in account and starts its connector.
    pub async fn add_account(&self, new: NewAccount) -> Result<Account> {
        let id = AccountId::new(new.channel, &new.who);
        let secrets = self.inner.secrets.clone();
        let (key, secret) = (id.0.clone(), new.secret.clone());
        blocking(move || secrets.put(&key, &secret))
            .await
            .map_err(EngineError::Secrets)?;
        let account = Account {
            id: id.clone(),
            channel: new.channel,
            label: new.label,
            handle: new.handle,
            state: AccountState::Connecting,
        };
        let a = account.clone();
        self.write(move |s| {
            let r = s.upsert_account(&a);
            let mut ch = Changes::default();
            ch.accounts.insert(a.id.clone());
            (r, ch)
        })
        .await??;
        self.stop_account(&id);
        self.start_account(&id);
        Ok(account)
    }

    /// Signs out: stops the connector, forgets the secret, and either deletes the account's
    /// threads and messages or keeps them readable offline.
    pub async fn remove_account(&self, id: &AccountId, delete_data: bool) -> Result<()> {
        if let Some(c) = self.connector(id) {
            let _ = c.sign_out().await;
        }
        self.stop_account(id);
        let secrets = self.inner.secrets.clone();
        let key = id.0.clone();
        blocking(move || secrets.delete(&key))
            .await
            .map_err(EngineError::Secrets)?;
        let id = id.clone();
        self.write(move |s| {
            let r = if delete_data {
                s.remove_account(&id)
            } else {
                s.set_account_state(&id, &AccountState::NeedsSignIn("Signed out".into()))
            };
            let mut ch = Changes::default();
            ch.accounts.insert(id);
            (r, ch)
        })
        .await??;
        Ok(())
    }

    /// Starts (or restarts) an account's connector under the supervisor.
    pub fn start_account(&self, id: &AccountId) {
        let Some(channel) = id.channel() else { return };
        let Some(factory) = self.inner.registry.get(channel) else {
            tracing::warn!(%id, "no connector registered for this account's channel");
            return;
        };
        self.stop_account(id);
        let task = tokio::spawn(supervise(Arc::downgrade(&self.inner), id.clone(), factory));
        self.inner.running.write().unwrap().insert(
            id.clone(),
            Running {
                connector: None,
                task,
            },
        );
    }

    pub fn stop_account(&self, id: &AccountId) {
        if let Some(r) = self.inner.running.write().unwrap().remove(id) {
            r.task.abort();
        }
    }

    fn connector(&self, id: &AccountId) -> Option<Arc<dyn Connector>> {
        self.inner
            .running
            .read()
            .unwrap()
            .get(id)
            .and_then(|r| r.connector.clone())
    }

    /// An account's saved secret, for helpers outside a connector (the AI layer reuses an AI
    /// account's key). Never log it.
    pub async fn secret(&self, id: &AccountId) -> Result<Option<Vec<u8>>> {
        let secrets = self.inner.secrets.clone();
        let key = id.0.clone();
        blocking(move || secrets.get(&key))
            .await
            .map_err(EngineError::Secrets)
    }

    /// Saves a secret that belongs to no account (a plugin's own sign-in, such as Google
    /// Home's), under `key` in the same keychain. Never log it.
    pub async fn save_secret(&self, key: &str, secret: Vec<u8>) -> Result<()> {
        let secrets = self.inner.secrets.clone();
        let key = key.to_owned();
        blocking(move || secrets.put(&key, &secret))
            .await
            .map_err(EngineError::Secrets)
    }

    /// Forgets a secret saved with [`Self::save_secret`].
    pub async fn forget_secret(&self, key: &str) -> Result<()> {
        let secrets = self.inner.secrets.clone();
        let key = key.to_owned();
        blocking(move || secrets.delete(&key))
            .await
            .map_err(EngineError::Secrets)
    }

    // ---- messages ------------------------------------------------------------------------

    /// Starts a thread that lives only here until its first message (a new AI chat).
    pub async fn start_thread(
        &self,
        account: &AccountId,
        kind: shhh_core::ThreadKind,
        title: &str,
    ) -> Result<ThreadId> {
        self.start(account, shhh_core::local_id(), kind, title, Vec::new()).await
    }

    /// Starts a conversation with `to` (email addresses, phone numbers) that the network
    /// doesn't have yet. The first send creates it there, and the thread moves to the
    /// network's id ([`Changes::moved`]).
    pub async fn start_conversation(&self, account: &AccountId, to: &[String]) -> Result<ThreadId> {
        self.start_conversation_titled(account, to, None).await
    }

    /// [`start_conversation`](Self::start_conversation) with a title of its own (a new email's
    /// subject) instead of the people's names.
    pub async fn start_conversation_titled(&self, account: &AccountId, to: &[String], title: Option<&str>) -> Result<ThreadId> {
        let kind = match account.channel() {
            Some(Channel::Email) => shhh_core::ThreadKind::EmailThread,
            _ if to.len() > 1 => shhh_core::ThreadKind::Group,
            _ => shhh_core::ThreadKind::Direct,
        };
        let people = to
            .iter()
            .map(|t| shhh_core::Participant { remote_id: t.clone(), name: t.clone(), handle: Some(t.clone()), ..Default::default() })
            .collect();
        let title = match title.map(str::trim).filter(|t| !t.is_empty()) {
            Some(t) => t.to_owned(),
            None => to.join(", "),
        };
        self.start(account, shhh_core::new_thread_id(), kind, &title, people).await
    }

    /// The conversation for a server channel (`remote`, from [`shhh_core::Place`]), made
    /// here the first time it's picked. It stays out of the inbox until something arrives.
    pub async fn open_channel(&self, account: &AccountId, remote: &str, title: &str, subtitle: &str) -> Result<ThreadId> {
        let id = ThreadId::scoped(account, remote);
        let env = Envelope {
            account: account.clone(),
            event: Event::Thread(shhh_core::ThreadUpsert {
                remote_id: remote.to_owned(),
                kind: shhh_core::ThreadKind::Channel,
                title: Some(title.to_owned()),
                subtitle: Some(subtitle.to_owned()),
                ..Default::default()
            }),
        };
        self.write(move |s| match s.apply(std::slice::from_ref(&env)) {
            Ok(ch) => (Ok(()), ch),
            Err(e) => (Err(e), Changes::default()),
        })
        .await??;
        Ok(id)
    }

    async fn start(
        &self,
        account: &AccountId,
        remote: String,
        kind: shhh_core::ThreadKind,
        title: &str,
        participants: Vec<shhh_core::Participant>,
    ) -> Result<ThreadId> {
        let id = ThreadId::scoped(account, &remote);
        let t = title.to_owned();
        let env = Envelope {
            account: account.clone(),
            event: Event::Thread(shhh_core::ThreadUpsert {
                remote_id: remote,
                kind,
                title: Some(t),
                participants,
                last_activity: Some(shhh_core::now_unix()),
                ..Default::default()
            }),
        };
        self.write(move |s| match s.apply(std::slice::from_ref(&env)) {
            Ok(ch) => (Ok(()), ch),
            Err(e) => (Err(e), Changes::default()),
        })
        .await??;
        Ok(id)
    }

    /// Removes a thread with no messages and no draft (a conversation started and left).
    pub async fn drop_if_unused(&self, id: &ThreadId) -> Result<bool> {
        let Some((account, remote)) = id.split() else { return Ok(false) };
        let (id, remote) = (id.clone(), remote.to_owned());
        let r = self
            .write(move |s| {
                let unused = s.messages(&id, None, 1).map(|m| m.is_empty()).unwrap_or(false)
                    && s.draft(&id).ok().flatten().is_none_or(|(d, _)| d.trim().is_empty());
                if !unused {
                    return (Ok(false), Changes::default());
                }
                let env = Envelope { account, event: Event::ThreadGone { thread: remote } };
                match s.apply(std::slice::from_ref(&env)) {
                    Ok(ch) => (Ok(true), ch),
                    Err(e) => (Err(e), Changes::default()),
                }
            })
            .await??;
        Ok(r)
    }

    /// Queues a message. It shows at once as pending; the outbox sends it.
    pub async fn send(
        &self,
        thread: &ThreadId,
        body: &str,
        reply_to: Option<&str>,
    ) -> Result<MessageId> {
        self.send_with_attachments(thread, body, reply_to, Vec::new()).await
    }

    /// Queues a message with optional local file attachments.
    pub async fn send_with_attachments(
        &self,
        thread: &ThreadId,
        body: &str,
        reply_to: Option<&str>,
        attachments: Vec<shhh_core::connector::OutgoingAttachment>,
    ) -> Result<MessageId> {
        let (thread, body, reply_to) =
            (thread.clone(), body.to_owned(), reply_to.map(str::to_owned));
        let id = self
            .write(move |s| {
                let r = s.enqueue_send_with_attachments(&thread, &body, reply_to.as_deref(), &attachments);
                let mut ch = Changes::default();
                ch.threads.insert(thread);
                (r, ch)
            })
            .await??;
        self.inner.outbox_wake.notify_one();
        Ok(id.1)
    }

    /// Queues a message that waits `hold` before it goes out, so [`Self::recall`] can still take
    /// it back.
    pub async fn send_held(&self, thread: &ThreadId, body: &str, hold: Duration) -> Result<()> {
        let (thread, body) = (thread.clone(), body.to_owned());
        self.write(move |s| {
            let r = s.enqueue_send(&thread, &body, None).and_then(|(local, _)| s.hold_send(&local, hold));
            let mut ch = Changes::default();
            ch.threads.insert(thread);
            (r, ch)
        })
        .await??;
        self.inner.outbox_wake.notify_one();
        Ok(())
    }

    /// Takes back the last message queued for `thread`. `None` when it has already gone out.
    pub async fn recall(&self, thread: &ThreadId) -> Result<Option<String>> {
        let thread = thread.clone();
        let taken = self
            .write(move |s| {
                let r = s.recall(&thread);
                let mut ch = Changes::default();
                ch.threads.insert(thread);
                (r, ch)
            })
            .await??;
        Ok(taken)
    }

    /// Keeps a thread away from every AI, or lets it back.
    pub async fn set_private(&self, thread: &ThreadId, private: bool) -> Result<()> {
        self.thread_write(thread, move |s, t| s.set_private(t, private)).await
    }

    /// Keeps what an AI got ready for `message`, the newest in `thread`.
    pub async fn set_prepared(&self, thread: &ThreadId, message: &MessageId, prepared: shhh_core::Prepared) -> Result<()> {
        let message = message.clone();
        self.thread_write(thread, move |s, t| s.set_prepared(t, &message, &prepared)).await
    }

    /// Puts a failed message back in the queue (the retry action on a red message).
    pub async fn retry(&self, local_id: &str) -> Result<()> {
        let local = local_id.to_owned();
        self.write(move |s| {
            let r = s.retry_send(&local);
            let mut ch = Changes::default();
            if let Ok(Some(t)) = &r {
                ch.threads.insert(t.clone());
            }
            (r, ch)
        })
        .await??;
        self.inner.outbox_wake.notify_one();
        Ok(())
    }

    /// Opening a thread: marks it read here and tells the network.
    pub async fn mark_read(&self, thread: &ThreadId) -> Result<()> {
        let t = thread.clone();
        let remote = self
            .write(move |s| {
                let r = s.mark_read(&t);
                let mut ch = Changes::default();
                ch.threads.insert(t);
                (r, ch)
            })
            .await??;
        if let (Some((rthread, rmsg)), Some((account, _))) = (remote, thread.split())
            && let Some(c) = self.connector(&account)
        {
            tokio::spawn(async move {
                if let Err(e) = c.mark_read(&rthread, &rmsg).await {
                    tracing::warn!(error = %e, "mark_read on the network failed");
                }
            });
        }
        Ok(())
    }

    /// Loads one page of older messages from the network (scrolling up). Returns whether more
    /// remain.
    pub async fn backfill(&self, thread: &ThreadId, limit: u32) -> Result<bool> {
        let (account, remote) = thread
            .split()
            .ok_or_else(|| EngineError::Store(StoreError::NotFound(thread.0.clone())))?;
        let remote = remote.to_owned();
        let connector =
            self.connector(&account)
                .ok_or(EngineError::Connector(ConnectorError::Transient(
                    "not connected".into(),
                )))?;
        let t = thread.clone();
        let oldest = self
            .query(move |s| {
                s.messages(&t, None, u32::MAX).ok().and_then(|m| {
                    m.into_iter()
                        .find(|m| !m.remote_id.starts_with("local:"))
                        .map(|m| m.remote_id)
                })
            })
            .await;
        let page = connector
            .backfill(&remote, oldest.as_deref(), limit)
            .await?;
        let events = page
            .messages
            .into_iter()
            .map(|mut m| {
                m.historical = true;
                Event::Message(m)
            })
            .collect();
        self.ingest(&account, events).await?;
        Ok(page.more)
    }

    /// An attachment's bytes: from `blobs/` when already downloaded, else from the network
    /// (then kept).
    pub async fn attachment(&self, thread: &ThreadId, remote: &str) -> Result<Vec<u8>> {
        if let Some(path) = remote.strip_prefix("file:") {
            return std::fs::read(path)
                .map_err(|e| EngineError::Connector(ConnectorError::Fatal(format!("Couldn't read {path}: {e}"))));
        }
        let r = remote.to_owned();
        if let Some(p) = self.query(move |s| s.remote_blob(&r)).await
            && let Ok(b) = std::fs::read(p)
        {
            return Ok(b);
        }
        let (account, _) = thread
            .split()
            .ok_or_else(|| EngineError::Store(StoreError::NotFound(thread.0.clone())))?;
        let connector = self.connector(&account).ok_or(EngineError::Connector(
            ConnectorError::Transient("not connected".into()),
        ))?;
        let bytes = connector.fetch(remote).await.map_err(|e| {
            tracing::warn!(%thread, %remote, error = %e, "attachment fetch failed");
            e
        })?;
        let (r, b) = (remote.to_owned(), bytes.clone());
        let _ = self.query(move |s| s.put_remote_blob(&r, &b)).await;
        Ok(bytes)
    }

    pub async fn set_draft(&self, thread: &ThreadId, body: &str, ai: bool) -> Result<()> {
        let (t, b) = (thread.clone(), body.to_owned());
        self.write(move |s| (s.set_draft(&t, &b, ai), Changes::default()))
            .await??;
        Ok(())
    }

    pub async fn set_pinned(&self, thread: &ThreadId, pinned: bool) -> Result<()> {
        let t = thread.clone();
        self.write(move |s| {
            let r = s.set_pinned(&t, pinned).and_then(|()| if pinned { s.keep(&t) } else { Ok(()) });
            let mut ch = Changes::default();
            ch.threads.insert(t);
            (r, ch)
        })
        .await??;
        Ok(())
    }

    async fn thread_write(
        &self,
        thread: &ThreadId,
        f: impl FnOnce(&Store, &ThreadId) -> std::result::Result<(), StoreError> + Send + 'static,
    ) -> Result<()> {
        let t = thread.clone();
        self.write(move |s| {
            let r = f(s, &t);
            let mut ch = Changes::default();
            ch.threads.insert(t);
            (r, ch)
        })
        .await??;
        Ok(())
    }

    pub async fn set_muted(&self, thread: &ThreadId, muted: bool) -> Result<()> {
        self.thread_write(thread, move |s, t| s.set_muted(t, muted)).await
    }

    /// Archive is local to Shhh for now (the UX spec's default for chat channels).
    pub async fn set_archived(&self, thread: &ThreadId, archived: bool) -> Result<()> {
        self.thread_write(thread, move |s, t| s.set_archived(t, archived)).await
    }

    /// Puts a thread where `triage` says: off until later, or back where undo found it.
    pub async fn set_triage(&self, thread: &ThreadId, triage: shhh_store::Triage) -> Result<()> {
        self.thread_write(thread, move |s, t| s.set_triage(t, triage)).await
    }

    /// Brings back the threads put off until `now` or earlier, and says when the next is due.
    pub async fn return_due(&self, now: u64) -> Result<Option<u64>> {
        let next = self.query(|s| s.next_due()).await?;
        if next.is_none_or(|at| at > now) {
            return Ok(next);
        }
        let next = self
            .write(move |s| {
                let mut ch = Changes::default();
                let r = s.return_due(now).and_then(|back| {
                    ch.threads.extend(back);
                    s.next_due()
                });
                (r, ch)
            })
            .await??;
        Ok(next)
    }

    pub async fn mark_unread(&self, thread: &ThreadId) -> Result<()> {
        self.thread_write(thread, |s, t| s.mark_unread(t)).await
    }

    /// Does `action` to `thread` on its network ([`Connector::act`]). The store catches up when
    /// the network echoes the change back.
    pub async fn act(&self, thread: &ThreadId, action: &shhh_core::Action) -> Result<()> {
        let (account, remote) = thread
            .split()
            .ok_or_else(|| EngineError::Store(StoreError::NotFound(thread.0.clone())))?;
        let connector = self.connector(&account).ok_or(EngineError::Connector(ConnectorError::Transient("not connected".into())))?;
        connector.act(remote, action).await?;
        use shhh_core::Action;
        let dismissed = matches!(action, Action::Archive(true) | Action::Mute(true) | Action::Trash(true) | Action::Spam(true));
        if !dismissed {
            self.thread_write(thread, |s, t| s.keep(t)).await?;
        }
        Ok(())
    }

    /// Deletes a message that failed to send (never one that went out).
    pub async fn discard(&self, local_id: &str) -> Result<()> {
        let local = local_id.to_owned();
        self.write(move |s| {
            let r = s.discard_send(&local);
            let mut ch = Changes::default();
            if let Ok(Some(t)) = &r {
                ch.threads.insert(t.clone());
            }
            (r, ch)
        })
        .await??;
        Ok(())
    }

    /// Stops every connector and background task, lets the writer finish what's already queued,
    /// and closes the database. Call it before a short-lived process (`shhh-cli`) exits, so the
    /// process never ends in the middle of a write.
    pub async fn close(&self) {
        self.shutdown();
        let (done, finished) = oneshot::channel();
        if self.inner.stop.send(done).await.is_ok() {
            let _ = finished.await;
        }
    }

    /// Stops every connector and background task. The writer stops when the last handle goes.
    pub fn shutdown(&self) {
        for (_, r) in self.inner.running.write().unwrap().drain() {
            r.task.abort();
        }
        for t in self.inner.background.lock().unwrap().drain(..) {
            t.abort();
        }
    }
}

/// A sign-in in progress. Drive it like a [`Login`]; when it reaches [`LoginStep::Done`] the
/// account is already saved and connecting.
pub struct LoginFlow {
    inner: Box<dyn Login>,
    engine: EngineHandle,
    finished: bool,
}

impl LoginFlow {
    pub async fn next(&mut self, input: Option<LoginInput>) -> LoginStep {
        if self.finished {
            return LoginStep::Failed {
                reason: "this sign-in already finished".into(),
            };
        }
        let step = self.inner.next(input).await;
        match &step {
            LoginStep::Done(new) => {
                self.finished = true;
                if let Err(e) = self.engine.add_account(new.clone()).await {
                    return LoginStep::Failed {
                        reason: format!("Signed in, but saving the account failed: {e}"),
                    };
                }
            }
            LoginStep::Failed { .. } => self.finished = true,
            _ => {}
        }
        step
    }
}

/// Drops an account state that repeats the last one reported for the same account: the
/// supervisor and a connector (or its helper) both say "connecting" when it starts, and that
/// read in the log as the account connecting twice.
fn drop_repeated_states(last: &mut HashMap<AccountId, AccountState>, batch: &mut Vec<Envelope>) {
    batch.retain(|env| match &env.event {
        Event::Account { state } => last.insert(env.account.clone(), state.clone()).as_ref() != Some(state),
        _ => true,
    });
}

/// Keeps one account's connector running.
async fn supervise(
    inner: std::sync::Weak<Inner>,
    account: AccountId,
    factory: Arc<dyn ConnectorFactory>,
) {
    let mut backoff = Duration::from_secs(1);
    loop {
        let Some(strong) = inner.upgrade() else {
            return;
        };
        let sink = EventSink::new(account.clone(), strong.events.clone());
        let emit_state = |state: AccountState| {
            let sink = sink.clone();
            async move {
                let _ = sink.emit(Event::Account { state }).await;
            }
        };

        let secrets = strong.secrets.clone();
        let key = account.0.clone();
        let secret = match blocking(move || secrets.get(&key)).await {
            Ok(Some(s)) => s,
            Ok(None) if !factory.needs_secret_for(&account) => Vec::new(),
            Ok(None) => {
                emit_state(AccountState::NeedsSignIn("Sign in again".into())).await;
                return;
            }
            Err(e) => {
                emit_state(AccountState::Degraded(format!("Keychain: {e}"))).await;
                drop(strong);
                tokio::time::sleep(Duration::from_secs(30)).await;
                continue;
            }
        };
        let connector = match factory.build(ConnectorInit {
            account: account.clone(),
            secret,
            sink: sink.clone(),
        }) {
            Ok(c) => c,
            Err(ConnectorError::NeedsSignIn(r)) => {
                emit_state(AccountState::NeedsSignIn(r)).await;
                return;
            }
            Err(e) => {
                emit_state(AccountState::Degraded(e.to_string())).await;
                return;
            }
        };
        if let Some(r) = strong.running.write().unwrap().get_mut(&account) {
            r.connector = Some(connector.clone());
        }
        strong.outbox_wake.notify_one();
        let a = account.clone();
        let cursor = {
            let s = strong.clone();
            blocking(move || s.reader.lock().unwrap().cursor(&a).ok().flatten()).await
        };
        drop(strong);

        emit_state(AccountState::Connecting).await;
        let started = Instant::now();
        let result = connector.run(cursor).await;
        match result {
            Err(ConnectorError::NeedsSignIn(r)) => {
                tracing::warn!(%account, elapsed_s = started.elapsed().as_secs(), reason = %r, "connector needs sign-in");
                emit_state(AccountState::NeedsSignIn(r)).await;
                return;
            }
            Err(ConnectorError::Stopped) => return,
            Err(ConnectorError::Fatal(e)) => {
                tracing::warn!(%account, elapsed_s = started.elapsed().as_secs(), error = %e, "connector failed");
                emit_state(AccountState::Degraded(e)).await;
                backoff = backoff.max(Duration::from_secs(60));
            }
            Err(e) => {
                tracing::info!(%account, elapsed_s = started.elapsed().as_secs(), error = %e, "connector dropped; retrying");
                // A connection that had been up a while and then drops is usually the network
                // coming back from sleep: reconnect quietly; failing again right away shows why.
                let state = if started.elapsed() > Duration::from_secs(120) {
                    AccountState::Connecting
                } else {
                    AccountState::Degraded(e.to_string())
                };
                emit_state(state).await;
            }
            Ok(()) => emit_state(AccountState::Connecting).await,
        }
        if started.elapsed() > Duration::from_secs(120) {
            backoff = Duration::from_secs(1);
        }
        let jitter = Duration::from_millis(rand::random::<u64>() % 1000);
        tokio::time::sleep(backoff + jitter).await;
        backoff = (backoff * 2).min(Duration::from_secs(60));
    }
}

/// Hands queued sends to their connectors.
async fn outbox_loop(inner: std::sync::Weak<Inner>) {
    const MAX_AUTO_ATTEMPTS: u32 = 5;
    loop {
        {
            // Holding the engine while waiting is fine: shutdown aborts this task.
            let Some(strong) = inner.upgrade() else {
                return;
            };
            let engine = EngineHandle { inner: strong };
            // A held message goes out the moment its hold ends.
            let held = engine.query(|s| s.next_held().ok().flatten()).await;
            let most = Duration::from_secs(30);
            let wake = engine.inner.outbox_wake.notified();
            let _ = tokio::time::timeout(held.map_or(most, |h| h.min(most)), wake).await;
        }
        let Some(strong) = inner.upgrade() else {
            return;
        };
        let engine = EngineHandle { inner: strong };
        let Ok(items) = engine
            .write(|s| (s.take_outbox(50), Changes::default()))
            .await
        else {
            return;
        };
        let items = match items {
            Ok(i) => i,
            Err(e) => {
                tracing::error!(error = %e, "reading the outbox failed");
                continue;
            }
        };
        for item in items {
            let Some(connector) = engine.connector(&item.account) else {
                // Not connected. Wait in the queue for the account to come up, unless it can't by
                // itself (signed out) or its network never sends late (Discord).
                let queues = item
                    .account
                    .channel()
                    .and_then(|c| engine.inner.registry.get(c))
                    .is_none_or(|f| f.queues_sends());
                let id = item.account.clone();
                let signed_out = engine
                    .query(move |s| s.account(&id).ok().flatten())
                    .await
                    .is_some_and(|a| matches!(a.state, AccountState::NeedsSignIn(_)));
                let local = item.local_id.clone();
                let thread = item.thread.clone();
                let wait = queues && !signed_out;
                if !wait {
                    tracing::warn!(account = %item.account, thread = %thread, local_id = %local, signed_out, "send failed: account not connected");
                }
                let _ = engine
                    .write(move |s| {
                        let mut ch = Changes::default();
                        if wait {
                            return (s.mark_send_failed(&local, "", true), ch);
                        }
                        let why = if signed_out {
                            "Sign in to this account again, then resend."
                        } else {
                            "The account wasn't connected. Resend once it is."
                        };
                        ch.threads.insert(thread);
                        (s.mark_send_failed(&local, why, false), ch)
                    })
                    .await;
                continue;
            };
            let wants_history = connector.wants_history();
            let thread = item.thread.clone();
            let (history, title, recipients) = engine
                .query(move |s| {
                    let history = if wants_history {
                        s.history(&thread, 40).unwrap_or_default()
                    } else {
                        Vec::new()
                    };
                    let title = s
                        .thread(&thread)
                        .ok()
                        .flatten()
                        .map(|t| t.title)
                        .unwrap_or_default();
                    let recipients = s
                        .participants(&thread)
                        .unwrap_or_default()
                        .into_iter()
                        .filter(|p| !p.is_me)
                        .map(|p| p.remote_id)
                        .collect();
                    (history, title, recipients)
                })
                .await;
            let out = Outgoing {
                local_id: item.local_id.clone(),
                thread: item.remote_thread.clone(),
                body: item.body.clone(),
                reply_to: item.reply_to.clone(),
                history,
                thread_title: title,
                recipients,
                attachments: item.attachments.clone(),
            };
            let result = connector.send(out).await;
            let local = item.local_id.clone();
            let thread = item.thread.clone();
            let retries = connector.retries_sends();
            let attempts = item.attempts + 1;
            let _ = engine
                .write(move |s| {
                    let mut ch = Changes::default();
                    let r = match result {
                        Ok(receipt) => s
                            .mark_sent(&local, receipt.remote_id.as_deref(), receipt.sent_at)
                            .and_then(|_| match &receipt.thread {
                                // The first send of a thread started here made the real one.
                                Some(remote) => s.adopt_thread(&thread, remote).map(|to| {
                                    if let Some(to) = to {
                                        ch.gone.insert(thread.clone());
                                        ch.threads.insert(to.clone());
                                        ch.moved.push((thread.clone(), to));
                                    }
                                }),
                                None => Ok(()),
                            }),
                        Err(ConnectorError::Transient(e))
                            if retries && attempts < MAX_AUTO_ATTEMPTS =>
                        {
                            tracing::warn!(account = %item.account, thread = %thread, local_id = %local, error = %e, attempts, "send failed; will retry");
                            s.mark_send_failed(&local, &e, true).map(|_| ())
                        }
                        Err(e) => {
                            tracing::error!(
                                account = %item.account,
                                thread = %thread,
                                local_id = %local,
                                attachments = item.attachments.len(),
                                error = %e,
                                "send failed permanently"
                            );
                            s.mark_send_failed(&local, &e.to_string(), false).map(|_| ())
                        }
                    };
                    if let Err(e) = r {
                        tracing::error!(error = %e, "recording a send result failed");
                    }
                    ch.threads.insert(thread);
                    ((), ch)
                })
                .await;
        }
    }
}

#[cfg(test)]
mod tests;
