//! Where a thread stands with the person: pinned, muted, read, archived, put off or kept in
//! the Inbox ([`Triage`]).

use rusqlite::params;
use shhh_core::ThreadId;

use crate::{Result, Store, Triage};

impl Store {
    pub fn set_pinned(&self, thread: &ThreadId, pinned: bool) -> Result<()> {
        self.conn.execute(
            "UPDATE threads SET pinned = ?2 WHERE id = ?1",
            params![thread.0, pinned],
        )?;
        Ok(())
    }

    pub fn set_muted(&self, thread: &ThreadId, muted: bool) -> Result<()> {
        self.conn.execute(
            "UPDATE threads SET muted = ?2 WHERE id = ?1",
            params![thread.0, muted],
        )?;
        Ok(())
    }

    /// Archiving takes a thread out of the Inbox; bringing it back keeps it there.
    pub fn set_archived(&self, thread: &ThreadId, archived: bool) -> Result<()> {
        self.set_triage(thread, if archived { Triage::Archived } else { Triage::Kept })
    }

    /// Puts a thread exactly where `triage` says, as undo does.
    pub fn set_triage(&self, thread: &ThreadId, triage: Triage) -> Result<()> {
        let (state, later) = triage.columns();
        self.conn.execute(
            "UPDATE threads SET archived = ?2, later = ?3 WHERE id = ?1",
            params![thread.0, state, later],
        )?;
        Ok(())
    }

    /// Brings back every thread put off until `now` or earlier, each at its own time.
    pub fn return_due(&self, now: u64) -> Result<Vec<ThreadId>> {
        let mut stmt = self.conn.prepare_cached(
            "UPDATE threads SET archived = 4 WHERE archived = 3 AND later <= ?1 RETURNING id",
        )?;
        let ids = stmt.query_map(params![now as i64], |r| r.get(0).map(ThreadId))?;
        Ok(ids.collect::<rusqlite::Result<_>>()?)
    }

    /// When the next thread put off comes back, if any is.
    pub fn next_due(&self) -> Result<Option<u64>> {
        let at: Option<i64> =
            self.conn.query_row("SELECT min(later) FROM threads WHERE archived = 3", [], |r| r.get(0))?;
        Ok(at.map(|v| v as u64))
    }

    /// The person acted on this thread here: it stays in the Inbox until they archive it.
    pub fn keep(&self, thread: &ThreadId) -> Result<()> {
        keep(&self.conn, &thread.0)
    }

    /// "Mark unread": the thread counts as one unread until it is opened again.
    pub fn mark_unread(&self, thread: &ThreadId) -> Result<()> {
        self.conn.execute(
            "UPDATE threads SET unread = max(unread, 1) WHERE id = ?1",
            params![thread.0],
        )?;
        Ok(())
    }
}

/// Keeps a thread in the Inbox ([`Triage::Kept`]) until it is archived. One that came back from
/// Later already stays, at the time it came back.
pub(crate) fn keep(conn: &rusqlite::Connection, thread: &str) -> Result<()> {
    let (kept, _) = Triage::Kept.columns();
    conn.execute(
        "UPDATE threads SET archived = ?2, later = 0 WHERE id = ?1 AND archived != 4",
        params![thread, kept],
    )?;
    Ok(())
}
