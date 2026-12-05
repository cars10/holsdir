-- The log outlives its package ("what happened to X?" matters most once X is gone), so it keeps
-- the package's name and has no foreign key.
CREATE TABLE log (
    id           INTEGER PRIMARY KEY,
    ts           INTEGER NOT NULL,
    level        TEXT    NOT NULL,
    package_id   TEXT,
    package_name TEXT,
    message      TEXT    NOT NULL
);
INSERT INTO log (ts, level, package_id, package_name, message)
SELECT l.ts, l.level, l.package_id, p.name, l.message
FROM package_log l LEFT JOIN packages p ON p.id = l.package_id
ORDER BY l.rowid;
DROP TABLE package_log;
CREATE INDEX log_package ON log (package_id, id);
