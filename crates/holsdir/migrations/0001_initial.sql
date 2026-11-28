-- Timestamps are unix seconds. Entity ids are UUIDv7 strings (time-ordered); insertion
-- order comes from SQLite's implicit rowid.

CREATE TABLE settings (
    key        TEXT PRIMARY KEY,
    value_json TEXT NOT NULL
);

-- Single admin user; the row exists once setup is done.
CREATE TABLE admin (
    id            INTEGER PRIMARY KEY CHECK (id = 1),
    password_hash TEXT    NOT NULL,
    updated_at    INTEGER NOT NULL
);

-- Web UI sessions. Only a SHA-256 of the cookie value is stored.
CREATE TABLE sessions (
    token_hash TEXT PRIMARY KEY,
    created_at INTEGER NOT NULL,
    expires_at INTEGER NOT NULL
);

-- API bearer tokens. Only a SHA-256 of the token is stored.
CREATE TABLE api_tokens (
    id           TEXT    PRIMARY KEY,
    name         TEXT    NOT NULL,
    token_hash   TEXT    NOT NULL UNIQUE,
    created_at   INTEGER NOT NULL,
    last_used_at INTEGER
);

CREATE TABLE packages (
    id          TEXT    PRIMARY KEY,
    name        TEXT    NOT NULL,
    dir_name    TEXT    NOT NULL UNIQUE,
    priority    INTEGER NOT NULL DEFAULT 0,
    password    TEXT,
    -- Staged packages wait in the link grabber until confirmed.
    staged      INTEGER NOT NULL DEFAULT 0,
    created_at  INTEGER NOT NULL,
    finished_at INTEGER
);

CREATE TABLE files (
    id         TEXT    PRIMARY KEY,
    package_id TEXT    NOT NULL REFERENCES packages (id) ON DELETE CASCADE,
    url        TEXT    NOT NULL,
    hoster     TEXT    NOT NULL,
    name       TEXT    NOT NULL,
    size       INTEGER,
    bytes_done INTEGER NOT NULL DEFAULT 0,
    status     TEXT    NOT NULL DEFAULT 'queued',
    resumable  INTEGER NOT NULL DEFAULT 1,
    retries    INTEGER NOT NULL DEFAULT 0,
    retry_at   INTEGER,
    error      TEXT,
    -- Link check result: NULL = unknown, 1 = online, 0 = offline.
    online     INTEGER,
    -- How the last attempt was routed: an account's service id or "free".
    route      TEXT,
    created_at INTEGER NOT NULL
);
CREATE INDEX files_package ON files (package_id);
CREATE INDEX files_status ON files (status);

-- Byte ranges of a partially downloaded file: [start, end), written up to pos.
CREATE TABLE chunks (
    file_id TEXT    NOT NULL REFERENCES files (id) ON DELETE CASCADE,
    start   INTEGER NOT NULL,
    pos     INTEGER NOT NULL,
    "end"   INTEGER NOT NULL,
    PRIMARY KEY (file_id, start)
);

CREATE TABLE accounts (
    id                TEXT    PRIMARY KEY,
    service           TEXT    NOT NULL,
    login             TEXT    NOT NULL DEFAULT '',
    -- XChaCha20-Poly1305: nonce || ciphertext. The key lives outside the database.
    secret_enc        BLOB    NOT NULL,
    enabled           INTEGER NOT NULL DEFAULT 1,
    priority          INTEGER NOT NULL DEFAULT 0,
    -- unchecked | ok | invalid | expired | unavailable
    status            TEXT    NOT NULL DEFAULT 'unchecked',
    status_message    TEXT,
    premium           INTEGER NOT NULL DEFAULT 0,
    expires_at        INTEGER,
    traffic_left      INTEGER,
    checked_at        INTEGER,
    unavailable_until INTEGER,
    created_at        INTEGER NOT NULL
);
