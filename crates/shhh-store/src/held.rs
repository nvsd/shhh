//! Sends that wait a moment in the outbox, so undo can still take them back.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use rusqlite::{OptionalExtension, params};
use shhh_core::ThreadId;

use crate::{Result, Store, refresh_preview};

/// Unix time in milliseconds, which `outbox.hold_until` counts in.
pub(crate) fn now_ms() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis() as i64
}

impl Store {
    /// Keeps a queued message in the outbox for `hold` before it goes out.
    pub fn hold_send(&self, local_id: &str, hold: Duration) -> Result<()> {
        self.conn.execute(
            "UPDATE outbox SET hold_until = ?2 WHERE local_id = ?1 AND state = 'queued'",
            params![local_id, now_ms() + hold.as_millis() as i64],
        )?;
        Ok(())
    }

    /// How long until the next held message may go out, if one is waiting.
    pub fn next_held(&self) -> Result<Option<Duration>> {
        let now = now_ms();
        let at: Option<i64> = self.conn.query_row(
            "SELECT min(hold_until) FROM outbox WHERE state = 'queued' AND hold_until > ?1",
            params![now],
            |r| r.get(0),
        )?;
        Ok(at.map(|at| Duration::from_millis((at - now).max(0) as u64)))
    }

    /// Takes back the last message queued for `thread`, as if it was never sent, and returns
    /// what it said. `None` when it has already gone out.
    pub fn recall(&mut self, thread: &ThreadId) -> Result<Option<String>> {
        let tx = self.conn.transaction()?;
        let row: Option<(String, String)> = tx
            .query_row(
                "SELECT o.local_id, o.body FROM outbox o JOIN messages m ON m.local_id = o.local_id
                 WHERE o.thread_id = ?1 AND o.state = 'queued' ORDER BY m.seq DESC LIMIT 1",
                params![thread.0],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let Some((local, body)) = row else { return Ok(None) };
        tx.execute("DELETE FROM outbox WHERE local_id = ?1", params![local])?;
        tx.execute("DELETE FROM messages WHERE local_id = ?1", params![local])?;
        // The thread goes back to where its newest message puts it.
        tx.execute(
            "UPDATE threads SET last_activity = coalesce(
                 (SELECT max(sent_at) FROM messages WHERE thread_id = ?1), last_activity) WHERE id = ?1",
            params![thread.0],
        )?;
        refresh_preview(&tx, &thread.0)?;
        tx.commit()?;
        Ok(Some(body))
    }
}
