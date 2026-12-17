//! Shhh's local database, the single source of truth every screen reads.
//!
//! One SQLite file (encrypted with SQLCipher when the `sqlcipher` feature is on, with a key the
//! app keeps in the keychain), WAL mode, numbered migrations, and an FTS5 index over message
//! text kept in step by triggers. Attachments live beside it in `blobs/<sha256>`.
//!
//! Only the sync engine's writer task calls [`Store::apply`] and the outbox methods; readers
//! open their own [`Store`] on the same file.

#![forbid(unsafe_code)]

mod schema;

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use rusqlite::{Connection, OptionalExtension, Transaction, params};
use sha2::{Digest, Sha256};
use shhh_core::event::{Envelope, Event, MessageUpsert, ThreadUpsert};
use shhh_core::model::{
    Account, AccountId, AccountState, HistoryTurn, MessageId, MessageStatus, Part, Participant,
    Reaction, ThreadKind, plain_text,
};
use shhh_core::{Channel, ThreadId, now_unix};

#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error("database: {0}")]
    Sql(#[from] rusqlite::Error),
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
    #[error("not found: {0}")]
    NotFound(String),
    #[error("the database key is wrong or the file is not a Shhh database")]
    BadKey,
}

pub type Result<T> = std::result::Result<T, StoreError>;

/// What one [`Store::apply`] changed, so the UI re-reads only those rows.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Changes {
    pub threads: BTreeSet<ThreadId>,
    pub accounts: BTreeSet<AccountId>,
    /// Threads removed outright.
    pub gone: BTreeSet<ThreadId>,
    /// Typing indicators, which are not stored.
    pub typing: Vec<(ThreadId, String)>,
    /// Secrets to write to the keychain. Never stored here.
    pub secrets: Vec<(AccountId, Vec<u8>)>,
    /// Incoming messages that are new and unread, for notifications.
    pub fresh: Vec<MessageId>,
    /// Threads started here that now live under the network's id: (old, new).
    pub moved: Vec<(ThreadId, ThreadId)>,
}

impl Changes {
    pub fn is_empty(&self) -> bool {
        self.threads.is_empty()
            && self.accounts.is_empty()
            && self.gone.is_empty()
            && self.typing.is_empty()
            && self.secrets.is_empty()
            && self.moved.is_empty()
    }

    pub fn merge(&mut self, other: Changes) {
        self.threads.extend(other.threads);
        self.accounts.extend(other.accounts);
        self.gone.extend(other.gone);
        self.typing.extend(other.typing);
        self.secrets.extend(other.secrets);
        self.fresh.extend(other.fresh);
        self.moved.extend(other.moved);
    }
}

/// A row of the thread list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ThreadSummary {
    pub id: ThreadId,
    pub account: AccountId,
    pub remote_id: String,
    pub channel: Channel,
    pub kind: ThreadKind,
    pub title: String,
    pub subtitle: String,
    pub unread: u32,
    pub pinned: bool,
    pub muted: bool,
    pub last_activity: u64,
    pub preview: String,
    pub preview_from_me: bool,
    /// Archived: out of the Inbox until a new message brings it back (unless muted).
    pub archived: bool,
    /// The unsent text in its composer, if any.
    pub draft: Option<String>,
    /// Whether one of my messages in it failed to send.
    pub failed: bool,
    /// Who wrote the newest message that isn't mine ("" when none).
    pub sender: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoredMessage {
    pub id: MessageId,
    pub thread: ThreadId,
    pub remote_id: String,
    pub local_id: Option<String>,
    pub sender: Option<String>,
    pub sender_name: String,
    pub from_me: bool,
    pub sent_at: u64,
    pub text: String,
    pub parts: Vec<Part>,
    pub status: MessageStatus,
    pub edited_at: Option<u64>,
    pub reply_to: Option<String>,
    pub reactions: Vec<Reaction>,
    pub ai: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SearchHit {
    pub message: MessageId,
    pub thread: ThreadId,
    pub thread_title: String,
    pub channel: Channel,
    pub sender_name: String,
    pub from_me: bool,
    pub sent_at: u64,
    /// Matched text with the hit wrapped in `[` `]`.
    pub snippet: String,
}

/// An outbox row ready to hand to its connector.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OutboxItem {
    pub local_id: String,
    pub account: AccountId,
    pub thread: ThreadId,
    pub remote_thread: String,
    pub body: String,
    pub reply_to: Option<String>,
    pub attempts: u32,
    pub attachments: Vec<shhh_core::connector::OutgoingAttachment>,
}

/// Which threads the list shows.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct InboxQuery {
    pub unread_only: bool,
    /// `Some(false)`: the Inbox (not archived). `Some(true)`: only archived. `None`: both.
    pub archived: Option<bool>,
    pub channel: Option<Channel>,
    pub account: Option<AccountId>,
    /// Free text matched against titles, subtitles, participants and message text.
    pub text: String,
    pub limit: u32,
    /// Skip this many rows (paging).
    pub offset: u32,
}

pub struct Store {
    conn: Connection,
    blobs: Option<PathBuf>,
}

