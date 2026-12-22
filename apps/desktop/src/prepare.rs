//! Gets new messages ready in the background: as each one arrives, the picked AI account
//! decides whether it needs the person and writes the reply they can send with one key
//! ([`shhh_ai::prepare`]). Coding agents get the same when they finish a turn.
//!
//! Only what arrives is read, never the backlog, and never a private or muted conversation. When
//! nothing could be got ready, an unread message simply counts as needing the person.

use std::collections::HashMap;
use std::sync::Arc;

use shhh_core::model::MessageId;
use shhh_core::{Channel, ThreadId};
use shhh_store::Store;
use shhh_sync::EngineHandle;
use tokio::sync::broadcast::error::RecvError;
use tokio::task::JoinSet;

use crate::ops::Ops;

/// How many conversations are read at once, so a busy moment doesn't crowd out the app's own
/// work. The rest wait their turn.
const AT_ONCE: usize = 4;
/// The most conversations whose last try is remembered.
const REMEMBERED: usize = 1024;

/// A conversation that has something to get ready.
struct Job {
    thread: ThreadId,
    message: MessageId,
    agent: bool,
}

/// How far a conversation's newest message has got.
enum Try {
    /// The AI is reading this message.
    Reading(MessageId),
    /// Something newer arrived while it was: read again once it's done.
    Outdated,
    /// This message was read, or couldn't be. It isn't tried again.
    Done(MessageId),
}

/// Runs until the engine stops.
pub async fn run(engine: EngineHandle) {
    let mut changes = engine.subscribe();
    let mut tries: HashMap<ThreadId, Try> = HashMap::new();
    let mut running: JoinSet<(ThreadId, MessageId)> = JoinSet::new();
    let slots = Arc::new(tokio::sync::Semaphore::new(AT_ONCE));
    loop {
        let look = tokio::select! {
            changed = changes.recv() => match changed {
                Ok(ch) => {
                    for gone in &ch.gone {
                        tries.remove(gone);
                    }
                    let (threads, fresh) = (ch.threads.clone(), ch.fresh.clone());
                    if threads.is_empty() && fresh.is_empty() {
                        continue;
                    }
                    engine.query(move |s| jobs(s, threads, &fresh)).await
                }
                // What was missed still counts as needing the person while it's unread.
                Err(RecvError::Lagged(_)) => continue,
                Err(RecvError::Closed) => return,
            },
            Some(done) = running.join_next() => {
                let Ok((thread, message)) = done else { continue };
                match tries.insert(thread.clone(), Try::Done(message)) {
                    Some(Try::Outdated) => engine.query(move |s| job(s, &thread).into_iter().collect()).await,
                    _ => continue,
                }
            }
        };
        for job in look {
            match tries.get_mut(&job.thread) {
                Some(Try::Reading(m) | Try::Done(m)) if *m == job.message => continue,
                Some(t @ Try::Reading(_)) => {
                    *t = Try::Outdated;
                    continue;
                }
                Some(Try::Outdated) => continue,
                Some(Try::Done(_)) | None => {}
            }
            if tries.len() >= REMEMBERED {
                tries.retain(|_, t| !matches!(t, Try::Done(_)));
            }
            tries.insert(job.thread.clone(), Try::Reading(job.message.clone()));
            let (engine, slots) = (engine.clone(), slots.clone());
            running.spawn(async move {
                let _slot = slots.acquire_owned().await;
                read(&engine, &job).await;
                (job.thread, job.message)
            });
        }
    }
}

/// Has the AI read one conversation and keeps what it got ready.
async fn read(engine: &EngineHandle, job: &Job) {
    // No AI account yet: there is nobody to ask, and nothing to report.
    let Ok(model) = Ops::new(engine.clone()).picked().await else { return };
    match shhh_ai::prepare::prepare(&model, engine, &job.thread, job.agent).await {
        Ok(ready) => {
            if let Err(e) = engine.set_prepared(&job.thread, &job.message, ready).await {
                tracing::warn!(error = %e, "couldn't keep a prepared reply");
            }
        }
        Err(e) => tracing::warn!(error = %e, "couldn't get a reply ready"),
    }
}

/// What to get ready after a change: people's new messages, and agents that finished a turn.
fn jobs(s: &Store, threads: std::collections::BTreeSet<ThreadId>, fresh: &[MessageId]) -> Vec<Job> {
    let mut from: Vec<ThreadId> = fresh.iter().filter_map(|m| s.message(m).ok().flatten()).map(|m| m.thread).collect();
    from.extend(threads.into_iter().filter(|t| t.split().and_then(|(a, _)| a.channel()) == Some(Channel::Ai)));
    from.sort_unstable();
    from.dedup();
    from.iter().filter_map(|t| job(s, t)).collect()
}

/// What `thread` has to get ready, if anything.
fn job(s: &Store, thread: &ThreadId) -> Option<Job> {
    let row = s.thread(thread).ok().flatten()?;
    if row.private || row.muted || row.prepared.is_some() || row.preview_from_me {
        return None;
    }
    let agent = row.channel == Channel::Ai;
    if agent {
        // Ordinary AI chats answer the person; only a coding agent waits on them.
        shhh_ai::agents::Agent::from_key(row.account.who())?;
        if shhh_ai::agents::Activity::from_subtitle(&row.subtitle) != Some(shhh_ai::agents::Activity::Waiting) {
            return None;
        }
    }
    // What was already there when the account was connected isn't new.
    if row.last_activity < s.connected_at(&row.account).ok().flatten()? {
        return None;
    }
    let newest = s.messages(thread, None, 1).ok()?.pop()?;
    (!newest.from_me).then(|| Job { thread: thread.clone(), message: newest.id, agent })
}
