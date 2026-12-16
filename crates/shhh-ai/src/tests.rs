use std::sync::Mutex;
use std::time::Duration;

use shhh_core::secrets::{MemorySecrets, SecretStore};
use shhh_core::AccountId;
use shhh_sync::{Engine, EngineConfig, Registry};

use super::*;

/// A model that echoes what it was given, so tests can see the prompt.
#[derive(Default)]
struct Echo(Mutex<Vec<(String, Vec<Turn>)>>);

#[async_trait]
impl Model for Echo {
    async fn complete(&self, system: &str, turns: &[Turn], _quick: bool) -> Result<String, ConnectorError> {
        self.0.lock().unwrap().push((system.into(), turns.to_vec()));
        Ok(format!("echo: {}", turns.last().map(|t| t.text.as_str()).unwrap_or("")))
    }
}

struct EchoFactory;

impl ConnectorFactory for EchoFactory {
    fn channel(&self) -> Channel {
        Channel::Ai
    }

    fn build(&self, init: ConnectorInit) -> Result<Arc<dyn Connector>, ConnectorError> {
        Ok(Arc::new(AiConnector { provider: Provider::Claude, model: Box::new(Echo::default()), sink: init.sink }))
    }

    fn login(&self, v: Option<&str>) -> Box<dyn Login> {
        AiFactory.login(v)
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn chat_round_trip_titles_and_layer() {
    let dir = tempfile::tempdir().unwrap();
    let secrets = Arc::new(MemorySecrets::default());
    let account = AccountId::new(Channel::Ai, "claude");
    secrets.put(account.as_str(), b"{}").unwrap();
    let engine = Engine::start(EngineConfig {
        db_path: dir.path().join("db"),
        secrets: secrets.clone(),
        registry: Registry::new().with(EchoFactory),
        encrypt: false,
        autostart: false,
    })
    .await
    .unwrap();
    engine
        .add_account(NewAccount {
            channel: Channel::Ai,
            who: "claude".into(),
            label: "Claude".into(),
            handle: "x".into(),
            secret: b"{}".to_vec(),
        })
        .await
        .unwrap();
    let thread = engine.start_thread(&account, ThreadKind::AiChat, NEW_CHAT_TITLE).await.unwrap();
    engine.send(&thread, "What rhymes with orange and is not a door hinge?", None).await.unwrap();

    let t = thread.clone();
    let mut got = None;
    for _ in 0..200 {
        let t = t.clone();
        let msgs = engine.query(move |s| s.messages(&t, None, 10).unwrap()).await;
        if msgs.len() == 2 && msgs[0].status == MessageStatus::Sent {
            got = Some(msgs);
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    let msgs = got.expect("reply arrived");
    assert!(msgs[0].from_me);
    assert!(msgs[1].ai && !msgs[1].from_me);
    assert_eq!(msgs[1].sender_name, "Claude");
    assert!(msgs[1].text.starts_with("echo: What rhymes"));
    let t = thread.clone();
    let title = engine.query(move |s| s.thread(&t).unwrap().unwrap().title).await;
    assert_eq!(title, "What rhymes with orange and is not…");

    // The layer reads the store and reports what it used.
    let echo = Echo::default();
    let d = layer::draft_reply(&echo, &engine, &thread, Some("be brief")).await.unwrap();
    assert_eq!(d.used.len(), 2);
    let prompt = echo.0.lock().unwrap()[0].1[0].text.clone();
    assert!(prompt.contains("Me: What rhymes") && prompt.contains("Claude: echo:") && prompt.contains("be brief"));

    let a = layer::ask_inbox(&echo, &engine, "what rhymes with orange?").await.unwrap();
    assert!(!a.used.is_empty());
    let none = layer::ask_inbox(&echo, &engine, "zebra quantum").await.unwrap();
    assert!(none.used.is_empty());
    engine.shutdown();
}

#[test]
fn keywords_skip_filler() {
    assert_eq!(layer::keywords("When did Ada say the invoice was due?"), vec!["ada", "invoice", "due"]);
}

#[tokio::test]
async fn key_login_rejects_junk_and_offers_the_key_page() {
    let mut l = AiFactory.login(Some("openai"));
    match l.next(None).await {
        LoginStep::AskSecret { label, url, .. } => {
            assert_eq!(label, "ChatGPT API key");
            assert!(url.unwrap().contains("openai.com"));
        }
        s => panic!("{s:?}"),
    }
    assert!(matches!(l.next(Some(LoginInput::Secret("nope".into()))).await, LoginStep::Failed { .. }));
}
