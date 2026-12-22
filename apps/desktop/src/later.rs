//! Brings conversations put off with Later back to the Inbox when their time comes.

use std::time::Duration;

use shhh_sync::EngineHandle;
use tokio::sync::broadcast::error::RecvError;

/// The longest wait while something is put off. Timers stop while a Mac sleeps, so the wall
/// clock is read again at least this often.
const LOOK_AGAIN: Duration = Duration::from_secs(60);

/// Runs until the engine stops. With nothing put off it only listens for changes.
pub async fn run(engine: EngineHandle) {
    let mut changes = engine.subscribe();
    loop {
        let now = shhh_core::now_unix();
        let wait = match engine.return_due(now).await {
            Ok(next) => next.map(|at| Duration::from_secs(at.saturating_sub(now)).min(LOOK_AGAIN)),
            Err(shhh_sync::EngineError::Stopped) => return,
            Err(e) => {
                tracing::warn!(error = %e, "couldn't bring back conversations put off");
                Some(LOOK_AGAIN)
            }
        };
        let changed = match wait {
            Some(wait) => match tokio::time::timeout(wait, changes.recv()).await {
                Ok(changed) => changed,
                Err(_) => continue,
            },
            None => changes.recv().await,
        };
        if matches!(changed, Err(RecvError::Closed)) {
            return;
        }
    }
}
