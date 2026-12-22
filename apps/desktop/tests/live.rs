//! The window's backend bridge against the sandbox network: sign in from the window's connect
//! flow, see the inbox arrive, open a conversation, send, and see the reply. Runs offline.

use std::time::{Duration, Instant};

use shhh_app::live::{Bridge, Cmd, Reads, Update};
use shhh_core::{Channel, ThreadId};

fn wait(b: &Bridge, secs: u64, mut done: impl FnMut(&Update) -> bool) -> bool {
    let until = Instant::now() + Duration::from_secs(secs);
    while Instant::now() < until {
        for u in b.drain() {
            if done(&u) {
                return true;
            }
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    false
}

#[test]
fn sign_in_send_and_receive_through_the_bridge() {
    let dir = std::env::temp_dir().join(format!("shhh-live-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    // SAFETY: set before any other thread of this test binary reads the environment.
    unsafe { std::env::set_var("SHHH_DATA_DIR", &dir) };

    let b = Bridge::start();
    assert!(wait(&b, 20, |u| matches!(u, Update::Data { .. })), "the first snapshot arrives");
    b.send(Cmd::Login(Channel::Other, None));
    let mut unread: Vec<ThreadId> = Vec::new();
    assert!(
        wait(&b, 20, |u| match u {
            Update::Data { accounts, convos } if !accounts.is_empty() && convos.len() >= 5 => {
                unread = convos.iter().filter(|c| c.unread > 0).map(|c| c.id.clone()).collect();
                true
            }
            _ => false,
        }),
        "signing in fills the inbox"
    );

    // Passing over a conversation (J/K) doesn't mark it read; staying on one does.
    assert!(unread.len() >= 2, "the sandbox has unread conversations: {unread:?}");
    let (passed, stayed) = (unread[0].clone(), unread[1].clone());
    b.send(Cmd::Open(passed.clone(), Reads::Dwelling));
    b.send(Cmd::Open(stayed.clone(), Reads::Dwelling));
    let mut read = Vec::new();
    assert!(
        wait(&b, 10, |u| {
            if let Update::Read(t) = u {
                read.push(t.clone());
            }
            read.contains(&stayed)
        }),
        "the conversation left on screen counts as read"
    );
    assert!(!read.contains(&passed), "the one passed over was not marked read");

    let alex = ThreadId("other:sandbox/dc-alex".into());
    b.send(Cmd::Open(alex.clone(), Reads::Now));
    b.send(Cmd::Send(alex.clone(), "on my way".into(), Vec::new()));
    assert!(
        wait(&b, 20, |u| matches!(u, Update::Messages { thread, msgs } if thread == &alex
            && msgs.iter().any(|m| m.text == "Got it: on my way"))),
        "the reply shows in the open conversation"
    );

    b.send(Cmd::Triage(vec![(alex.clone(), shhh_store::Triage::Archived)]));
    assert!(
        wait(&b, 10, |u| matches!(u, Update::Data { convos, .. } if convos.iter().any(|c| c.id == alex && c.archived()))),
        "archive reaches the store"
    );
    let _ = std::fs::remove_dir_all(&dir);
}
