use std::sync::Mutex;
use std::time::Duration;

use shhh_core::AccountId;
use shhh_core::secrets::{MemorySecrets, SecretStore};
use shhh_sync::{Engine, EngineConfig, Registry};

use super::*;

/// A model that echoes what it was given, so tests can see the prompt.
#[derive(Default)]
struct Echo(Mutex<Vec<(String, Vec<Turn>)>>);

#[async_trait]
impl Model for Echo {
    async fn complete(
        &self,
        system: &str,
        turns: &[Turn],
        _quick: bool,
    ) -> Result<String, ConnectorError> {
        self.0.lock().unwrap().push((system.into(), turns.to_vec()));
        Ok(format!(
            "echo: {}",
            turns.last().map(|t| t.text.as_str()).unwrap_or("")
        ))
    }
}

struct EchoFactory;

impl ConnectorFactory for EchoFactory {
    fn channel(&self) -> Channel {
        Channel::Ai
    }

    fn build(&self, init: ConnectorInit) -> Result<Arc<dyn Connector>, ConnectorError> {
        Ok(Arc::new(AiConnector {
            provider: Provider::Claude,
            model: Box::new(Echo::default()),
            sink: init.sink,
        }))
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
    let thread = engine
        .start_thread(&account, ThreadKind::AiChat, NEW_CHAT_TITLE)
        .await
        .unwrap();
    engine
        .send(
            &thread,
            "What rhymes with orange and is not a door hinge?",
            None,
        )
        .await
        .unwrap();

    let t = thread.clone();
    let mut got = None;
    for _ in 0..200 {
        let t = t.clone();
        let msgs = engine
            .query(move |s| s.messages(&t, None, 10).unwrap())
            .await;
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
    let title = engine
        .query(move |s| s.thread(&t).unwrap().unwrap().title)
        .await;
    assert_eq!(title, "What rhymes with orange and is not…");

    // The layer reads the store and reports what it used.
    let echo = Echo::default();
    let d = layer::draft_reply(&echo, &engine, &thread, Some("be brief"))
        .await
        .unwrap();
    assert_eq!(d.used.len(), 2);
    let prompt = echo.0.lock().unwrap()[0].1[0].text.clone();
    assert!(
        prompt.contains("Me: What rhymes")
            && prompt.contains("Claude: echo:")
            && prompt.contains("be brief")
    );

    let a = layer::ask_inbox(&echo, &engine, "what rhymes with orange?")
        .await
        .unwrap();
    assert!(!a.used.is_empty());
    let none = layer::ask_inbox(&echo, &engine, "zebra quantum")
        .await
        .unwrap();
    assert!(none.used.is_empty());
    engine.shutdown();
}

#[test]
fn keywords_skip_filler() {
    assert_eq!(
        layer::keywords("When did Ada say the invoice was due?"),
        vec!["ada", "invoice", "due"]
    );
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
    assert!(matches!(
        l.next(Some(LoginInput::Secret("nope".into()))).await,
        LoginStep::Failed { .. }
    ));
}

struct StaticCreds(claude_projects::ClaudeCodeCreds);

#[async_trait]
impl claude_projects::CredsProvider for StaticCreds {
    async fn load(&self) -> Result<claude_projects::ClaudeCodeCreds, ConnectorError> {
        Ok(self.0.clone())
    }
}

async fn spawn_mock_projects_server() -> (String, Arc<Mutex<Vec<(String, String)>>>) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let seen = Arc::new(Mutex::new(Vec::<(String, String)>::new()));
    let seen_bg = seen.clone();

    tokio::spawn(async move {
        while let Ok((mut sock, _)) = listener.accept().await {
            let seen_req = seen_bg.clone();
            tokio::spawn(async move {
                let mut buf = vec![0u8; 16384];
                let n = sock.read(&mut buf).await.unwrap_or(0);
                if n == 0 {
                    return;
                }
                let raw = String::from_utf8_lossy(&buf[..n]).to_string();
                let first_line = raw.lines().next().unwrap_or("");
                let mut parts = first_line.split_whitespace();
                let method = parts.next().unwrap_or("").to_owned();
                let path = parts.next().unwrap_or("").to_owned();
                seen_req
                    .lock()
                    .unwrap()
                    .push((method.clone(), path.clone()));

                let has_auth = raw
                    .to_lowercase()
                    .contains("authorization: bearer sk-ant-oat-test");
                let has_ver = raw.to_lowercase().contains("anthropic-version: 2023-06-01");
                let (status, body) = if !has_auth || !has_ver {
                    (
                        "401 Unauthorized",
                        r#"{"error":{"message":"missing auth"}}"#.to_owned(),
                    )
                } else if method == "GET" && path.starts_with("/v1/code/channels?") {
                    (
                        "200 OK",
                        serde_json::json!({
                            "data": [
                                {
                                    "id": "chan_01Alpha",
                                    "name": "Shhh Desktop",
                                    "topic": "Rust inbox",
                                    "channel_session_id": "cse_01Coord",
                                    "membership": { "account_id": "acct_me" },
                                    "last_activity_at": "2026-12-16T20:00:00Z",
                                    "has_unread": true,
                                    "has_working_session": true,
                                    "needs_attention_thread_count": 2,
                                    "archived_at": null
                                },
                                {
                                    "id": "chan_02Archived",
                                    "name": "Old Project",
                                    "archived_at": "2026-11-01T00:00:00Z"
                                }
                            ],
                            "next_cursor": null
                        })
                        .to_string(),
                    )
                } else if method == "GET"
                    && path.starts_with("/v1/code/channels/chan_01Alpha/timeline")
                {
                    (
                        "200 OK",
                        serde_json::json!({
                            "data": [
                                {
                                    "id": "cmsg_02",
                                    "body": "Working on it now.",
                                    "author_session_id": "cse_01Coord",
                                    "created_at": "2026-12-16T20:00:00Z",
                                    "bound_sessions": [
                                        { "id": "cse_01Sub", "title": "Wire OAuth reader", "status": "working" }
                                    ]
                                },
                                {
                                    "id": "cmsg_01",
                                    "body": "Add Claude Projects support",
                                    "author_account_id": "acct_me",
                                    "created_at": "2026-12-16T19:59:00Z"
                                }
                            ],
                            "next_cursor": null
                        })
                        .to_string(),
                    )
                } else if method == "POST" && path == "/v1/code/channels/chan_01Alpha/messages" {
                    (
                        "200 OK",
                        serde_json::json!({
                            "message_id": "cmsg_03",
                            "thread_root_id": "cmsg_03",
                            "created_at": "2026-12-16T20:05:00Z"
                        })
                        .to_string(),
                    )
                } else if method == "POST" && path == "/v1/code/channels/chan_01Alpha/mark_read" {
                    ("200 OK", "{}".to_owned())
                } else {
                    (
                        "404 Not Found",
                        r#"{"error":{"message":"not found"}}"#.to_owned(),
                    )
                };

                let resp = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = sock.write_all(resp.as_bytes()).await;
            });
        }
    });

    (format!("http://{addr}"), seen)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn claude_projects_login_sync_and_send() {
    let (base, seen) = spawn_mock_projects_server().await;
    let creds = Arc::new(StaticCreds(claude_projects::ClaudeCodeCreds {
        access_token: "sk-ant-oat-test".into(),
        refresh_token: None,
        expires_at_ms: None,
        client_id: claude_projects::DEFAULT_OAUTH_CLIENT_ID.into(),
        organization_id: Some("org-test-1".into()),
        trusted_device_token: None,
    }));

    // 1. Login probes /v1/code/channels and produces an ai:claude-projects NewAccount.
    let mut login = ClaudeProjectsLogin::with_provider(base.clone(), creds.clone());
    let new_account = match login.next(None).await {
        LoginStep::Done(acc) => acc,
        other => panic!("expected Done, got {other:?}"),
    };
    assert_eq!(new_account.channel, Channel::Ai);
    assert_eq!(new_account.who, "claude-projects");
    assert_eq!(new_account.label, "Claude Projects");

    // 2. Connector syncs projects & timeline messages, then sends a new message.
    struct MockProjectsFactory {
        base: String,
        creds: Arc<StaticCreds>,
    }
    impl ConnectorFactory for MockProjectsFactory {
        fn channel(&self) -> Channel {
            Channel::Ai
        }
        fn build(&self, init: ConnectorInit) -> Result<Arc<dyn Connector>, ConnectorError> {
            let client = Arc::new(claude_projects::ClaudeProjectsClient::new(
                providers::http(),
                self.base.clone(),
                self.creds.clone(),
            ));
            Ok(Arc::new(ClaudeProjectsConnector::new(client, init.sink)))
        }
        fn login(&self, v: Option<&str>) -> Box<dyn Login> {
            AiFactory.login(v)
        }
    }

    let dir = tempfile::tempdir().unwrap();
    let secrets = Arc::new(MemorySecrets::default());
    let engine = Engine::start(EngineConfig {
        db_path: dir.path().join("db"),
        secrets,
        registry: Registry::new().with(MockProjectsFactory { base, creds }),
        encrypt: false,
        autostart: false,
    })
    .await
    .unwrap();
    let account = engine.add_account(new_account).await.unwrap();

    // Wait for initial sync to populate the non-archived project and its 2 timeline messages.
    let thread_id = shhh_core::ThreadId::scoped(&account.id, "chan_01Alpha");
    let mut synced = false;
    for _ in 0..100 {
        let tid = thread_id.clone();
        let msgs = engine
            .query(move |s| s.messages(&tid, None, 10).unwrap())
            .await;
        if msgs.len() >= 2 {
            synced = true;
            assert!(msgs[0].from_me);
            assert_eq!(msgs[0].text, "Add Claude Projects support");
            assert!(msgs[1].ai && !msgs[1].from_me);
            assert_eq!(msgs[1].sender_name, "Claude");
            assert!(msgs[1].text.contains("Working on it now."));
            assert!(
                msgs[1]
                    .text
                    .contains("[Thread: Wire OAuth reader (working)]")
            );
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert!(synced, "expected Claude Project timeline messages to sync");

    let tid = thread_id.clone();
    let thread = engine
        .query(move |s| s.thread(&tid).unwrap().unwrap())
        .await;
    assert_eq!(thread.title, "Shhh Desktop");
    assert_eq!(
        thread.subtitle,
        "Claude Project · working, 2 waiting · Rust inbox"
    );
    assert_eq!(thread.unread, 2);

    // Archived project was skipped.
    let archived_id = shhh_core::ThreadId::scoped(&account.id, "chan_02Archived");
    let archived = engine.query(move |s| s.thread(&archived_id).unwrap()).await;
    assert!(archived.is_none());

    // 3. Sending a message hits POST /v1/code/channels/chan_01Alpha/messages.
    engine.send(&thread_id, "Ship it", None).await.unwrap();
    let mut posted = false;
    for _ in 0..100 {
        if seen
            .lock()
            .unwrap()
            .iter()
            .any(|(m, p)| m == "POST" && p == "/v1/code/channels/chan_01Alpha/messages")
        {
            posted = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert!(
        posted,
        "expected POST to /v1/code/channels/chan_01Alpha/messages"
    );

    engine.shutdown();
}

async fn spawn_mock_gemini_server() -> String {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();

    tokio::spawn(async move {
        while let Ok((mut sock, _)) = listener.accept().await {
            tokio::spawn(async move {
                let mut buf = vec![0u8; 32768];
                let n = sock.read(&mut buf).await.unwrap_or(0);
                if n == 0 {
                    return;
                }
                let raw = String::from_utf8_lossy(&buf[..n]).to_string();
                let first_line = raw.lines().next().unwrap_or("");
                let mut parts = first_line.split_whitespace();
                let method = parts.next().unwrap_or("");
                let path = parts.next().unwrap_or("");

                let has_cookie = raw.contains("__Secure-1PSID=test-psid-cookie");
                let (status, content_type, body) = if !has_cookie {
                    (
                        "401 Unauthorized",
                        "text/plain",
                        "missing cookie".to_owned(),
                    )
                } else if method == "GET" && path == "/app" {
                    (
                        "200 OK",
                        "text/html",
                        r#"<html><script>window.WIZ_global_data={"SNlM0e":"at-ultra-token","cfb2h":"boq_2026","FdrFJe":"999"};</script></html>"#.to_owned(),
                    )
                } else if method == "POST" && path.contains("rpcids=MaZiqc") {
                    let inner = serde_json::json!([
                        null,
                        null,
                        [[
                            "c_aabbccdd11223344",
                            "Ultra Research",
                            null,
                            null,
                            null,
                            [1792164349, 0]
                        ]]
                    ])
                    .to_string();
                    let frame = serde_json::json!([["wrb.fr", "MaZiqc", inner]]).to_string();
                    (
                        "200 OK",
                        "text/plain",
                        format!(")]}}'\n\n{}\n{frame}\n", frame.len()),
                    )
                } else if method == "POST" && path.contains("rpcids=hNvQHb") {
                    let inner = serde_json::json!([[[
                        ["c_aabbccdd11223344", "r_turn1"],
                        null,
                        [["Explain Rust Pin"]],
                        [
                            [["rc_turn1", ["Pin prevents moving a value in memory."]]],
                            null,
                            null,
                            "rc_turn1"
                        ],
                        [1792164349, 0]
                    ]]])
                    .to_string();
                    let frame = serde_json::json!([["wrb.fr", "hNvQHb", inner]]).to_string();
                    (
                        "200 OK",
                        "text/plain",
                        format!(")]}}'\n\n{}\n{frame}\n", frame.len()),
                    )
                } else if method == "POST" && path.contains("StreamGenerate") {
                    let inner = serde_json::json!([
                        null,
                        ["c_aabbccdd11223344", "r_turn2"],
                        null,
                        null,
                        [["rc_turn2", ["Here is a follow-up from Gemini Ultra."]]]
                    ])
                    .to_string();
                    let frame = serde_json::json!([["wrb.fr", null, inner]]).to_string();
                    (
                        "200 OK",
                        "text/plain",
                        format!(")]}}'\n\n{}\n{frame}\n", frame.len()),
                    )
                } else {
                    ("404 Not Found", "text/plain", "not found".to_owned())
                };

                let resp = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = sock.write_all(resp.as_bytes()).await;
            });
        }
    });

    format!("http://{addr}")
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn gemini_ultra_login_sync_and_send() {
    let base = spawn_mock_gemini_server().await;

    // 1. Login asks for WebSignIn cookies, probes /app, and returns ai:gemini-ultra.
    let mut login = GeminiWebLogin::with_base_url(base.clone());
    match login.next(None).await {
        LoginStep::WebSignIn { url, cookies, .. } => {
            assert!(url.ends_with("/app"));
            assert!(
                cookies
                    .iter()
                    .any(|c| c.name == "__Secure-1PSID" && c.required)
            );
        }
        other => panic!("expected WebSignIn, got {other:?}"),
    }
    let mut map = std::collections::BTreeMap::new();
    map.insert("__Secure-1PSID".into(), "test-psid-cookie".into());
    map.insert("__Secure-1PSIDTS".into(), "test-psidts-cookie".into());
    let new_account = match login.next(Some(LoginInput::Cookies(map))).await {
        LoginStep::Done(acc) => acc,
        other => panic!("expected Done, got {other:?}"),
    };
    assert_eq!(new_account.channel, Channel::Ai);
    assert_eq!(new_account.who, "gemini-ultra");
    assert_eq!(new_account.label, "Gemini Ultra");

    // 2. Connector syncs conversations + turns, and sends a follow-up via StreamGenerate.
    let dir = tempfile::tempdir().unwrap();
    let secrets = Arc::new(MemorySecrets::default());
    let engine = Engine::start(EngineConfig {
        db_path: dir.path().join("db"),
        secrets,
        registry: Registry::new().with(AiFactory),
        encrypt: false,
        autostart: false,
    })
    .await
    .unwrap();
    let account = engine.add_account(new_account).await.unwrap();

    let thread_id = shhh_core::ThreadId::scoped(&account.id, "aabbccdd11223344");
    let mut synced = false;
    for _ in 0..100 {
        let tid = thread_id.clone();
        let msgs = engine
            .query(move |s| s.messages(&tid, None, 10).unwrap())
            .await;
        if msgs.len() >= 2 {
            synced = true;
            assert!(msgs[0].from_me);
            assert_eq!(msgs[0].text, "Explain Rust Pin");
            assert!(msgs[1].ai && !msgs[1].from_me);
            assert_eq!(msgs[1].sender_name, "Gemini");
            assert_eq!(msgs[1].text, "Pin prevents moving a value in memory.");
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert!(synced, "expected Gemini Ultra conversation to sync");

    // 3. Send a follow-up and verify the Ultra reply arrives.
    engine
        .send(&thread_id, "Give an example", None)
        .await
        .unwrap();
    let mut replied = false;
    for _ in 0..100 {
        let tid = thread_id.clone();
        let msgs = engine
            .query(move |s| s.messages(&tid, None, 10).unwrap())
            .await;
        if msgs
            .iter()
            .any(|m| m.text.contains("follow-up from Gemini Ultra"))
        {
            replied = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert!(replied, "expected Gemini Ultra StreamGenerate reply");

    engine.shutdown();
}
