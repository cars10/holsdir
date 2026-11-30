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
    updated_at    INTEGER NOT NULL,
    -- The setup wizard step the admin last opened; NULL once finished or skipped.
    onboarding    TEXT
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
    id              TEXT    PRIMARY KEY,
    name            TEXT    NOT NULL,
    dir_name        TEXT    NOT NULL UNIQUE,
    priority        INTEGER NOT NULL DEFAULT 0,
    password        TEXT,
    -- Staged packages wait in the link grabber until confirmed.
    staged          INTEGER NOT NULL DEFAULT 0,
    -- Per-package overrides of the global settings; NULL = follow the setting.
    extract         INTEGER,
    organize        INTEGER,
    -- NULL (not organized) | pending | running | done | partial | failed
    organize_status TEXT,
    organize_note   TEXT,
    -- What happened to the package, kept for the UI: where it was downloaded and extracted to.
    download_path   TEXT,
    -- The separate extraction folder holsdir claimed for the package. Recorded so it stays found
    -- when the package folder gets another name on finishing.
    extract_path    TEXT,
    -- The package folder was deleted after organizing.
    folder_removed  INTEGER NOT NULL DEFAULT 0,
    created_at      INTEGER NOT NULL,
    finished_at     INTEGER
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
    -- What a hoster plugin keeps for an account between restarts (e.g. an API token), encrypted
    -- like the secret. Cleared when the credentials change.
    plugin_state_enc  BLOB,
    created_at        INTEGER NOT NULL
);

-- Archive sets found in packages (also nested ones found after extracting).
CREATE TABLE archive_sets (
    id              TEXT    PRIMARY KEY,
    package_id      TEXT    NOT NULL REFERENCES packages (id) ON DELETE CASCADE,
    -- Path of the first part, relative to the package directory.
    first_part      TEXT    NOT NULL,
    -- JSON array of all part paths (relative).
    parts           TEXT    NOT NULL,
    -- 0 = downloaded archive, 1+ = found inside an extracted archive.
    depth           INTEGER NOT NULL DEFAULT 0,
    -- pending | extracting | done | failed | needs_password
    status          TEXT    NOT NULL DEFAULT 'pending',
    error           TEXT,
    extracted_to    TEXT,
    extracted_bytes INTEGER,
    extracted_files INTEGER,
    created_at      INTEGER NOT NULL,
    finished_at     INTEGER,
    UNIQUE (package_id, first_part)
);

-- Global archive password list; successful ones move up.
CREATE TABLE passwords (
    value           TEXT    PRIMARY KEY,
    hits            INTEGER NOT NULL DEFAULT 0,
    last_success_at INTEGER,
    created_at      INTEGER NOT NULL
);

-- Per-package log (engine events and hook output).
CREATE TABLE package_log (
    package_id TEXT    REFERENCES packages (id) ON DELETE CASCADE,
    ts         INTEGER NOT NULL,
    level      TEXT    NOT NULL,
    message    TEXT    NOT NULL
);
CREATE INDEX package_log_package ON package_log (package_id, ts);

-- Files moved by organizing.
CREATE TABLE package_moves (
    package_id TEXT    NOT NULL REFERENCES packages (id) ON DELETE CASCADE,
    source     TEXT    NOT NULL,
    target     TEXT    NOT NULL,
    size       INTEGER,
    unsorted   INTEGER NOT NULL DEFAULT 0,
    created_at INTEGER NOT NULL
);
CREATE INDEX package_moves_package ON package_moves (package_id);
