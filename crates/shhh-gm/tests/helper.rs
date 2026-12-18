//! Talks to the real Go helper when it was built (skips quietly otherwise).

use serde_json::json;
use shhh_gm::helper::{Helper, locate};

#[tokio::test]
async fn helper_answers_and_rejects_a_bad_session() {
    if locate().is_none() {
        eprintln!("shhh-gm helper not built; skipping");
        return;
    }
    let (h, mut events) = Helper::spawn().await.expect("spawn");
    let hello = tokio::time::timeout(std::time::Duration::from_secs(10), events.recv())
        .await
        .expect("hello in time")
        .expect("event");
    assert_eq!(hello.event, "hello");
    let err = h.call("nope", json!({})).await.unwrap_err();
    assert!(err.contains("nope") || err.contains("unknown"), "{err}");
    let err = h.call("send", json!({"conversation_id": "1", "text": "x"})).await.unwrap_err();
    assert!(!err.is_empty());
}