impl Store {
    /// Opens (creating if needed) the database at `path`, with `blobs/` beside it. With the
    /// `sqlcipher` feature, `key` encrypts it; pass the same key every time.
    pub fn open(path: &Path, key: Option<&[u8]>) -> Result<Store> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let conn = Connection::open(path)?;
        let blobs = path.with_file_name("blobs");
        let mut store = Store {
            conn,
            blobs: Some(blobs),
        };
        store.init(key)?;
        Ok(store)
    }

    pub fn open_in_memory() -> Result<Store> {
        let mut store = Store {
            conn: Connection::open_in_memory()?,
            blobs: None,
        };
        store.init(None)?;
        Ok(store)
    }

    fn init(&mut self, key: Option<&[u8]>) -> Result<()> {
        if let Some(key) = key
            && cfg!(feature = "sqlcipher") {
                let hex: String = key.iter().map(|b| format!("{b:02x}")).collect();
                self.conn
                    .execute_batch(&format!("PRAGMA key = \"x'{hex}'\";"))?;
            }
        // A wrong key shows up on the first real read.
        if self
            .conn
            .query_row("SELECT count(*) FROM sqlite_master", [], |r| r.get::<_, i64>(0))
            .is_err()
        {
            return Err(StoreError::BadKey);
        }
        self.conn.execute_batch(
            "PRAGMA journal_mode = WAL;
             PRAGMA synchronous = NORMAL;
             PRAGMA foreign_keys = ON;
             PRAGMA busy_timeout = 5000;",
        )?;
        self.migrate()?;
        self.drop_echoed_copies()
    }

    /// Earlier builds could keep both our copy of a sent message and the network's echo of it
    /// (the echo carried no tmp id). Drops our copy wherever the echo is already here.
    fn drop_echoed_copies(&mut self) -> Result<()> {
        self.conn.execute_batch(
            "DELETE FROM messages WHERE from_me = 1 AND remote_id LIKE 'local:%' AND status != 'failed'
               AND EXISTS (SELECT 1 FROM messages e WHERE e.thread_id = messages.thread_id
                   AND e.from_me = 1 AND e.remote_id NOT LIKE 'local:%'
                   AND e.body_text = messages.body_text AND abs(e.sent_at - messages.sent_at) <= 300);
             DELETE FROM outbox WHERE state != 'queued'
               AND local_id NOT IN (SELECT local_id FROM messages WHERE local_id IS NOT NULL);",
        )?;
        Ok(())
    }

    fn migrate(&mut self) -> Result<()> {
        let version: i64 = self.conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
        for (i, sql) in schema::MIGRATIONS.iter().enumerate().skip(version as usize) {
            let tx = self.conn.transaction()?;
            tx.execute_batch(sql)?;
            tx.execute_batch(&format!("PRAGMA user_version = {}", i + 1))?;
            tx.commit()?;
        }
        Ok(())
    }

    pub fn schema_version(&self) -> Result<i64> {
        Ok(self.conn.query_row("PRAGMA user_version", [], |r| r.get(0))?)
    }

    // ---- accounts ------------------------------------------------------------------------

    /// Adds an account or updates its label and handle (signing in again to the same address).
    pub fn upsert_account(&self, a: &Account) -> Result<()> {
        self.conn.execute(
            "INSERT INTO accounts (id, channel, label, handle, state, state_detail, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
             ON CONFLICT (id) DO UPDATE SET label = ?3, handle = ?4, state = ?5, state_detail = ?6",
            params![
                a.id.0,
                a.channel.key(),
                a.label,
                a.handle,
                a.state.key(),
                a.state.detail(),
                now_unix() as i64
            ],
        )?;
        Ok(())
    }

    pub fn accounts(&self) -> Result<Vec<Account>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, channel, label, handle, state, state_detail FROM accounts
             ORDER BY created_at, id",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok(Account {
                id: AccountId(r.get(0)?),
                channel: Channel::from_key(&r.get::<_, String>(1)?).unwrap_or(Channel::Other),
                label: r.get(2)?,
                handle: r.get(3)?,
                state: AccountState::from_parts(&r.get::<_, String>(4)?, r.get(5)?),
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn account(&self, id: &AccountId) -> Result<Option<Account>> {
        Ok(self.accounts()?.into_iter().find(|a| &a.id == id))
    }

    pub fn set_account_state(&self, id: &AccountId, state: &AccountState) -> Result<()> {
        self.conn.execute(
            "UPDATE accounts SET state = ?2, state_detail = ?3 WHERE id = ?1",
            params![id.0, state.key(), state.detail()],
        )?;
        Ok(())
    }

    /// Removes an account and, through foreign keys, all its threads and messages.
    pub fn remove_account(&self, id: &AccountId) -> Result<()> {
        self.conn
            .execute("DELETE FROM accounts WHERE id = ?1", params![id.0])?;
        Ok(())
    }

    pub fn cursor(&self, id: &AccountId) -> Result<Option<String>> {
        Ok(self
            .conn
            .query_row("SELECT cursor FROM accounts WHERE id = ?1", params![id.0], |r| {
                r.get(0)
            })
            .optional()?
            .flatten())
    }

    // ---- applying events -----------------------------------------------------------------

    /// Applies a batch of connector events in one transaction. Upserts by remote id, so a
    /// replayed or duplicated event changes nothing.
    pub fn apply(&mut self, batch: &[Envelope]) -> Result<Changes> {
        let mut changes = Changes::default();
        let tx = self.conn.transaction()?;
        for env in batch {
            apply_one(&tx, env, &mut changes)?;
        }
        tx.commit()?;
        Ok(changes)
    }

    // ---- outbox --------------------------------------------------------------------------

    /// Writes a pending message and its outbox row. Returns the outbox id and the message id
    /// the UI shows at once (in quieter ink until it is sent).
    pub fn enqueue_send(
        &mut self,
        thread: &ThreadId,
        body: &str,
        reply_to: Option<&str>,
    ) -> Result<(String, MessageId)> {
        self.enqueue_send_with_attachments(thread, body, reply_to, &[])
    }

    pub fn enqueue_send_with_attachments(
        &mut self,
        thread: &ThreadId,
        body: &str,
        reply_to: Option<&str>,
        attachments: &[shhh_core::connector::OutgoingAttachment],
    ) -> Result<(String, MessageId)> {
        let (account, _) = thread
            .split()
            .ok_or_else(|| StoreError::NotFound(thread.0.clone()))?;
        let local = shhh_core::local_id();
        let remote = format!("local:{local}");
        let id = MessageId::scoped(&account, &remote);
        let now = now_unix();
        let tx = self.conn.transaction()?;
        let exists: bool = tx
            .query_row("SELECT 1 FROM threads WHERE id = ?1", params![thread.0], |_| Ok(true))
            .optional()?
            .unwrap_or(false);
        if !exists {
            return Err(StoreError::NotFound(thread.0.clone()));
        }
        let mut msg_parts = Vec::new();
        if !body.is_empty() {
            msg_parts.push(Part::text(body));
        }
        for a in attachments {
            let size = std::fs::metadata(&a.path).map(|m| m.len()).unwrap_or(0);
            msg_parts.push(Part::Attachment {
                remote: format!("file:{}", a.path),
                name: a.name.clone(),
                mime: a.mime.clone(),
                size,
                sha256: None,
            });
        }
        if msg_parts.is_empty() {
            msg_parts.push(Part::text(body));
        }
        let parts = serde_json::to_string(&msg_parts).unwrap_or_default();
        let att_json = serde_json::to_string(attachments).unwrap_or_else(|_| "[]".into());
        let preview = if !body.is_empty() {
            body.to_owned()
        } else {
            attachments.first().map(|a| a.name.clone()).unwrap_or_default()
        };
        tx.execute(
            "INSERT INTO messages (id, account_id, thread_id, remote_id, local_id, sender_name,
                 from_me, sent_at, body_text, parts, status, reply_to)
             VALUES (?1, ?2, ?3, ?4, ?5, '', 1, ?6, ?7, ?8, 'pending', ?9)",
            params![id.0, account.0, thread.0, remote, local, now as i64, preview, parts, reply_to],
        )?;
        tx.execute(
            "INSERT INTO outbox (local_id, account_id, thread_id, body, reply_to, created_at, attachments)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![local, account.0, thread.0, body, reply_to, now as i64, att_json],
        )?;
        bump_thread(&tx, &thread.0, now, &preview, true)?;
        tx.execute(
            "UPDATE threads SET unread = 0, read_at = max(read_at, ?2) WHERE id = ?1",
            params![thread.0, now as i64],
        )?;
        tx.execute("DELETE FROM drafts WHERE thread_id = ?1", params![thread.0])?;
        tx.commit()?;
        Ok((local, id))
    }

    /// Everything in the outbox, oldest first, with its state (`queued`, `sending`, `failed`).
    /// For status screens and debugging; doesn't change anything.
    pub fn outbox(&self) -> Result<Vec<(OutboxItem, String)>> {
        let mut stmt = self.conn.prepare(
            "SELECT o.local_id, o.account_id, o.thread_id, t.remote_id, o.body, o.reply_to,
                    o.attempts, o.state, o.attachments
             FROM outbox o JOIN threads t ON t.id = o.thread_id
             ORDER BY o.created_at, o.local_id",
        )?;
        let rows = stmt
            .query_map([], |r| {
                let att: String = r.get(8)?;
                Ok((
                    OutboxItem {
                        local_id: r.get(0)?,
                        account: AccountId(r.get(1)?),
                        thread: ThreadId(r.get(2)?),
                        remote_thread: r.get(3)?,
                        body: r.get(4)?,
                        reply_to: r.get(5)?,
                        attempts: r.get(6)?,
                        attachments: serde_json::from_str(&att).unwrap_or_default(),
                    },
                    r.get::<_, String>(7)?,
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// Per account: (threads, unread threads, messages).
    pub fn stats(&self) -> Result<Vec<(AccountId, u64, u64, u64)>> {
        let mut stmt = self.conn.prepare(
            "SELECT a.id,
                    (SELECT COUNT(*) FROM threads t WHERE t.account_id = a.id),
                    (SELECT COUNT(*) FROM threads t WHERE t.account_id = a.id AND t.unread > 0),
                    (SELECT COUNT(*) FROM messages m JOIN threads t ON t.id = m.thread_id
                      WHERE t.account_id = a.id)
             FROM accounts a ORDER BY a.id",
        )?;
        let rows = stmt
            .query_map([], |r| {
                Ok((AccountId(r.get(0)?), r.get::<_, i64>(1)? as u64, r.get::<_, i64>(2)? as u64, r.get::<_, i64>(3)? as u64))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// Queued sends, oldest first, and marks them in flight.
    pub fn take_outbox(&mut self, limit: u32) -> Result<Vec<OutboxItem>> {
        let tx = self.conn.transaction()?;
        let items = {
            let mut stmt = tx.prepare(
                "SELECT o.local_id, o.account_id, o.thread_id, t.remote_id, o.body, o.reply_to,
                        o.attempts, o.attachments
                 FROM outbox o JOIN threads t ON t.id = o.thread_id
                 WHERE o.state = 'queued' ORDER BY o.created_at, o.local_id LIMIT ?1",
            )?;
            stmt.query_map(params![limit], |r| {
                let att: String = r.get(7)?;
                Ok(OutboxItem {
                    local_id: r.get(0)?,
                    account: AccountId(r.get(1)?),
                    thread: ThreadId(r.get(2)?),
                    remote_thread: r.get(3)?,
                    body: r.get(4)?,
                    reply_to: r.get(5)?,
                    attempts: r.get(6)?,
                    attachments: serde_json::from_str(&att).unwrap_or_default(),
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?
        };
        for it in &items {
            tx.execute(
                "UPDATE outbox SET state = 'sending', attempts = attempts + 1 WHERE local_id = ?1",
                params![it.local_id],
            )?;
        }
        tx.commit()?;
        Ok(items)
    }

    /// The network took it: drop the outbox row and mark the message sent (with its real id).
    pub fn mark_sent(
        &mut self,
        local_id: &str,
        remote_id: Option<&str>,
        sent_at: u64,
    ) -> Result<Option<ThreadId>> {
        let tx = self.conn.transaction()?;
        let row: Option<(String, String, String)> = tx
            .query_row(
                "SELECT id, account_id, thread_id FROM messages WHERE local_id = ?1",
                params![local_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?;
        tx.execute("DELETE FROM outbox WHERE local_id = ?1", params![local_id])?;
        let Some((id, account, thread)) = row else {
            tx.commit()?;
            return Ok(None);
        };
        // The echo may already have arrived under the real id; then it owns that id.
        let taken = remote_id.is_some_and(|rid| {
            tx.query_row(
                "SELECT 1 FROM messages WHERE account_id = ?1 AND remote_id = ?2 AND id != ?3",
                params![account, rid, id],
                |_| Ok(()),
            )
            .optional()
            .ok()
            .flatten()
            .is_some()
        });
        match remote_id {
            Some(rid) if !taken => {
                let new_id = MessageId::scoped(&AccountId(account), rid);
                tx.execute(
                    "UPDATE messages SET id = ?2, remote_id = ?3, status = 'sent',
                         status_detail = NULL, sent_at = ?4 WHERE id = ?1",
                    params![id, new_id.0, rid, sent_at as i64],
                )?;
            }
            Some(_) => {
                tx.execute("DELETE FROM messages WHERE id = ?1", params![id])?;
            }
            None => {
                tx.execute(
                    "UPDATE messages SET status = 'sent', status_detail = NULL WHERE id = ?1",
                    params![id],
                )?;
            }
        }
        tx.commit()?;
        Ok(Some(ThreadId(thread)))
    }

    /// A thread started here reached the network as `remote`: everything in it moves to the
    /// network's thread (made from this one when it isn't here yet), and this one goes. Returns
    /// the thread's new id, or `None` when `local` is gone or already is `remote`.
    pub fn adopt_thread(&mut self, local: &ThreadId, remote: &str) -> Result<Option<ThreadId>> {
        let tx = self.conn.transaction()?;
        let account: Option<String> = tx
            .query_row("SELECT account_id FROM threads WHERE id = ?1", params![local.0], |r| r.get(0))
            .optional()?;
        let Some(account) = account else { return Ok(None) };
        let to = ThreadId::scoped(&AccountId(account), remote);
        if &to == local {
            return Ok(None);
        }
        let exists = tx
            .query_row("SELECT 1 FROM threads WHERE id = ?1", params![to.0], |_| Ok(()))
            .optional()?
            .is_some();
        if !exists {
            // A copy of the row under the new id; foreign keys keep the old one until it's empty.
            let cols: Vec<String> = tx
                .prepare("SELECT name FROM pragma_table_info('threads')")?
                .query_map([], |r| r.get(0))?
                .collect::<rusqlite::Result<_>>()?;
            let picks: Vec<&str> = cols
                .iter()
                .map(|c| match c.as_str() {
                    "id" => "?2",
                    "remote_id" => "?3",
                    other => other,
                })
                .collect();
            tx.execute(
                &format!(
                    "INSERT INTO threads ({}) SELECT {} FROM threads WHERE id = ?1",
                    cols.join(", "),
                    picks.join(", ")
                ),
                params![local.0, to.0, remote],
            )?;
        }
        tx.execute("UPDATE messages SET thread_id = ?2 WHERE thread_id = ?1", params![local.0, to.0])?;
        tx.execute("UPDATE outbox SET thread_id = ?2 WHERE thread_id = ?1", params![local.0, to.0])?;
        tx.execute(
            "INSERT OR IGNORE INTO participants (thread_id, remote_id, name, handle, is_me, person_id)
             SELECT ?2, remote_id, name, handle, is_me, person_id FROM participants WHERE thread_id = ?1",
            params![local.0, to.0],
        )?;
        tx.execute(
            "INSERT OR IGNORE INTO drafts (thread_id, body, ai, spans)
             SELECT ?2, body, ai, spans FROM drafts WHERE thread_id = ?1",
            params![local.0, to.0],
        )?;
        tx.execute("DELETE FROM threads WHERE id = ?1", params![local.0])?;
        refresh_preview(&tx, &to.0)?;
        tx.commit()?;
        Ok(Some(to))
    }

    /// The send failed. With `retry`, it goes back in the queue; otherwise the message shows
    /// red with `reason` and waits for a retry tap ([`Store::retry_send`]).
    pub fn mark_send_failed(
        &mut self,
        local_id: &str,
        reason: &str,
        retry: bool,
    ) -> Result<Option<ThreadId>> {
        let state = if retry { "queued" } else { "failed" };
        self.conn.execute(
            "UPDATE outbox SET state = ?2 WHERE local_id = ?1",
            params![local_id, state],
        )?;
        if !retry {
            self.conn.execute(
                "UPDATE messages SET status = 'failed', status_detail = ?2 WHERE local_id = ?1",
                params![local_id, reason],
            )?;
        }
        self.thread_of_local(local_id)
    }

    /// Puts a failed send back in the queue.
    pub fn retry_send(&mut self, local_id: &str) -> Result<Option<ThreadId>> {
        self.conn.execute(
            "UPDATE outbox SET state = 'queued' WHERE local_id = ?1",
            params![local_id],
        )?;
        self.conn.execute(
            "UPDATE messages SET status = 'pending', status_detail = NULL WHERE local_id = ?1",
            params![local_id],
        )?;
        self.thread_of_local(local_id)
    }

    /// After a crash, sends that were in flight go back in the queue.
    pub fn requeue_in_flight(&self) -> Result<usize> {
        Ok(self
            .conn
            .execute("UPDATE outbox SET state = 'queued' WHERE state = 'sending'", [])?)
    }

    fn thread_of_local(&self, local_id: &str) -> Result<Option<ThreadId>> {
        Ok(self
            .conn
            .query_row(
                "SELECT thread_id FROM messages WHERE local_id = ?1",
                params![local_id],
                |r| r.get(0).map(ThreadId),
            )
            .optional()?)
    }

    // ---- reading -------------------------------------------------------------------------

    pub fn inbox(&self, q: &InboxQuery) -> Result<Vec<ThreadSummary>> {
        let mut sql = String::from(
            "SELECT t.id, t.account_id, t.remote_id, t.channel, t.kind, t.title, t.subtitle,
                    t.unread, t.pinned, t.muted, t.last_activity, t.preview, t.preview_from_me,
                    t.archived, (SELECT d.body FROM drafts d WHERE d.thread_id = t.id),
                    EXISTS (SELECT 1 FROM messages m WHERE m.thread_id = t.id AND m.status = 'failed'),
                    COALESCE((SELECT m.sender_name FROM messages m WHERE m.thread_id = t.id AND m.from_me = 0 ORDER BY m.sent_at DESC LIMIT 1), '')
             FROM threads t WHERE 1 = 1",
        );
        let mut args: Vec<rusqlite::types::Value> = Vec::new();
        if q.unread_only {
            sql.push_str(" AND t.unread > 0");
        }
        if let Some(a) = q.archived {
            sql.push_str(if a { " AND t.archived = 1" } else { " AND t.archived = 0" });
        }
        if let Some(c) = q.channel {
            sql.push_str(" AND t.channel = ?");
            args.push(c.key().to_owned().into());
        }
        if let Some(a) = &q.account {
            sql.push_str(" AND t.account_id = ?");
            args.push(a.0.clone().into());
        }
        let text = q.text.trim();
        if !text.is_empty() {
            let like = format!("%{}%", text.replace('%', "\\%").replace('_', "\\_"));
            sql.push_str(
                " AND (t.title LIKE ? ESCAPE '\\' OR t.subtitle LIKE ? ESCAPE '\\'
                   OR EXISTS (SELECT 1 FROM participants p WHERE p.thread_id = t.id
                              AND (p.name LIKE ? ESCAPE '\\' OR p.handle LIKE ? ESCAPE '\\'))",
            );
            for _ in 0..4 {
                args.push(like.clone().into());
            }
            if let Some(fts) = fts_query(text) {
                sql.push_str(
                    " OR t.id IN (SELECT m.thread_id FROM messages_fts f
                                  JOIN messages m ON m.seq = f.rowid
                                  WHERE messages_fts MATCH ?)",
                );
                args.push(fts.into());
            }
            sql.push(')');
        }
        sql.push_str(" ORDER BY t.pinned DESC, t.last_activity DESC, t.id LIMIT ? OFFSET ?");
        args.push(i64::from(if q.limit == 0 { 200 } else { q.limit }).into());
        args.push(i64::from(q.offset).into());
        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt.query_map(rusqlite::params_from_iter(args), summary_from_row)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn thread(&self, id: &ThreadId) -> Result<Option<ThreadSummary>> {
        Ok(self
            .conn
            .query_row(
                "SELECT t.id, t.account_id, t.remote_id, t.channel, t.kind, t.title, t.subtitle,
                        t.unread, t.pinned, t.muted, t.last_activity, t.preview, t.preview_from_me,
                        t.archived, (SELECT d.body FROM drafts d WHERE d.thread_id = t.id),
                        EXISTS (SELECT 1 FROM messages m WHERE m.thread_id = t.id AND m.status = 'failed'),
                    COALESCE((SELECT m.sender_name FROM messages m WHERE m.thread_id = t.id AND m.from_me = 0 ORDER BY m.sent_at DESC LIMIT 1), '')
                 FROM threads t WHERE t.id = ?1",
                params![id.0],
                summary_from_row,
            )
            .optional()?)
    }

    pub fn participants(&self, thread: &ThreadId) -> Result<Vec<Participant>> {
        let mut stmt = self.conn.prepare(
            "SELECT remote_id, name, handle, is_me FROM participants WHERE thread_id = ?1
             ORDER BY is_me, name",
        )?;
        let rows = stmt.query_map(params![thread.0], |r| {
            Ok(Participant {
                remote_id: r.get(0)?,
                name: r.get(1)?,
                handle: r.get(2)?,
                is_me: r.get(3)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// The latest `limit` messages before `before` (unix seconds; `None` for the newest),
    /// returned oldest first.
    pub fn messages(
        &self,
        thread: &ThreadId,
        before: Option<u64>,
        limit: u32,
    ) -> Result<Vec<StoredMessage>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, thread_id, remote_id, local_id, sender_id, sender_name, from_me, sent_at,
                    body_text, parts, status, status_detail, edited_at, reply_to, reactions, ai
             FROM messages WHERE thread_id = ?1 AND sent_at < ?2
             ORDER BY sent_at DESC, seq DESC LIMIT ?3",
        )?;
        let before = before.map_or(i64::MAX, |b| b as i64);
        let mut rows = stmt
            .query_map(params![thread.0, before, limit], message_from_row)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        rows.reverse();
        Ok(rows)
    }

    /// A message by the outbox id it was sent with. Its own id changes once the network gives
    /// it one, so this is how to follow a send.
    pub fn message_by_local(&self, local_id: &str) -> Result<Option<StoredMessage>> {
        let id: Option<String> = self
            .conn
            .query_row("SELECT id FROM messages WHERE local_id = ?1 ORDER BY seq DESC LIMIT 1", params![local_id], |r| r.get(0))
            .optional()?;
        match id {
            Some(id) => self.message(&MessageId(id)),
            None => Ok(None),
        }
    }

    pub fn message(&self, id: &MessageId) -> Result<Option<StoredMessage>> {
        Ok(self
            .conn
            .query_row(
                "SELECT id, thread_id, remote_id, local_id, sender_id, sender_name, from_me,
                        sent_at, body_text, parts, status, status_detail, edited_at, reply_to,
                        reactions, ai
                 FROM messages WHERE id = ?1",
                params![id.0],
                message_from_row,
            )
            .optional()?)
    }

    /// The last `n` turns of a thread as plain text, oldest first, for AI providers.
    pub fn history(&self, thread: &ThreadId, n: u32) -> Result<Vec<HistoryTurn>> {
        Ok(self
            .messages(thread, None, n)?
            .into_iter()
            .filter(|m| !matches!(m.status, MessageStatus::Failed(_)))
            .map(|m| HistoryTurn {
                from_me: m.from_me,
                author: if m.from_me { "Me".into() } else { m.sender_name },
                text: m.text,
                sent_at: m.sent_at,
            })
            .collect())
    }

    /// Full-text search across every account, best matches first.
    pub fn search(&self, text: &str, limit: u32) -> Result<Vec<SearchHit>> {
        let Some(fts) = fts_query(text) else {
            return Ok(Vec::new());
        };
        let mut stmt = self.conn.prepare(
            "SELECT m.id, m.thread_id, t.title, t.channel, m.sender_name, m.from_me, m.sent_at,
                    snippet(messages_fts, 0, '[', ']', '…', 12)
             FROM messages_fts f
             JOIN messages m ON m.seq = f.rowid
             JOIN threads t ON t.id = m.thread_id
             WHERE messages_fts MATCH ?1
             ORDER BY bm25(messages_fts), m.sent_at DESC LIMIT ?2",
        )?;
        let rows = stmt.query_map(params![fts, limit], |r| {
            Ok(SearchHit {
                message: MessageId(r.get(0)?),
                thread: ThreadId(r.get(1)?),
                thread_title: r.get(2)?,
                channel: Channel::from_key(&r.get::<_, String>(3)?).unwrap_or(Channel::Other),
                sender_name: r.get(4)?,
                from_me: r.get(5)?,
                sent_at: r.get::<_, i64>(6)? as u64,
                snippet: r.get(7)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Returns messages with `seq > since_seq` in ascending `seq` order for incremental
    /// hydration into `shhh-index`.
    pub fn indexable_messages(
        &self,
        since_seq: u32,
        limit: u32,
    ) -> Result<Vec<(u32, MessageId, ThreadId, AccountId, Channel, String, bool, u64, String)>> {
        let mut stmt = self.conn.prepare(
            "SELECT m.seq, m.id, m.thread_id, m.account_id, t.channel, m.sender_name,
                    m.from_me, m.sent_at, m.body_text
             FROM messages m
             JOIN threads t ON t.id = m.thread_id
             WHERE m.seq > ?1 AND substr(m.body_text, 1, 1) != char(8291)
             ORDER BY m.seq ASC
             LIMIT ?2",
        )?;
        let rows = stmt.query_map(params![since_seq as i64, limit], |r| {
            Ok((
                r.get::<_, i64>(0)? as u32,
                MessageId(r.get(1)?),
                ThreadId(r.get(2)?),
                AccountId(r.get(3)?),
                Channel::from_key(&r.get::<_, String>(4)?).unwrap_or(Channel::Other),
                r.get(5)?,
                r.get(6)?,
                r.get::<_, i64>(7)? as u64,
                r.get(8)?,
            ))
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Marks a thread read here. Returns its remote id and the remote id of its newest message,
    /// for the connector's `mark_read`.
    pub fn mark_read(&self, thread: &ThreadId) -> Result<Option<(String, String)>> {
        let newest: Option<(String, i64)> = self
            .conn
            .query_row(
                "SELECT remote_id, sent_at FROM messages WHERE thread_id = ?1
                 AND remote_id NOT LIKE 'local:%' ORDER BY sent_at DESC, seq DESC LIMIT 1",
                params![thread.0],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        self.conn.execute(
            "UPDATE threads SET unread = 0, read_at = max(read_at, ?2) WHERE id = ?1",
            params![thread.0, newest.as_ref().map_or(0, |n| n.1)],
        )?;
        let remote: Option<String> = self
            .conn
            .query_row("SELECT remote_id FROM threads WHERE id = ?1", params![thread.0], |r| {
                r.get(0)
            })
            .optional()?;
        Ok(remote.zip(newest.map(|n| n.0)))
    }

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

    pub fn set_archived(&self, thread: &ThreadId, archived: bool) -> Result<()> {
        self.conn.execute(
            "UPDATE threads SET archived = ?2 WHERE id = ?1",
            params![thread.0, archived],
        )?;
        Ok(())
    }

    /// "Mark unread": the thread counts as one unread until it is opened again.
    pub fn mark_unread(&self, thread: &ThreadId) -> Result<()> {
        self.conn.execute(
            "UPDATE threads SET unread = max(unread, 1) WHERE id = ?1",
            params![thread.0],
        )?;
        Ok(())
    }

    /// Drops a failed send: the message and its outbox row (the Delete action on "Not sent").
    pub fn discard_send(&self, local_id: &str) -> Result<Option<ThreadId>> {
        let thread: Option<String> = self
            .conn
            .query_row(
                "SELECT thread_id FROM messages WHERE local_id = ?1 AND status = 'failed'",
                params![local_id],
                |r| r.get(0),
            )
            .optional()?;
        if thread.is_some() {
            self.conn.execute("DELETE FROM outbox WHERE local_id = ?1", params![local_id])?;
            self.conn.execute(
                "DELETE FROM messages WHERE local_id = ?1 AND status = 'failed'",
                params![local_id],
            )?;
        }
        Ok(thread.map(ThreadId))
    }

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

    /// Stitches participants across Gmail, Discord, Google Messages, and Fi into unified `people`
    /// rows using normalized email / E.164 phone / handle matching, recording reversible entries
    /// in `person_merges`. Returns the number of newly linked participant rows.
    pub fn stitch_people(&self) -> Result<usize> {
        let now = shhh_core::now_unix() as i64;
        let mut stmt = self.conn.prepare(
            "SELECT p.thread_id, p.remote_id, p.name, p.handle, t.channel, p.person_id
             FROM participants p
             JOIN threads t ON t.id = p.thread_id
             WHERE p.is_me = 0",
        )?;
        let rows: Vec<(String, String, String, Option<String>, String, Option<i64>)> = stmt
            .query_map([], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?))
            })?
            .collect::<rusqlite::Result<_>>()?;

        let mut key_to_person: std::collections::HashMap<String, i64> = std::collections::HashMap::new();
        for (_, remote_id, name, handle, _, person_id) in &rows {
            if let Some(pid) = person_id {
                if let Some(k) = canonical_identity_key(handle.as_deref(), remote_id, name) {
                    key_to_person.entry(k).or_insert(*pid);
                }
            }
        }

        let mut linked = 0usize;
        for (thread_id, remote_id, name, handle, channel, person_id) in rows {
            if person_id.is_some() {
                continue;
            }
            let Some(key) = canonical_identity_key(handle.as_deref(), &remote_id, &name) else {
                continue;
            };
            let pid = if let Some(&existing) = key_to_person.get(&key) {
                existing
            } else {
                let display = if name.trim().is_empty() { key.clone() } else { name.clone() };
                self.conn.execute("INSERT INTO people (name) VALUES (?1)", params![display])?;
                let id = self.conn.last_insert_rowid();
                key_to_person.insert(key.clone(), id);
                id
            };
            self.conn.execute(
                "UPDATE participants SET person_id = ?1 WHERE thread_id = ?2 AND remote_id = ?3",
                params![pid, thread_id, remote_id],
            )?;
            self.conn.execute(
                "INSERT INTO person_merges (person_id, channel, remote_id, handle, merged_at)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                params![pid, channel, remote_id, handle.unwrap_or(key), now],
            )?;
            linked += 1;
        }
        Ok(linked)
    }

    /// Upserts a bitemporal fact for a person: invalidates any prior active edge for `(person_id,
    /// fact_key)` with `invalid_at = valid_at`, then inserts the new current fact.
    pub fn upsert_person_fact(
        &self,
        person_id: i64,
        fact_key: &str,
        fact_value: &str,
        valid_at: u64,
        source_seq: Option<u32>,
    ) -> Result<i64> {
        let now = shhh_core::now_unix() as i64;
        self.conn.execute(
            "UPDATE person_facts SET invalid_at = ?3
             WHERE person_id = ?1 AND fact_key = ?2 AND invalid_at IS NULL",
            params![person_id, fact_key, valid_at as i64],
        )?;
        self.conn.execute(
            "INSERT INTO person_facts (person_id, fact_key, fact_value, valid_at, source_seq, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![person_id, fact_key, fact_value, valid_at as i64, source_seq.map(|s| s as i64), now],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    /// Returns currently valid (`invalid_at IS NULL`) bitemporal facts for a person.
    pub fn active_person_facts(&self, person_id: i64) -> Result<Vec<(String, String, u64)>> {
        let mut stmt = self.conn.prepare(
            "SELECT fact_key, fact_value, valid_at FROM person_facts
             WHERE person_id = ?1 AND invalid_at IS NULL
             ORDER BY valid_at DESC",
        )?;
        let rows = stmt.query_map(params![person_id], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get::<_, i64>(2)? as u64))
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Lists unified cross-channel people with their linked channels/handles and active facts.
    pub fn people_summary(
        &self,
    ) -> Result<Vec<(i64, String, Vec<(String, String)>, Vec<(String, String, u64)>)>> {
        let mut stmt = self.conn.prepare("SELECT id, name FROM people ORDER BY name ASC")?;
        let people: Vec<(i64, String)> = stmt
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?;
        let mut out = Vec::with_capacity(people.len());
        for (pid, name) in people {
            let mut hstmt = self.conn.prepare(
                "SELECT DISTINCT t.channel, COALESCE(p.handle, p.remote_id)
                 FROM participants p
                 JOIN threads t ON t.id = p.thread_id
                 WHERE p.person_id = ?1",
            )?;
            let handles: Vec<(String, String)> = hstmt
                .query_map(params![pid], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<rusqlite::Result<_>>()?;
            let facts = self.active_person_facts(pid)?;
            out.push((pid, name, handles, facts));
        }
        Ok(out)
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

    /// The store in the shape today's UI renders: threads with their latest messages.
    pub fn core_threads(&self, limit: u32, messages_per_thread: u32) -> Result<Vec<shhh_core::Thread>> {
        let summaries = self.inbox(&InboxQuery {
            limit,
            ..Default::default()
        })?;
        let mut out = Vec::with_capacity(summaries.len());
        for s in summaries {
            let messages = self
                .messages(&s.id, None, messages_per_thread)?
                .into_iter()
                .map(|m| shhh_core::Message {
                    id: m.id.0,
                    author: if m.from_me { "You".into() } else { m.sender_name },
                    from_me: m.from_me,
                    body: m.text,
                    sent_at: m.sent_at,
                })
                .collect();
            out.push(shhh_core::Thread {
                id: s.id,
                channel: s.channel,
                title: s.title,
                subtitle: s.subtitle,
                messages,
                unread: s.unread,
                pinned: s.pinned,
            });
        }
        Ok(out)
    }

    // ---- blobs ---------------------------------------------------------------------------

    /// Writes bytes once to `blobs/<sha256>` and returns the hash.
    pub fn put_blob(&self, bytes: &[u8]) -> Result<String> {
        let hash: String = Sha256::digest(bytes)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        if let Some(dir) = &self.blobs {
            std::fs::create_dir_all(dir)?;
            let path = dir.join(&hash);
            if !path.exists() {
                let tmp = dir.join(format!("{hash}.tmp"));
                std::fs::write(&tmp, bytes)?;
                std::fs::rename(tmp, path)?;
            }
        }
        Ok(hash)
    }

    /// A downloaded attachment, filed under its network id (`blobs/r-<sha256 of remote>`).
    pub fn put_remote_blob(&self, remote: &str, bytes: &[u8]) -> Result<Option<PathBuf>> {
        let Some(dir) = &self.blobs else { return Ok(None) };
        std::fs::create_dir_all(dir)?;
        let path = dir.join(remote_blob_name(remote));
        let tmp = path.with_extension("tmp");
        std::fs::write(&tmp, bytes)?;
        std::fs::rename(&tmp, &path)?;
        Ok(Some(path))
    }

    pub fn remote_blob(&self, remote: &str) -> Option<PathBuf> {
        let p = self.blobs.as_ref()?.join(remote_blob_name(remote));
        p.exists().then_some(p)
    }

    pub fn blob_path(&self, sha256: &str) -> Option<PathBuf> {
        let p = self.blobs.as_ref()?.join(sha256);
        p.exists().then_some(p)
    }
}

fn remote_blob_name(remote: &str) -> String {
    let h: String = Sha256::digest(remote.as_bytes()).iter().map(|b| format!("{b:02x}")).collect();
    format!("r-{h}")
}

fn summary_from_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<ThreadSummary> {
    Ok(ThreadSummary {
        id: ThreadId(r.get(0)?),
        account: AccountId(r.get(1)?),
        remote_id: r.get(2)?,
        channel: Channel::from_key(&r.get::<_, String>(3)?).unwrap_or(Channel::Other),
        kind: ThreadKind::from_key(&r.get::<_, String>(4)?),
        title: r.get(5)?,
        subtitle: r.get(6)?,
        unread: r.get(7)?,
        pinned: r.get(8)?,
        muted: r.get(9)?,
        last_activity: r.get::<_, i64>(10)? as u64,
        preview: r.get(11)?,
        preview_from_me: r.get(12)?,
        archived: r.get(13)?,
        draft: r.get(14)?,
        failed: r.get(15)?,
        sender: r.get(16)?,
    })
}

fn message_from_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<StoredMessage> {
    let parts: String = r.get(9)?;
    let reactions: String = r.get(14)?;
    Ok(StoredMessage {
        id: MessageId(r.get(0)?),
        thread: ThreadId(r.get(1)?),
        remote_id: r.get(2)?,
        local_id: r.get(3)?,
        sender: r.get(4)?,
        sender_name: r.get(5)?,
        from_me: r.get(6)?,
        sent_at: r.get::<_, i64>(7)? as u64,
        text: r.get(8)?,
        parts: serde_json::from_str(&parts).unwrap_or_default(),
        status: MessageStatus::from_parts(&r.get::<_, String>(10)?, r.get(11)?),
        edited_at: r.get::<_, Option<i64>>(12)?.map(|v| v as u64),
        reply_to: r.get(13)?,
        reactions: serde_json::from_str(&reactions).unwrap_or_default(),
        ai: r.get(15)?,
    })
}

/// Turns what someone typed into an FTS5 query: every word must appear, the last as a prefix
/// (so results come while typing). Quotes keep operators in the input from meaning anything.
fn fts_query(text: &str) -> Option<String> {
    let words: Vec<String> = text
        .split(|c: char| !c.is_alphanumeric() && c != '\'' && c != '@' && c != '.')
        .map(|w| w.trim_matches(|c: char| c == '\'' || c == '.'))
        .filter(|w| !w.is_empty())
        .map(|w| format!("\"{}\"", w.replace('"', "")))
        .collect();
    if words.is_empty() {
        return None;
    }
    let mut q = words.join(" ");
    q.push('*');
    Some(q)
}

fn account_channel(tx: &Transaction<'_>, account: &AccountId) -> rusqlite::Result<Channel> {
    let key: Option<String> = tx
        .query_row(
            "SELECT channel FROM accounts WHERE id = ?1",
            params![account.0],
            |r| r.get(0),
        )
        .optional()?;
    Ok(key
        .and_then(|k| Channel::from_key(&k))
        .or_else(|| account.channel())
        .unwrap_or(Channel::Other))
}

/// Makes sure the account row exists (events can arrive for an account the engine added but
/// whose row a test skipped).
fn ensure_account(tx: &Transaction<'_>, account: &AccountId) -> rusqlite::Result<()> {
    let channel = account.channel().unwrap_or(Channel::Other);
    tx.execute(
        "INSERT OR IGNORE INTO accounts (id, channel, label, handle, created_at)
         VALUES (?1, ?2, ?3, ?3, ?4)",
        params![account.0, channel.key(), account.who(), now_unix() as i64],
    )?;
    Ok(())
}

fn apply_one(tx: &Transaction<'_>, env: &Envelope, ch: &mut Changes) -> Result<()> {
    let account = &env.account;
    match &env.event {
        Event::Account { state } => {
            ensure_account(tx, account)?;
            tx.execute(
                "UPDATE accounts SET state = ?2, state_detail = ?3 WHERE id = ?1",
                params![account.0, state.key(), state.detail()],
            )?;
            ch.accounts.insert(account.clone());
        }
        Event::Profile { label, handle } => {
            ensure_account(tx, account)?;
            tx.execute(
                "UPDATE accounts SET label = coalesce(?2, label), handle = coalesce(?3, handle)
                 WHERE id = ?1",
                params![account.0, label, handle],
            )?;
            ch.accounts.insert(account.clone());
        }
        Event::Cursor { cursor } => {
            ensure_account(tx, account)?;
            tx.execute(
                "UPDATE accounts SET cursor = ?2 WHERE id = ?1",
                params![account.0, cursor],
            )?;
        }
        Event::Secret { secret } => ch.secrets.push((account.clone(), secret.clone())),
        Event::Thread(t) => {
            ensure_account(tx, account)?;
            upsert_thread(tx, account, t)?;
            ch.threads.insert(ThreadId::scoped(account, &t.remote_id));
        }
        Event::ThreadGone { thread } => {
            let id = ThreadId::scoped(account, thread);
            tx.execute("DELETE FROM threads WHERE id = ?1", params![id.0])?;
            ch.gone.insert(id);
        }
        Event::Message(m) => {
            ensure_account(tx, account)?;
            let thread = ThreadId::scoped(account, &m.thread);
            if let Some(fresh) = upsert_message(tx, account, &thread, m)? {
                ch.fresh.push(fresh);
            }
            ch.threads.insert(thread);
        }
        Event::MessageGone { thread, message } => {
            let id = MessageId::scoped(account, message);
            tx.execute("DELETE FROM messages WHERE id = ?1", params![id.0])?;
            let thread = ThreadId::scoped(account, thread);
            refresh_preview(tx, &thread.0)?;
            ch.threads.insert(thread);
        }
        Event::Read {
            thread,
            up_to,
            by_me,
        } => {
            let tid = ThreadId::scoped(account, thread);
            if *by_me {
                let at: Option<i64> = match up_to {
                    Some(r) => tx
                        .query_row(
                            "SELECT sent_at FROM messages WHERE account_id = ?1 AND remote_id = ?2",
                            params![account.0, r],
                            |r| r.get(0),
                        )
                        .optional()?,
                    None => None,
                };
                let at = at.unwrap_or(i64::MAX);
                tx.execute(
                    "UPDATE threads SET read_at = max(read_at, min(?2, last_activity)),
                         unread = (SELECT count(*) FROM messages m WHERE m.thread_id = ?1
                                   AND m.from_me = 0 AND m.sent_at > ?2
                                   AND substr(m.body_text, 1, 1) != char(8291))
                     WHERE id = ?1",
                    params![tid.0, at],
                )?;
            } else if let Some(r) = up_to {
                // They read ours: everything of mine up to that point shows as read.
                let at: Option<i64> = tx
                    .query_row(
                        "SELECT sent_at FROM messages WHERE account_id = ?1 AND remote_id = ?2",
                        params![account.0, r],
                        |r| r.get(0),
                    )
                    .optional()?;
                if let Some(at) = at {
                    tx.execute(
                        "UPDATE messages SET status = 'read' WHERE thread_id = ?1 AND from_me = 1
                         AND sent_at <= ?2 AND status IN ('sent', 'delivered')",
                        params![tid.0, at],
                    )?;
                }
            }
            ch.threads.insert(tid);
        }
        Event::Typing { thread, who } => {
            ch.typing.push((ThreadId::scoped(account, thread), who.clone()));
        }
    }
    Ok(())
}

fn upsert_thread(tx: &Transaction<'_>, account: &AccountId, t: &ThreadUpsert) -> rusqlite::Result<()> {
    let id = ThreadId::scoped(account, &t.remote_id);
    let channel = t.channel_hint.map_or_else(|| account_channel(tx, account), Ok)?;
    tx.execute(
        "INSERT INTO threads (id, account_id, remote_id, channel, kind, title, subtitle, unread,
                              pinned, muted, last_activity)
         VALUES (?1, ?2, ?3, ?4, ?5, coalesce(?6, ''), coalesce(?7, ''), coalesce(?8, 0),
                 coalesce(?9, 0), coalesce(?10, 0), coalesce(?11, 0))
         ON CONFLICT (id) DO UPDATE SET
             channel = ?4,
             kind = ?5,
             title = coalesce(?6, title),
             subtitle = coalesce(?7, subtitle),
             unread = coalesce(?8, unread),
             pinned = coalesce(?9, pinned),
             muted = coalesce(?10, muted),
             last_activity = max(last_activity, coalesce(?11, 0))",
        params![
            id.0,
            account.0,
            t.remote_id,
            channel.key(),
            t.kind.key(),
            t.title,
            t.subtitle,
            t.unread,
            t.pinned,
            t.muted,
            t.last_activity.map(|v| v as i64),
        ],
    )?;
    if !t.participants.is_empty() {
        tx.execute("DELETE FROM participants WHERE thread_id = ?1", params![id.0])?;
        for p in &t.participants {
            tx.execute(
                "INSERT OR REPLACE INTO participants (thread_id, remote_id, name, handle, is_me)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                params![id.0, p.remote_id, p.name, p.handle, p.is_me],
            )?;
        }
    }
    Ok(())
}

/// Inserts or updates a message. Returns its id when it is new and unread.
fn upsert_message(
    tx: &Transaction<'_>,
    account: &AccountId,
    thread: &ThreadId,
    m: &MessageUpsert,
) -> rusqlite::Result<Option<MessageId>> {
    // A message can arrive before its thread (Discord DMs, an email in a new thread).
    let thread_exists = tx
        .query_row("SELECT 1 FROM threads WHERE id = ?1", params![thread.0], |_| Ok(()))
        .optional()?
        .is_some();
    if !thread_exists {
        let channel = account_channel(tx, account)?;
        let kind = match channel {
            Channel::Email => ThreadKind::EmailThread,
            Channel::Ai => ThreadKind::AiChat,
            _ => ThreadKind::Direct,
        };
        tx.execute(
            "INSERT INTO threads (id, account_id, remote_id, channel, kind, title)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                thread.0,
                account.0,
                m.thread,
                channel.key(),
                kind.key(),
                if m.from_me { String::new() } else { m.sender_name.clone() }
            ],
        )?;
    }

    // Senders we haven't seen in this thread join its participants.
    if let (false, Some(sender)) = (m.from_me, &m.sender) {
        tx.execute(
            "INSERT OR IGNORE INTO participants (thread_id, remote_id, name) VALUES (?1, ?2, ?3)",
            params![thread.0, sender, m.sender_name],
        )?;
    }

    let text = plain_text(&m.parts);
    let parts = serde_json::to_string(&m.parts).unwrap_or_else(|_| "[]".into());
    let id = MessageId::scoped(account, &m.remote_id);

    // Our own send echoed back: adopt the pending row instead of adding a second one. Some
    // networks drop our tmp id on the echo; then the same text from us in the same thread
    // within five minutes is the match.
    let echo_of: Option<String> = match (&m.local_id, m.from_me) {
        (Some(l), _) => Some(l.clone()),
        (None, true) => tx
            .query_row(
                "SELECT local_id FROM messages WHERE thread_id = ?1 AND from_me = 1
                     AND remote_id LIKE 'local:%' AND local_id IS NOT NULL AND body_text = ?2
                     AND abs(sent_at - ?3) <= 300 AND id != ?4
                 ORDER BY seq LIMIT 1",
                params![thread.0, text, m.sent_at as i64, id.0],
                |r| r.get(0),
            )
            .optional()?,
        _ => None,
    };
    if let Some(local) = &echo_of {
        let pending: Option<String> = tx
            .query_row(
                "SELECT id FROM messages WHERE local_id = ?1 AND account_id = ?2",
                params![local, account.0],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(pid) = pending {
            if pid != id.0 {
                tx.execute(
                    "DELETE FROM messages WHERE id = ?1 AND local_id IS NULL",
                    params![id.0],
                )?;
                // The echo also says which thread it went to: a first email or text sent
                // from a thread started here lands in the network's new thread.
                tx.execute(
                    "UPDATE messages SET id = ?2, remote_id = ?3, sent_at = ?4, thread_id = ?5 WHERE id = ?1",
                    params![pid, id.0, m.remote_id, m.sent_at as i64, thread.0],
                )?;
            }
            tx.execute("DELETE FROM outbox WHERE local_id = ?1", params![local])?;
        }
    }

    let existed = tx
        .query_row("SELECT 1 FROM messages WHERE id = ?1", params![id.0], |_| Ok(()))
        .optional()?
        .is_some();
    let reactions = m
        .reactions
        .as_ref()
        .map(|r| serde_json::to_string(r).unwrap_or_else(|_| "[]".into()));
    if existed {
        tx.execute(
            "UPDATE messages SET
                 sender_id = coalesce(?2, sender_id),
                 sender_name = CASE WHEN ?3 = '' THEN sender_name ELSE ?3 END,
                 body_text = ?4, parts = ?5,
                 status = CASE WHEN status = 'read' AND ?6 IN ('sent', 'delivered') THEN status
                               ELSE ?6 END,
                 status_detail = ?7,
                 edited_at = coalesce(?8, edited_at),
                 reply_to = coalesce(?9, reply_to),
                 reactions = coalesce(?10, reactions),
                 ai = max(ai, ?11)
             WHERE id = ?1",
            params![
                id.0,
                m.sender,
                m.sender_name,
                text,
                parts,
                m.status.key(),
                status_detail(&m.status),
                m.edited_at.map(|v| v as i64),
                m.reply_to,
                reactions,
                m.ai,
            ],
        )?;
        refresh_preview(tx, &thread.0)?;
        return Ok(None);
    }

    tx.execute(
        "INSERT INTO messages (id, account_id, thread_id, remote_id, local_id, sender_id,
             sender_name, from_me, sent_at, body_text, parts, status, status_detail, edited_at,
             reply_to, reactions, ai)
         VALUES (?1, ?2, ?3, ?4, NULL, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14,
                 coalesce(?15, '[]'), ?16)",
        params![
            id.0,
            account.0,
            thread.0,
            m.remote_id,
            m.sender,
            m.sender_name,
            m.from_me,
            m.sent_at as i64,
            text,
            parts,
            m.status.key(),
            status_detail(&m.status),
            m.edited_at.map(|v| v as i64),
            m.reply_to,
            reactions,
            m.ai,
        ],
    )?;
    // A coding agent's tool call moves the thread but isn't news: no unread, no preview.
    if shhh_core::model::is_tool_call(&text) {
        tx.execute(
            "UPDATE threads SET last_activity = max(last_activity, ?2) WHERE id = ?1",
            params![thread.0, m.sent_at as i64],
        )?;
        return Ok(None);
    }
    bump_thread(tx, &thread.0, m.sent_at, &text, m.from_me)?;

    if m.from_me && !m.historical {
        tx.execute(
            "UPDATE threads SET unread = 0, read_at = max(read_at, ?2) WHERE id = ?1",
            params![thread.0, m.sent_at as i64],
        )?;
        return Ok(None);
    }
    if !m.from_me && !m.historical {
        let n = tx.execute(
            "UPDATE threads SET unread = unread + 1 WHERE id = ?1 AND read_at <= ?2",
            params![thread.0, m.sent_at as i64],
        )?;
        if n > 0 {
            tx.execute(
                "UPDATE threads SET archived = 0 WHERE id = ?1 AND muted = 0",
                params![thread.0],
            )?;
            return Ok(Some(id));
        }
    }
    Ok(None)
}

fn status_detail(s: &MessageStatus) -> Option<&str> {
    match s {
        MessageStatus::Failed(d) => Some(d),
        _ => None,
    }
}

fn bump_thread(
    tx: &Transaction<'_>,
    thread: &str,
    at: u64,
    text: &str,
    from_me: bool,
) -> rusqlite::Result<()> {
    let preview: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let preview: String = preview.chars().take(200).collect();
    tx.execute(
        "UPDATE threads SET last_activity = ?2, preview = ?3, preview_from_me = ?4
         WHERE id = ?1 AND last_activity <= ?2",
        params![thread, at as i64, preview, from_me],
    )?;
    Ok(())
}

fn refresh_preview(tx: &Transaction<'_>, thread: &str) -> rusqlite::Result<()> {
    let newest: Option<(String, bool, i64)> = tx
        .query_row(
            "SELECT body_text, from_me, sent_at FROM messages WHERE thread_id = ?1
               AND substr(body_text, 1, 1) != char(8291)
             ORDER BY sent_at DESC, seq DESC LIMIT 1",
            params![thread],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;
    if let Some((text, from_me, at)) = newest {
        let preview: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
        let preview: String = preview.chars().take(200).collect();
        tx.execute(
            "UPDATE threads SET preview = ?2, preview_from_me = ?3,
                 last_activity = max(last_activity, ?4) WHERE id = ?1",
            params![thread, preview, from_me, at],
        )?;
    }
    Ok(())
}

/// Normalizes an email address, E.164-like phone number, or handle into a deterministic
/// cross-channel identity key for `stitch_people`.
fn canonical_identity_key(handle: Option<&str>, remote_id: &str, name: &str) -> Option<String> {
    let raw = handle
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| remote_id.trim());
    if raw.contains('@') {
        return Some(format!("email:{}", raw.to_lowercase()));
    }
    let digits: String = raw.chars().filter(|c| c.is_ascii_digit()).collect();
    if digits.len() >= 10 && digits.len() <= 15 {
        let tail = if digits.len() == 11 && digits.starts_with('1') {
            &digits[1..]
        } else {
            &digits
        };
        return Some(format!("phone:+1{tail}"));
    }
    let norm_name = name.trim().to_lowercase();
    if !norm_name.is_empty() {
        return Some(format!("name:{norm_name}"));
    }
    if !raw.is_empty() {
        return Some(format!("id:{}", raw.to_lowercase()));
    }
    None
}

#[cfg(test)]
mod tests;
