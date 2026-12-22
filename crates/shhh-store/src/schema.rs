//! Numbered migrations. Append a new entry to change the schema; never edit a shipped one.

pub(crate) const MIGRATIONS: &[&str] = &[
    // 1: the first schema.
    r#"
CREATE TABLE accounts (
    id            TEXT PRIMARY KEY,
    channel       TEXT NOT NULL,
    label         TEXT NOT NULL,
    handle        TEXT NOT NULL,
    state         TEXT NOT NULL DEFAULT 'offline',
    state_detail  TEXT,
    created_at    INTEGER NOT NULL,
    cursor        TEXT
);

CREATE TABLE threads (
    id             TEXT PRIMARY KEY,
    account_id     TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    remote_id      TEXT NOT NULL,
    channel        TEXT NOT NULL,
    kind           TEXT NOT NULL DEFAULT 'direct',
    title          TEXT NOT NULL DEFAULT '',
    subtitle       TEXT NOT NULL DEFAULT '',
    unread         INTEGER NOT NULL DEFAULT 0,
    pinned         INTEGER NOT NULL DEFAULT 0,
    muted          INTEGER NOT NULL DEFAULT 0,
    last_activity  INTEGER NOT NULL DEFAULT 0,
    preview        TEXT NOT NULL DEFAULT '',
    preview_from_me INTEGER NOT NULL DEFAULT 0,
    read_at        INTEGER NOT NULL DEFAULT 0,
    UNIQUE (account_id, remote_id)
);
CREATE INDEX threads_activity ON threads (pinned DESC, last_activity DESC);

CREATE TABLE participants (
    thread_id  TEXT NOT NULL REFERENCES threads(id) ON DELETE CASCADE,
    remote_id  TEXT NOT NULL,
    name       TEXT NOT NULL,
    handle     TEXT,
    is_me      INTEGER NOT NULL DEFAULT 0,
    person_id  INTEGER REFERENCES people(id),
    PRIMARY KEY (thread_id, remote_id)
);

-- A human across channels. Filled later by merging participants on phone number or address.
CREATE TABLE people (
    id    INTEGER PRIMARY KEY,
    name  TEXT NOT NULL
);

CREATE TABLE messages (
    seq          INTEGER PRIMARY KEY,
    id           TEXT NOT NULL UNIQUE,
    account_id   TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    thread_id    TEXT NOT NULL REFERENCES threads(id) ON DELETE CASCADE,
    remote_id    TEXT NOT NULL,
    local_id     TEXT,
    sender_id    TEXT,
    sender_name  TEXT NOT NULL DEFAULT '',
    from_me      INTEGER NOT NULL DEFAULT 0,
    sent_at      INTEGER NOT NULL,
    body_text    TEXT NOT NULL DEFAULT '',
    parts        TEXT NOT NULL DEFAULT '[]',
    status       TEXT NOT NULL DEFAULT 'sent',
    status_detail TEXT,
    edited_at    INTEGER,
    reply_to     TEXT,
    reactions    TEXT NOT NULL DEFAULT '[]',
    ai           INTEGER NOT NULL DEFAULT 0,
    UNIQUE (account_id, remote_id)
);
CREATE INDEX messages_thread ON messages (thread_id, sent_at);
CREATE UNIQUE INDEX messages_local ON messages (local_id) WHERE local_id IS NOT NULL;

CREATE VIRTUAL TABLE messages_fts USING fts5 (
    body_text, sender_name,
    content = 'messages', content_rowid = 'seq',
    tokenize = 'unicode61 remove_diacritics 2'
);
CREATE TRIGGER messages_ai AFTER INSERT ON messages BEGIN
    INSERT INTO messages_fts (rowid, body_text, sender_name)
    VALUES (new.seq, new.body_text, new.sender_name);
END;
CREATE TRIGGER messages_ad AFTER DELETE ON messages BEGIN
    INSERT INTO messages_fts (messages_fts, rowid, body_text, sender_name)
    VALUES ('delete', old.seq, old.body_text, old.sender_name);
END;
CREATE TRIGGER messages_au AFTER UPDATE OF body_text, sender_name ON messages BEGIN
    INSERT INTO messages_fts (messages_fts, rowid, body_text, sender_name)
    VALUES ('delete', old.seq, old.body_text, old.sender_name);
    INSERT INTO messages_fts (rowid, body_text, sender_name)
    VALUES (new.seq, new.body_text, new.sender_name);
END;

CREATE TABLE outbox (
    local_id    TEXT PRIMARY KEY,
    account_id  TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    thread_id   TEXT NOT NULL REFERENCES threads(id) ON DELETE CASCADE,
    body        TEXT NOT NULL,
    reply_to    TEXT,
    created_at  INTEGER NOT NULL,
    attempts    INTEGER NOT NULL DEFAULT 0,
    -- 'queued' waits for the connector, 'sending' is in flight, 'failed' waits for a retry tap.
    state       TEXT NOT NULL DEFAULT 'queued'
);

CREATE TABLE drafts (
    thread_id  TEXT PRIMARY KEY REFERENCES threads(id) ON DELETE CASCADE,
    body       TEXT NOT NULL,
    ai         INTEGER NOT NULL DEFAULT 0
);
"#,
    // 2: archive (the list's "done"), kept per thread.
    r#"
ALTER TABLE threads ADD COLUMN archived INTEGER NOT NULL DEFAULT 0;
"#,
    // 3: bitemporal cross-channel identity graph, reversible contact merges, and amber draft spans.
    r#"
ALTER TABLE drafts ADD COLUMN spans TEXT;

CREATE TABLE person_merges (
    id          INTEGER PRIMARY KEY AUTOINCREMENT,
    person_id   INTEGER NOT NULL REFERENCES people(id) ON DELETE CASCADE,
    channel     TEXT NOT NULL,
    remote_id   TEXT NOT NULL,
    handle      TEXT NOT NULL,
    merged_at   INTEGER NOT NULL,
    reverted_at INTEGER
);
CREATE INDEX person_merges_person ON person_merges (person_id) WHERE reverted_at IS NULL;

CREATE TABLE person_facts (
    id          INTEGER PRIMARY KEY AUTOINCREMENT,
    person_id   INTEGER NOT NULL REFERENCES people(id) ON DELETE CASCADE,
    fact_key    TEXT NOT NULL,
    fact_value  TEXT NOT NULL,
    valid_at    INTEGER NOT NULL,
    invalid_at  INTEGER,
    source_seq  INTEGER,
    created_at  INTEGER NOT NULL
);
CREATE INDEX person_facts_active ON person_facts (person_id, fact_key) WHERE invalid_at IS NULL;
"#,
    // 4: file attachments on outgoing messages.
    r#"
ALTER TABLE outbox ADD COLUMN attachments TEXT NOT NULL DEFAULT '[]';
"#,
    // 5: places that aren't conversations yet (Discord servers and their channels), for @.
    r#"
CREATE TABLE places (
    account_id  TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    remote_id   TEXT NOT NULL,
    parent      TEXT,
    kind        TEXT NOT NULL,
    name        TEXT NOT NULL,
    position    INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (account_id, remote_id)
);
"#,
    // 6: the project a thread belongs to (a Claude Project's threads, wherever they run).
    r#"
ALTER TABLE threads ADD COLUMN project TEXT;
"#,
    // 7: Later. When a thread put off comes back, or when it did (`Triage::Later`, `Returned`).
    r#"
ALTER TABLE threads ADD COLUMN later INTEGER NOT NULL DEFAULT 0;
"#,
    // 8: replies got ready for the newest message, threads no AI may read, and sends held for undo.
    r#"
CREATE TABLE prepared (
    thread_id   TEXT PRIMARY KEY REFERENCES threads(id) ON DELETE CASCADE,
    message_id  TEXT NOT NULL,
    body        TEXT NOT NULL
);
ALTER TABLE threads ADD COLUMN private INTEGER NOT NULL DEFAULT 0;
ALTER TABLE outbox ADD COLUMN hold_until INTEGER NOT NULL DEFAULT 0;
"#,
];
