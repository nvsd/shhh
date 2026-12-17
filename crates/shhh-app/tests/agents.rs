//! Claude Code sessions as AI threads, against a made-up `~/.claude/projects` and a stand-in
//! `claude` command that writes its answer into the transcript the way the real one does.

use std::sync::Arc;
use std::time::Duration;

use shhh_app::ops::Ops;
use shhh_core::{Channel, LoginStep, MemorySecrets, SecretStore};
use shhh_sync::{Engine, EngineConfig, Registry};

#[tokio::test(flavor = "multi_thread")]
async fn sessions_show_up_and_a_reply_goes_through_the_cli() {
    let dir = std::env::temp_dir().join(format!("shhh-test-agents-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let projects = dir.join("projects/-Users-z-shhh");
    std::fs::create_dir_all(&projects).unwrap();
    let transcript = projects.join("sess-1.jsonl");
    std::fs::write(
        &transcript,
        concat!(
            r#"{"type":"user","uuid":"u1","cwd":"/tmp","gitBranch":"main","timestamp":"2026-12-17T08:00:00Z","message":{"content":"fix the build"}}"#, "\n",
            r#"{"type":"assistant","uuid":"a1","timestamp":"2026-12-17T08:00:05Z","message":{"stop_reason":"end_turn","content":[{"type":"text","text":"Fixed."}]}}"#, "\n",
        ),
    )
    .unwrap();
    // A fake `claude`: appends the prompt and an answer to the transcript.
    let bin = dir.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let fake = bin.join("claude");
    std::fs::write(
        &fake,
        format!(
            "#!/bin/sh\n# args: -p --resume <id> <text>\nprintf '%s\\n' \"{{\\\"type\\\":\\\"user\\\",\\\"uuid\\\":\\\"u2\\\",\\\"message\\\":{{\\\"content\\\":\\\"$4\\\"}}}}\" >> {t}\nprintf '%s\\n' '{{\"type\":\"assistant\",\"uuid\":\"a2\",\"message\":{{\"content\":[{{\"type\":\"text\",\"text\":\"On it.\"}}]}}}}' >> {t}\n",
            t = transcript.display()
        ),
    )
    .unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
    unsafe {
        std::env::set_var("SHHH_CLAUDE_PROJECTS", dir.join("projects"));
        std::env::set_var("SHHH_CLAUDE_BIN", &fake);
    }

    let secrets = Arc::new(MemorySecrets::default());
    let engine = Engine::start(EngineConfig {
        db_path: dir.join("t.db"),
        secrets: secrets.clone(),
        registry: Registry::new().with(shhh_ai::AiFactory),
        encrypt: false,
        autostart: true,
    })
    .await
    .unwrap();
    let o = Ops::new(engine);
    let mut flow = o.engine.login(Channel::Ai, Some("claude-code")).unwrap();
    assert!(matches!(flow.next(None).await, LoginStep::Done(_)));
    // Agents wait a moment after start before their first read.
    let mut inbox = serde_json::Value::Null;
    for _ in 0..40 {
        tokio::time::sleep(Duration::from_millis(200)).await;
        inbox = o.inbox(false, None, "", 50).await.unwrap();
        if inbox.as_array().is_some_and(|a| !a.is_empty()) {
            break;
        }
    }
    let t = &inbox.as_array().unwrap()[0];
    assert_eq!(t["title"], "fix the build", "{inbox}");
    assert!(t["subtitle"].as_str().unwrap_or_default().contains("waiting on you"), "{inbox}");
    let thread = t["id"].as_str().unwrap().to_owned();

    o.send(&thread, "now add a test", None, Duration::from_secs(5)).await.unwrap();
    let mut texts = Vec::new();
    for _ in 0..10 {
        tokio::time::sleep(Duration::from_millis(600)).await;
        let r = o.read(&thread, 20, false).await.unwrap();
        texts = r["messages"].as_array().unwrap().iter().filter_map(|m| m["text"].as_str().map(str::to_owned)).collect();
        if texts.iter().any(|t| t == "On it.") {
            break;
        }
    }
    assert!(texts.contains(&"On it.".to_owned()), "{texts:?}");
    // The echo of what was sent replaced the outbox copy rather than doubling it.
    assert_eq!(texts.iter().filter(|t| *t == "now add a test").count(), 1, "{texts:?}");

    // The keychain entry goes missing, or holds something else: still the agent, never
    // "Add the key again".
    let id = shhh_core::AccountId::new(Channel::Ai, "claude-code");
    let live = || async {
        for _ in 0..20 {
            tokio::time::sleep(Duration::from_millis(150)).await;
            let a = o.engine.accounts().await.unwrap();
            if let Some(a) = a.iter().find(|a| a.id == id) {
                if a.state == shhh_core::AccountState::Live {
                    return Ok(());
                }
                if let shhh_core::AccountState::NeedsSignIn(r) = &a.state {
                    return Err(r.clone());
                }
            }
        }
        Err("never went live".into())
    };
    for stray in [None, Some(&br#"{"provider":"claude"}"#[..])] {
        match stray {
            None => secrets.delete(id.as_str()).unwrap(),
            Some(b) => secrets.put(id.as_str(), b).unwrap(),
        }
        o.engine.stop_account(&id);
        o.engine.start_account(&id);
        live().await.unwrap();
    }

    // Removed by hand: a fresh start leaves it removed; adding it again clears that.
    unsafe { std::env::set_var("SHHH_DATA_DIR", &dir) };
    o.remove(id.as_str(), true).await.unwrap();
    shhh_app::backend::add_local_agents(&o.engine, &dir).await;
    assert!(!o.engine.accounts().await.unwrap().iter().any(|a| a.id == id));
    shhh_app::backend::note_added(Channel::Ai, Some("claude-code"));
    // An old "added once" marker no longer keeps it away.
    std::fs::write(dir.join("added-claude-code"), b"").unwrap();
    shhh_app::backend::add_local_agents(&o.engine, &dir).await;
    live().await.unwrap();
}
