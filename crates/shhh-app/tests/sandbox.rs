//! The whole backend against the sandbox network: sign in, sync, send, receive, retry paths,
//! history. Runs offline.

use std::sync::Arc;
use std::time::Duration;

use serde_json::Value;
use shhh_app::ops::Ops;
use shhh_core::{Channel, LoginStep, MemorySecrets};
use shhh_sync::{Engine, EngineConfig, Registry};

async fn engine(dir: &std::path::Path) -> Ops {
    let engine = Engine::start(EngineConfig {
        db_path: dir.join("t.db"),
        secrets: Arc::new(MemorySecrets::default()),
        registry: Registry::new().with(shhh_app::sandbox::SandboxFactory),
        encrypt: false,
        autostart: true,
    })
    .await
    .unwrap();
    Ops::new(engine)
}

fn tmp(name: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!("shhh-test-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

async fn sign_in(o: &Ops) {
    let mut flow = o.engine.login(Channel::Other, None).unwrap();
    loop {
        match flow.next(None).await {
            LoginStep::Done(_) => break,
            LoginStep::Failed { reason } => panic!("{reason}"),
            _ => {}
        }
    }
    o.events(2, 1000).await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn send_and_get_a_reply_quickly() {
    let dir = tmp("send");
    let o = engine(&dir).await;
    sign_in(&o).await;
    let inbox = o.inbox(false, None, "", 50).await.unwrap();
    assert!(inbox.as_array().unwrap().len() >= 5, "{inbox}");

    let started = std::time::Instant::now();
    let r = o.send("other:sandbox/dc-alex", "on my way", None, Duration::from_secs(10)).await.unwrap();
    assert_eq!(r["status"], "sent", "{r}");
    assert!(started.elapsed() < Duration::from_secs(3), "send took {:?}", started.elapsed());

    let ev = o.events(4, 1000).await.unwrap();
    let texts: Vec<&str> = ev["new_messages"].as_array().unwrap().iter().filter_map(|m| m["text"].as_str()).collect();
    assert!(texts.contains(&"Got it: on my way"), "{ev}");

    let t = o.read("other:sandbox/dc-alex", 5, false).await.unwrap();
    let last: Vec<&Value> = t["messages"].as_array().unwrap().iter().rev().take(2).collect();
    assert_eq!(last[0]["text"], "Got it: on my way");
    assert_eq!(last[1]["from_me"], true);
    o.engine.shutdown();
}

#[tokio::test(flavor = "multi_thread")]
async fn failures_history_and_injected_messages() {
    let dir = tmp("fail");
    let o = engine(&dir).await;
    sign_in(&o).await;

    let r = o.send("other:sandbox/gm-jordan", "nope #fatal", None, Duration::from_secs(10)).await.unwrap();
    assert_eq!(r["status"], "failed", "{r}");
    let st = o.status().await.unwrap();
    assert_eq!(st["outbox"][0]["state"], "failed", "{st}");

    let said = o.sandbox_say("other:sandbox/gm-jordan", "you there?", None).await.unwrap();
    assert_ne!(said["from"], "Someone");
    let unread = o.inbox(true, None, "", 50).await.unwrap();
    assert!(unread.as_array().unwrap().iter().any(|t| t["id"] == "other:sandbox/gm-jordan"));

    let before = o.read("other:sandbox/gm-jordan", 500, false).await.unwrap()["messages"].as_array().unwrap().len();
    let more = o.backfill("other:sandbox/gm-jordan", 10).await.unwrap();
    assert_eq!(more["more"], true);
    let after = o.read("other:sandbox/gm-jordan", 500, true).await.unwrap()["messages"].as_array().unwrap().len();
    assert_eq!(after, before + 10);

    let hits = o.search("older message", 50).await.unwrap();
    assert!(!hits.as_array().unwrap().is_empty());
    o.engine.shutdown();
}
