-- What happened to a package, kept for the UI: where it was downloaded, extracted and moved to.
ALTER TABLE packages ADD COLUMN download_path TEXT;
-- The package folder was deleted after organizing.
ALTER TABLE packages ADD COLUMN folder_removed INTEGER NOT NULL DEFAULT 0;
ALTER TABLE archive_sets ADD COLUMN extracted_to TEXT;
ALTER TABLE archive_sets ADD COLUMN extracted_bytes INTEGER;
ALTER TABLE archive_sets ADD COLUMN extracted_files INTEGER;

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
