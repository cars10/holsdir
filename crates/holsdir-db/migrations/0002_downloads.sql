CREATE TABLE packages (
    id          INTEGER PRIMARY KEY,
    name        TEXT    NOT NULL,
    dir_name    TEXT    NOT NULL UNIQUE,
    priority    INTEGER NOT NULL DEFAULT 0,
    password    TEXT,
    created_at  INTEGER NOT NULL,
    finished_at INTEGER
);

CREATE TABLE files (
    id         INTEGER PRIMARY KEY,
    package_id INTEGER NOT NULL REFERENCES packages (id) ON DELETE CASCADE,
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
    created_at INTEGER NOT NULL
);
CREATE INDEX files_package ON files (package_id);
CREATE INDEX files_status ON files (status);

-- Byte ranges of a partially downloaded file: [start, end), written up to pos.
CREATE TABLE chunks (
    file_id INTEGER NOT NULL REFERENCES files (id) ON DELETE CASCADE,
    start   INTEGER NOT NULL,
    pos     INTEGER NOT NULL,
    "end"   INTEGER NOT NULL,
    PRIMARY KEY (file_id, start)
);
