//! Where a thread stands with the person: pinned, muted, read, archived or kept in the Inbox
//! ([`Triage`]).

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
        let triage = if archived { Triage::Archived } else { Triage::Kept };
        self.conn.execute(
            "UPDATE threads SET archived = ?2 WHERE id = ?1",
            params![thread.0, triage.column()],
        )?;
        Ok(())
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

/// Keeps a thread in the Inbox ([`Triage::Kept`]) until it is archived.
pub(crate) fn keep(conn: &rusqlite::Connection, thread: &str) -> Result<()> {
    conn.execute("UPDATE threads SET archived = ?2 WHERE id = ?1", params![thread, Triage::Kept.column()])?;
    Ok(())
}
