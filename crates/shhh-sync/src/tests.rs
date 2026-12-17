use std::sync::atomic::{AtomicU32, Ordering};

use async_trait::async_trait;
use shhh_core::connector::{Backfill, SendReceipt};
use shhh_core::event::MessageUpsert;
use shhh_core::model::{MessageStatus, Part};
use shhh_core::secrets::MemorySecrets;

use super::*;

struct TestFactory {
    sends: Arc<AtomicU32>,
}

struct TestConnector {
    sink: EventSink,
    secret: Vec<u8>,
    sends: Arc<AtomicU32>,
}

#[async_trait]
impl Connector for TestConnector {
    fn channel(&self) -> Channel {
        Channel::Discord
    }

    async fn run(self: Arc<Self>, cursor: Option<String>) -> std::result::Result<(), ConnectorError> {
        assert_eq!(self.secret, b"token");
        self.sink.emit(Event::Account { state: AccountState::Live }).await?;
        if cursor.is_none() {
            self.sink
                .emit(Event::Message(MessageUpsert {
                    remote_id: "100".into(),
                    thread: "dm1".into(),
                    sender: Some("u1".into()),
                    sender_name: "Grace".into(),
                    sent_at: 1000,
                    parts: vec![Part::text("are you there?")],
                    ..Default::default()
                }))
                .await?;
            self.sink.emit(Event::Cursor { cursor: "c1".into() }).await?;
            self.sink.emit(Event::Secret { secret: b"token".to_vec() }).await?;
        }
        std::future::pending::<()>().await;
        Ok(())
    }

    async fn send(&self, out: Outgoing) -> std::result::Result<SendReceipt, ConnectorError> {
        let n = self.sends.fetch_add(1, Ordering::SeqCst);
        if n == 0 {
            return Err(ConnectorError::Transient("flaky".into()));
        }
        if shhh_core::is_new_thread(&out.thread) {
            // A first message to someone: the network makes the thread.
            assert_eq!(out.recipients, vec!["u9".to_string()]);
            return Ok(SendReceipt {
                thread: Some("dm9".into()),
                remote_id: Some(format!("sent-{}", out.local_id)),
                sent_at: 3000,
            });
        }
        assert_eq!(out.thread, "dm1");
        assert_eq!(out.recipients, vec!["u1".to_string()]);
        Ok(SendReceipt { thread: None,
            remote_id: Some(format!("sent-{}", out.local_id)),
            sent_at: 2000,
        })
    }

    async fn backfill(
        &self,
        thread: &str,
        before: Option<&str>,
        _limit: u32,
    ) -> std::result::Result<Backfill, ConnectorError> {
        assert_eq!(before, Some("100"));
        Ok(Backfill {
            messages: vec![MessageUpsert {
                remote_id: "50".into(),
                thread: thread.into(),
                sender_name: "Grace".into(),
                sent_at: 500,
                parts: vec![Part::text("older")],
                ..Default::default()
            }],
            more: false,
        })
    }
}

struct TestLogin;

#[async_trait]
impl Login for TestLogin {
    async fn next(&mut self, input: Option<LoginInput>) -> LoginStep {
        match input {
            None => LoginStep::ShowQr {
                data: "https://discord.com/ra/x".into(),
                hint: "Scan".into(),
            },
            Some(_) => LoginStep::Done(NewAccount {
                channel: Channel::Discord,
                who: "42".into(),
                label: "ada".into(),
                handle: "@ada".into(),
                secret: b"token".to_vec(),
            }),
        }
    }
}

impl ConnectorFactory for TestFactory {
    fn channel(&self) -> Channel {
        Channel::Discord
    }

    fn build(&self, init: ConnectorInit) -> std::result::Result<Arc<dyn Connector>, ConnectorError> {
        Ok(Arc::new(TestConnector {
            sink: init.sink,
            secret: init.secret,
            sends: self.sends.clone(),
        }))
    }

    fn login(&self, _variant: Option<&str>) -> Box<dyn Login> {
        Box::new(TestLogin)
    }
}

