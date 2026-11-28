-- Archive sets found in packages (also nested ones found after extracting).
CREATE TABLE archive_sets (
    id            TEXT    PRIMARY KEY,
    package_id    TEXT    NOT NULL REFERENCES packages (id) ON DELETE CASCADE,
    -- Path of the first part, relative to the package directory.
    first_part    TEXT    NOT NULL,
    -- JSON array of all part paths (relative).
    parts         TEXT    NOT NULL,
    -- 0 = downloaded archive, 1+ = found inside an extracted archive.
    depth         INTEGER NOT NULL DEFAULT 0,
    -- pending | extracting | done | failed | needs_password
    status        TEXT    NOT NULL DEFAULT 'pending',
    error         TEXT,
    password_used TEXT,
    created_at    INTEGER NOT NULL,
    finished_at   INTEGER,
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
