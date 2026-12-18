//! Sign-in and the gateway against local stand-ins for Discord.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use futures::{SinkExt, StreamExt};
use rsa::pkcs8::DecodePublicKey;
use rsa::{Oaep, RsaPublicKey};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use shhh_core::connector::{Connector, EventSink, Outgoing};
use shhh_core::event::Event;
use shhh_core::login::{Login, LoginStep};
use shhh_core::model::AccountId;
use shhh_core::Channel;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio_tungstenite::tungstenite::Message as WsMessage;

use super::*;

type Routes = Arc<dyn Fn(&str, &str, &Value) -> Value + Send + Sync>;

/// A tiny HTTP server: one JSON answer per request, chosen by `routes(method, path, body)`.
async fn http_server(routes: Routes, seen: Arc<Mutex<Vec<(String, String, Value)>>>) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        loop {
            let Ok((mut sock, _)) = listener.accept().await else { return };
            let routes = routes.clone();
            let seen = seen.clone();
            tokio::spawn(async move {
                let mut buf = Vec::new();
                let mut chunk = [0u8; 4096];
                let (head_end, len) = loop {
                    let n = sock.read(&mut chunk).await.unwrap_or(0);
                    if n == 0 {
                        return;
                    }
                    buf.extend_from_slice(&chunk[..n]);
                    if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                        let head = String::from_utf8_lossy(&buf[..i]).to_lowercase();
                        let len = head
                            .lines()
                            .find_map(|l| l.strip_prefix("content-length:").map(|v| v.trim().parse().unwrap_or(0)))
                            .unwrap_or(0usize);
                        break (i + 4, len);
                    }
                };
                while buf.len() < head_end + len {
                    let n = sock.read(&mut chunk).await.unwrap_or(0);
                    if n == 0 {
                        break;
                    }
                    buf.extend_from_slice(&chunk[..n]);
                }
                let head = String::from_utf8_lossy(&buf[..head_end]).to_string();
                let mut first = head.lines().next().unwrap_or_default().split(' ');
                let method = first.next().unwrap_or_default().to_owned();
                let path = first.next().unwrap_or_default().to_owned();
                let body: Value = serde_json::from_slice(&buf[head_end..]).unwrap_or(Value::Null);
                seen.lock().unwrap().push((method.clone(), path.clone(), body.clone()));
                let v = routes(&method, &path, &body);
                // `{"__status": 400, "__raw": "..."}` answers with that status and raw body.
                let status = v["__status"].as_u64().unwrap_or(200);
                let (kind, answer) = match (v["__raw"].as_str(), v.get("__body")) {
                    (Some(raw), _) => ("text/html", raw.to_owned()),
                    (None, Some(b)) => ("application/json", b.to_string()),
                    (None, None) => ("application/json", v.to_string()),
                };
                let resp = format!(
                    "HTTP/1.1 {status} X\r\ncontent-type: {kind}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{}",
                    answer.len(),
                    answer
                );
                let _ = sock.write_all(resp.as_bytes()).await;
            });
        }
    });
    format!("http://{addr}")
}

fn encrypt(key: &RsaPublicKey, plain: &[u8]) -> String {
    STANDARD.encode(key.encrypt(&mut rand::rngs::OsRng, Oaep::new::<Sha256>(), plain).unwrap())
}

