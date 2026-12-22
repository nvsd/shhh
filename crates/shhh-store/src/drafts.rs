//! What is written but not sent: the text in each thread's composer.

use rusqlite::{OptionalExtension, params};
use shhh_core::ThreadId;

use crate::triage::keep;
use crate::{Result, Store};

impl Store {
    pub fn set_draft(&self, thread: &ThreadId, body: &str, ai: bool) -> Result<()> {
        if body.is_empty() {
            self.conn
                .execute("DELETE FROM drafts WHERE thread_id = ?1", params![thread.0])?;
        } else {
            self.conn.execute(
                "INSERT INTO drafts (thread_id, body, ai) VALUES (?1, ?2, ?3)
                 ON CONFLICT (thread_id) DO UPDATE SET body = ?2, ai = ?3",
                params![thread.0, body, ai],
            )?;
            keep(&self.conn, &thread.0)?;
        }
        Ok(())
    }

    /// Saves a draft along with its serialized span-level amber provenance JSON.
    pub fn set_draft_spans(
        &self,
        thread: &ThreadId,
        body: &str,
        ai: bool,
        spans_json: Option<&str>,
    ) -> Result<()> {
        if body.is_empty() {
            self.conn
                .execute("DELETE FROM drafts WHERE thread_id = ?1", params![thread.0])?;
        } else {
            self.conn.execute(
                "INSERT INTO drafts (thread_id, body, ai, spans) VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT (thread_id) DO UPDATE SET body = ?2, ai = ?3, spans = ?4",
                params![thread.0, body, ai, spans_json],
            )?;
            keep(&self.conn, &thread.0)?;
        }
        Ok(())
    }

    /// Returns `(body, ai, spans_json)` for a thread's saved draft.
    pub fn draft_spans(&self, thread: &ThreadId) -> Result<Option<(String, bool, Option<String>)>> {
        let row = self
            .conn
            .query_row(
                "SELECT body, ai, spans FROM drafts WHERE thread_id = ?1",
                params![thread.0],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?;
        Ok(row)
    }

    /// The saved draft and whether an AI wrote it.
    pub fn draft(&self, thread: &ThreadId) -> Result<Option<(String, bool)>> {
        Ok(self
            .conn
            .query_row(
                "SELECT body, ai FROM drafts WHERE thread_id = ?1",
                params![thread.0],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?)
    }
}
