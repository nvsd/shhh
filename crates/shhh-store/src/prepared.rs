//! Replies got ready for the person ([`Prepared`]), and the conversations that never go to an
//! AI ([`Store::set_private`]).

use rusqlite::{OptionalExtension, params};
use shhh_core::model::MessageId;
use shhh_core::{Prepared, ThreadId};

use crate::{Result, Store};

impl Store {
    /// Keeps `prepared` as the answer to `message`, in place of whatever was ready before.
    /// Nothing is kept for a private thread, or when a newer message came in meanwhile.
    pub fn set_prepared(&self, thread: &ThreadId, message: &MessageId, prepared: &Prepared) -> Result<()> {
        if self.is_private(thread)? || self.newest(thread)?.as_ref() != Some(message) {
            return Ok(());
        }
        let body = serde_json::to_string(prepared).unwrap_or_default();
        self.conn.execute(
            "INSERT INTO prepared (thread_id, message_id, body) VALUES (?1, ?2, ?3)
             ON CONFLICT (thread_id) DO UPDATE SET message_id = ?2, body = ?3",
            params![thread.0, message.0, body],
        )?;
        Ok(())
    }

    /// The newest message in a thread, whoever sent it.
    pub fn newest(&self, thread: &ThreadId) -> Result<Option<MessageId>> {
        Ok(self
            .conn
            .query_row(
                "SELECT id FROM messages WHERE thread_id = ?1 ORDER BY sent_at DESC, seq DESC LIMIT 1",
                params![thread.0],
                |r| r.get(0).map(MessageId),
            )
            .optional()?)
    }

    /// Keeps a thread away from every AI, or lets it back. Going private also throws away what
    /// was got ready for it.
    pub fn set_private(&self, thread: &ThreadId, private: bool) -> Result<()> {
        self.conn.execute("UPDATE threads SET private = ?2 WHERE id = ?1", params![thread.0, private])?;
        if private {
            self.conn.execute("DELETE FROM prepared WHERE thread_id = ?1", params![thread.0])?;
        }
        Ok(())
    }

    /// Every thread kept away from AI.
    pub fn private_threads(&self) -> Result<Vec<ThreadId>> {
        let mut stmt = self.conn.prepare_cached("SELECT id FROM threads WHERE private = 1")?;
        let ids = stmt.query_map([], |r| r.get(0).map(ThreadId))?;
        Ok(ids.collect::<rusqlite::Result<_>>()?)
    }

    pub fn is_private(&self, thread: &ThreadId) -> Result<bool> {
        Ok(self
            .conn
            .query_row("SELECT private FROM threads WHERE id = ?1", params![thread.0], |r| r.get(0))
            .optional()?
            .unwrap_or(false))
    }

    /// When an account was connected (unix seconds), so what came before isn't treated as new.
    pub fn connected_at(&self, account: &shhh_core::model::AccountId) -> Result<Option<u64>> {
        let at: Option<i64> = self
            .conn
            .query_row("SELECT created_at FROM accounts WHERE id = ?1", params![account.0], |r| r.get(0))
            .optional()?;
        Ok(at.map(|v| v as u64))
    }
}