#[tokio::test]
async fn qr_sign_in_end_to_end() {
    let client_key: Arc<Mutex<Option<RsaPublicKey>>> = Arc::default();

    // The remote-auth gateway.
    let ws = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let ws_addr = ws.local_addr().unwrap();
    let key_slot = client_key.clone();
    tokio::spawn(async move {
        let (sock, _) = ws.accept().await.unwrap();
        let mut ws = tokio_tungstenite::accept_async(sock).await.unwrap();
        let send = |v: Value| WsMessage::text(v.to_string());
        ws.send(send(json!({"op": "hello", "heartbeat_interval": 41250, "timeout_ms": 120000}))).await.unwrap();
        let init: Value = serde_json::from_str(ws.next().await.unwrap().unwrap().to_text().unwrap()).unwrap();
        assert_eq!(init["op"], "init");
        let der = STANDARD.decode(init["encoded_public_key"].as_str().unwrap()).unwrap();
        let key = RsaPublicKey::from_public_key_der(&der).unwrap();
        *key_slot.lock().unwrap() = Some(key.clone());
        ws.send(send(json!({"op": "nonce_proof", "encrypted_nonce": encrypt(&key, b"nonce-123")}))).await.unwrap();
        let proof: Value = serde_json::from_str(ws.next().await.unwrap().unwrap().to_text().unwrap()).unwrap();
        assert_eq!(proof["nonce"], URL_SAFE_NO_PAD.encode(b"nonce-123"));
        let fp = URL_SAFE_NO_PAD.encode(Sha256::digest(&der));
        ws.send(send(json!({"op": "pending_remote_init", "fingerprint": fp}))).await.unwrap();
        tokio::time::sleep(Duration::from_millis(50)).await;
        ws.send(send(json!({"op": "pending_ticket", "encrypted_user_payload": encrypt(&key, b"42:0:0:ada")}))).await.unwrap();
        tokio::time::sleep(Duration::from_millis(50)).await;
        ws.send(send(json!({"op": "pending_login", "ticket": "ticket-1"}))).await.unwrap();
        let _ = ws.next().await;
    });

    let key_slot = client_key.clone();
    let api = http_server(
        Arc::new(move |method, path, body| match (method, path) {
            ("POST", "/users/@me/remote-auth/login") => {
                assert_eq!(body["ticket"], "ticket-1");
                let key = key_slot.lock().unwrap().clone().unwrap();
                json!({"encrypted_token": encrypt(&key, b"tok-abc")})
            }
            ("GET", "/users/@me") => json!({"id": "42", "username": "ada", "global_name": "Ada"}),
            _ => json!({}),
        }),
        Arc::default(),
    )
    .await;

    let mut login = DiscordLogin::with_mode(Endpoints { api, gateway: String::new(), remote_auth: format!("ws://{ws_addr}") }, true);
    let step = tokio::time::timeout(Duration::from_secs(60), login.next(None)).await.unwrap();
    match step {
        LoginStep::ShowQr { data, .. } => assert!(data.starts_with("https://discord.com/ra/")),
        s => panic!("{s:?}"),
    }
    assert_eq!(login.next(None).await, LoginStep::Confirming { who: "ada".into() });
    match login.next(None).await {
        LoginStep::Done(acct) => {
            assert_eq!(acct.channel, Channel::Discord);
            assert_eq!(acct.who, "42");
            assert_eq!(acct.label, "Ada");
            assert_eq!(acct.handle, "@ada");
            let secret: DiscordSecret = serde_json::from_slice(&acct.secret).unwrap();
            assert_eq!(secret.token, "tok-abc");
        }
        s => panic!("{s:?}"),
    }
}

#[tokio::test]
async fn web_sign_in_reads_the_token_from_the_window() {
    let api = http_server(
        Arc::new(|_method, path, _body| match path {
            "/users/@me" => json!({"id": "42", "username": "ada", "global_name": "Ada"}),
            _ => json!({}),
        }),
        Arc::default(),
    )
    .await;
    let mut login = DiscordLogin::with_mode(Endpoints { api, gateway: String::new(), remote_auth: String::new() }, false);
    match login.next(None).await {
        LoginStep::WebSignIn { url, extract_js, visible, .. } => {
            assert_eq!(url, "https://discord.com/login");
            assert!(extract_js.unwrap().contains("localStorage"));
            assert!(visible);
        }
        s => panic!("{s:?}"),
    }
    let found = std::collections::BTreeMap::from([("token".to_string(), "tok-abc".to_string())]);
    match login.next(Some(LoginInput::Cookies(found))).await {
        LoginStep::Done(acct) => {
            assert_eq!(acct.who, "42");
            let secret: DiscordSecret = serde_json::from_slice(&acct.secret).unwrap();
            assert_eq!(secret.token, "tok-abc");
        }
        s => panic!("{s:?}"),
    }
    let mut empty = DiscordLogin::with_mode(Endpoints { api: String::new(), gateway: String::new(), remote_auth: String::new() }, false);
    let _ = empty.next(None).await;
    assert!(matches!(empty.next(Some(LoginInput::Cookies(std::collections::BTreeMap::new()))).await, LoginStep::Failed { .. }));
}