async fn wait_for<T>(engine: &EngineHandle, f: impl Fn(&Store) -> Option<T> + Send + Clone + 'static) -> T
where
    T: Send + 'static,
{
    for _ in 0..400 {
        let g = f.clone();
        if let Some(v) = engine.query(move |s| g(s)).await {
            return v;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    let _ = f;
    panic!("timed out waiting");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn sign_in_sync_send_retry_and_backfill() {
    let dir = tempfile::tempdir().unwrap();
    let secrets = Arc::new(MemorySecrets::default());
    let sends = Arc::new(AtomicU32::new(0));
    let engine = Engine::start(EngineConfig {
        db_path: dir.path().join("shhh.db"),
        secrets: secrets.clone(),
        registry: Registry::new().with(TestFactory { sends: sends.clone() }),
        encrypt: true,
        autostart: true,
    })
    .await
    .unwrap();
    assert!(secrets.get(DB_KEY_ID).unwrap().is_some(), "database key generated");
    let mut changes = engine.subscribe();

    let mut flow = engine.login(Channel::Discord, None).unwrap();
    assert!(matches!(flow.next(None).await, LoginStep::ShowQr { .. }));
    assert!(matches!(
        flow.next(Some(LoginInput::Cancel)).await,
        LoginStep::Done(_)
    ));
    let account = AccountId::new(Channel::Discord, "42");
    assert_eq!(secrets.get(account.as_str()).unwrap().unwrap(), b"token");

    let thread = ThreadId::scoped(&account, "dm1");
    let t = thread.clone();
    wait_for(&engine, move |s| s.thread(&t).ok().flatten().filter(|t| t.unread == 1)).await;
    let got = tokio::time::timeout(Duration::from_secs(5), changes.recv())
        .await
        .unwrap()
        .unwrap();
    assert!(got.secrets.is_empty(), "secrets never reach listeners");
    let a = account.clone();
    wait_for(&engine, move |s| {
        s.account(&a).ok().flatten().filter(|a| a.state == AccountState::Live)
    })
    .await;
    let a = account.clone();
    wait_for(&engine, move |s| s.cursor(&a).ok().flatten()).await;

    engine.mark_read(&thread).await.unwrap();
    let id = engine.send(&thread, "yes!", None).await.unwrap();
    // First attempt fails transiently, so it stays pending and goes back in the queue.
    let i = id.clone();
    wait_for(&engine, move |s| {
        s.message(&i).ok().flatten().filter(|m| m.status == MessageStatus::Pending)
    })
    .await;
    engine.inner.outbox_wake.notify_one();
    let t = thread.clone();
    let sent = wait_for(&engine, move |s| {
        s.messages(&t, None, 10)
            .ok()
            .and_then(|m| m.into_iter().find(|m| m.from_me && m.status == MessageStatus::Sent))
    })
    .await;
    assert!(sent.remote_id.starts_with("sent-"));
    assert_eq!(sends.load(Ordering::SeqCst), 2);

    assert!(!engine.backfill(&thread, 50).await.unwrap());
    let t = thread.clone();
    wait_for(&engine, move |s| {
        s.messages(&t, None, 10).ok().filter(|m| m.len() == 3)
    })
    .await;
    // Backfilled history isn't unread.
    assert_eq!(
        engine.query({ let t = thread.clone(); move |s| s.thread(&t).unwrap().unwrap().unread }).await,
        0
    );

    // A conversation started here moves to the network's thread on its first send.
    let started = engine.start_conversation(&account, &["u9".to_string()]).await.unwrap();
    assert!(shhh_core::is_new_thread(started.split().unwrap().1));
    let mut changes = engine.subscribe();
    engine.send(&started, "hi Lin", None).await.unwrap();
    let real = ThreadId::scoped(&account, "dm9");
    let r = real.clone();
    let msgs = wait_for(&engine, move |s| {
        s.messages(&r, None, 10).ok().filter(|m| m.iter().any(|m| m.status == MessageStatus::Sent))
    })
    .await;
    assert_eq!(msgs.len(), 1);
    assert_eq!(msgs[0].text, "hi Lin");
    let st = started.clone();
    assert!(engine.query(move |s| s.thread(&st).unwrap()).await.is_none(), "the local thread is gone");
    let moved = loop {
        let ch = tokio::time::timeout(Duration::from_secs(5), changes.recv()).await.unwrap().unwrap();
        if !ch.moved.is_empty() {
            break ch.moved.clone();
        }
    };
    assert_eq!(moved, vec![(started.clone(), real.clone())]);
    // A started conversation left with nothing in it goes away.
    let empty = engine.start_conversation(&account, &["u10".to_string()]).await.unwrap();
    assert!(engine.drop_if_unused(&empty).await.unwrap());
    assert!(!engine.drop_if_unused(&real).await.unwrap());

    engine.remove_account(&account, true).await.unwrap();
    assert!(secrets.get(account.as_str()).unwrap().is_none());
    assert!(engine.accounts().await.unwrap().is_empty());
    engine.shutdown();
}

#[test]
fn a_repeated_account_state_in_one_batch_is_dropped() {
    let a = AccountId::new(Channel::Ai, "claude-projects");
    let b = AccountId::new(Channel::Discord, "123");
    let env = |id: &AccountId, state: AccountState| Envelope { account: id.clone(), event: Event::Account { state } };
    let mut batch = vec![
        env(&a, AccountState::Connecting),
        env(&b, AccountState::Connecting),
        env(&a, AccountState::Connecting),
        env(&a, AccountState::Live),
        env(&a, AccountState::Connecting),
    ];
    let mut last = HashMap::new();
    drop_repeated_states(&mut last, &mut batch);
    let states: Vec<_> = batch
        .iter()
        .map(|e| match &e.event {
            Event::Account { state } => (e.account.as_str().to_owned(), state.key()),
            _ => unreachable!(),
        })
        .collect();
    assert_eq!(
        states,
        vec![
            (a.as_str().to_owned(), "connecting"),
            (b.as_str().to_owned(), "connecting"),
            (a.as_str().to_owned(), "live"),
            (a.as_str().to_owned(), "connecting"),
        ]
    );
    // A later batch repeating the last state (the helper saying "connecting" after the engine
    // did) is dropped too.
    let mut next = vec![env(&a, AccountState::Connecting), env(&b, AccountState::Live)];
    drop_repeated_states(&mut last, &mut next);
    assert_eq!(next.len(), 1);
}