#[tokio::test]
async fn gateway_streams_dms_and_sends_with_a_nonce() {
    let gw = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let gw_addr = gw.local_addr().unwrap();
    tokio::spawn(async move {
        let (sock, _) = gw.accept().await.unwrap();
        let mut ws = tokio_tungstenite::accept_async(sock).await.unwrap();
        let send = |v: Value| WsMessage::text(v.to_string());
        ws.send(send(json!({"op": 10, "d": {"heartbeat_interval": 45000}}))).await.unwrap();
        let ident: Value = serde_json::from_str(ws.next().await.unwrap().unwrap().to_text().unwrap()).unwrap();
        assert_eq!(ident["op"], 2);
        assert_eq!(ident["d"]["token"], "tok");
        assert_eq!(ident["d"]["properties"]["browser"], "Chrome");
        ws.send(send(json!({"op": 0, "s": 1, "t": "READY", "d": {
            "session_id": "s1", "resume_gateway_url": "ws://127.0.0.1:1",
            "user": {"id": "1", "username": "me", "global_name": "Me"},
            "users": [{"id": "2", "username": "ada", "global_name": "Ada"}],
            "private_channels": [
                {"id": "100", "type": 1, "recipient_ids": ["2"], "last_message_id": "300"},
                {"id": "555", "type": 0}
            ],
            "read_state": {"entries": [{"id": "100", "last_message_id": "200", "mention_count": 2}]}
        }}))).await.unwrap();
        ws.send(send(json!({"op": 0, "s": 2, "t": "MESSAGE_CREATE", "d": {
            "id": "400", "channel_id": "100", "author": {"id": "2", "username": "ada"},
            "content": "hello", "timestamp": "2026-12-16T22:26:00+00:00"
        }}))).await.unwrap();
        ws.send(send(json!({"op": 0, "s": 3, "t": "MESSAGE_CREATE", "d": {
            "id": "401", "channel_id": "900", "guild_id": "7", "author": {"id": "3"}, "content": "server noise"
        }}))).await.unwrap();
        tokio::time::sleep(Duration::from_secs(5)).await;
    });

    let seen: Arc<Mutex<Vec<(String, String, Value)>>> = Arc::default();
    let api = http_server(
        Arc::new(|method, path, body| match method {
            "POST" if path == "/channels/100/messages" => json!({
                "id": "500", "channel_id": "100", "content": body["content"], "nonce": body["nonce"],
                "timestamp": "2026-12-16T22:30:00+00:00", "author": {"id": "1"}
            }),
            _ if path.starts_with("/channels/100/messages") => json!([
                {"id": "300", "channel_id": "100", "author": {"id": "2", "username": "ada"}, "content": "earlier"}
            ]),
            _ => json!({}),
        }),
        seen.clone(),
    )
    .await;

    let (sink, mut rx) = EventSink::channel(AccountId::new(Channel::Discord, "1"), 256);
    let endpoints = Endpoints { api, gateway: format!("ws://{gw_addr}"), remote_auth: String::new() };
    let conn = Arc::new(DiscordConnector::new(DiscordSecret { token: "tok".into(), user_id: "1".into(), profile: None }, sink, endpoints));
    let runner = tokio::spawn(conn.clone().run(None));

    let mut events = Vec::new();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while tokio::time::Instant::now() < deadline {
        match tokio::time::timeout(Duration::from_millis(500), rx.recv()).await {
            Ok(Some(e)) => events.push(e.event),
            _ if events.iter().any(|e| matches!(e, Event::Message(m) if m.remote_id == "300")) => break,
            _ => {}
        }
    }
    let thread = events
        .iter()
        .find_map(|e| match e {
            Event::Thread(t) => Some(t.clone()),
            _ => None,
        })
        .expect("a thread");
    assert_eq!(thread.remote_id, "100");
    assert_eq!(thread.title.as_deref(), Some("Ada"));
    assert_eq!(thread.unread, Some(2));
    assert_eq!(events.iter().filter(|e| matches!(e, Event::Thread(_))).count(), 1, "server channel ignored");
    assert!(events.iter().any(|e| matches!(e, Event::Message(m) if m.remote_id == "400" && !m.historical)));
    assert!(!events.iter().any(|e| matches!(e, Event::Message(m) if m.remote_id == "401")));
    assert!(events.iter().any(|e| matches!(e, Event::Message(m) if m.remote_id == "300" && m.historical)));
    assert!(events.iter().any(|e| matches!(e, Event::Profile { label: Some(l), .. } if l == "Me")));

    let receipt = conn
        .send(Outgoing {
            local_id: "123456".into(),
            thread: "100".into(),
            body: "hi back".into(),
            reply_to: Some("400".into()),
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(receipt.remote_id.as_deref(), Some("500"));
    let posted = seen.lock().unwrap().iter().find(|(m, p, _)| m == "POST" && p == "/channels/100/messages").cloned().unwrap();
    assert_eq!(posted.2["nonce"], "123456");
    assert_eq!(posted.2["message_reference"]["message_id"], "400");
    assert!(!conn.retries_sends());
    runner.abort();
}

#[tokio::test]
async fn refused_calls_say_why() {
    let api = http_server(
        Arc::new(|_, path, _| match path {
            "/captcha" => json!({"__status": 400, "__body": {"captcha_key": ["captcha-required"], "captcha_sitekey": "x", "captcha_service": "hcaptcha"}}),
            "/cf" => json!({"__status": 403, "__raw": "<html>Just a moment... cloudflare</html>"}),
            "/msg" => json!({"__status": 400, "__body": {"message": "Invalid Form Body", "code": 50035, "errors": {"ticket": {"_errors": [{"code": "X", "message": "Ticket expired"}]}}}}),
            "/bare" => json!({"__status": 400, "__body": {}}),
            "/down" => json!({"__status": 502, "__raw": "bad gateway"}),
            _ => json!({}),
        }),
        Arc::default(),
    )
    .await;
    let rest = Rest::with_base(&api, None);
    let err = |p: &'static str| {
        let rest = rest.clone();
        async move { rest.post_anon(p, &json!({})).await.unwrap_err() }
    };
    let e = err("/captcha").await.to_string();
    assert!(e.contains("CAPTCHA"), "{e}");
    let e = err("/cf").await.to_string();
    assert!(e.contains("firewall") && e.contains("403"), "{e}");
    let e = err("/msg").await.to_string();
    assert!(e.contains("Invalid Form Body: Ticket expired") && e.contains("50035"), "{e}");
    let e = err("/bare").await.to_string();
    assert!(e.contains("HTTP 400"), "{e}");
    assert!(matches!(err("/down").await, ConnectorError::Transient(_)));
}
