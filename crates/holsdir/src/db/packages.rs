//! Packages, files and persisted chunk maps.

use crate::model::{FileStatus, FileView, MoveView, OrganizeStatus, PackageView};
use sqlx::{AssertSqlSafe, SqlitePool};

use crate::db::now;
use crate::new_id;

const FILE_COLS: &str = "id, package_id, url, hoster, name, size, bytes_done, status, resumable, retries, \
                         retry_at, error, online, route";
const PACKAGE_COLS: &str = "id, name, dir_name, password, priority, created_at, finished_at, staged, extract, organize, \
                            organize_status, organize_note, download_path, extract_path, folder_removed";
const MOVE_COLS: &str = "package_id, source, target, size, unsorted, created_at";

pub struct NewFile {
    /// Chosen by the caller, so it can track the file before it's stored.
    pub id: String,
    pub url: String,
    pub hoster: String,
    pub name: String,
    pub size: Option<i64>,
    pub online: Option<bool>,
}

pub async fn dir_name_taken(db: &SqlitePool, dir_name: &str) -> sqlx::Result<bool> {
    let row: Option<i64> = sqlx::query_scalar("SELECT 1 FROM packages WHERE dir_name = ?")
        .bind(dir_name)
        .fetch_optional(db)
        .await?;
    Ok(row.is_some())
}

pub async fn create_package(
    db: &SqlitePool,
    name: &str,
    dir_name: &str,
    password: Option<&str>,
    staged: bool,
    files: &[NewFile],
) -> sqlx::Result<String> {
    let mut tx = db.begin().await?;
    let now = now();
    let id = new_id();
    sqlx::query(
        "INSERT INTO packages (id, name, dir_name, password, staged, created_at) VALUES (?, ?, ?, ?, ?, ?)",
    )
    .bind(&id)
    .bind(name)
    .bind(dir_name)
    .bind(password)
    .bind(staged)
    .bind(now)
    .execute(&mut *tx)
    .await?;
    for f in files {
        sqlx::query(
            "INSERT INTO files (id, package_id, url, hoster, name, size, online, status, created_at)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(&f.id)
        .bind(&id)
        .bind(&f.url)
        .bind(&f.hoster)
        .bind(&f.name)
        .bind(f.size)
        .bind(f.online)
        // Known-offline links never start.
        .bind(if f.online == Some(false) {
            FileStatus::Offline
        } else {
            FileStatus::Queued
        })
        .bind(now)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    Ok(id)
}

/// All packages with their files, oldest first.
pub async fn list_packages(db: &SqlitePool) -> sqlx::Result<Vec<PackageView>> {
    let mut packages: Vec<PackageView> = sqlx::query_as(AssertSqlSafe(format!(
        "SELECT {PACKAGE_COLS} FROM packages ORDER BY priority DESC, rowid"
    )))
    .fetch_all(db)
    .await?;
    let files: Vec<FileView> = sqlx::query_as(AssertSqlSafe(format!(
        "SELECT {FILE_COLS} FROM files ORDER BY rowid"
    )))
    .fetch_all(db)
    .await?;
    let index: std::collections::HashMap<String, usize> = packages
        .iter()
        .enumerate()
        .map(|(i, p)| (p.id.clone(), i))
        .collect();
    for f in files {
        if let Some(&i) = index.get(&f.package_id) {
            packages[i].files.push(f);
        }
    }
    for a in crate::db::archives::all(db).await? {
        if let Some(&i) = index.get(&a.package_id) {
            packages[i].archives.push(a);
        }
    }
    let moves: Vec<MoveView> = sqlx::query_as(AssertSqlSafe(format!(
        "SELECT {MOVE_COLS} FROM package_moves ORDER BY rowid"
    )))
    .fetch_all(db)
    .await?;
    for m in moves {
        if let Some(&i) = index.get(&m.package_id) {
            packages[i].moves.push(m);
        }
    }
    Ok(packages)
}

/// The package with its files.
pub async fn get_package(db: &SqlitePool, id: &str) -> sqlx::Result<Option<PackageView>> {
    let Some(mut p): Option<PackageView> = sqlx::query_as(AssertSqlSafe(format!(
        "SELECT {PACKAGE_COLS} FROM packages WHERE id = ?"
    )))
    .bind(id)
    .fetch_optional(db)
    .await?
    else {
        return Ok(None);
    };
    p.files = package_files(db, id).await?;
    p.archives = crate::db::archives::for_package(db, id).await?;
    p.moves = sqlx::query_as(AssertSqlSafe(format!(
        "SELECT {MOVE_COLS} FROM package_moves WHERE package_id = ? ORDER BY rowid"
    )))
    .bind(id)
    .fetch_all(db)
    .await?;
    Ok(Some(p))
}

pub async fn package_dir_name(db: &SqlitePool, id: &str) -> sqlx::Result<Option<String>> {
    sqlx::query_scalar("SELECT dir_name FROM packages WHERE id = ?")
        .bind(id)
        .fetch_optional(db)
        .await
}

pub async fn package_files(db: &SqlitePool, package_id: &str) -> sqlx::Result<Vec<FileView>> {
    sqlx::query_as(AssertSqlSafe(format!(
        "SELECT {FILE_COLS} FROM files WHERE package_id = ? ORDER BY rowid"
    )))
    .bind(package_id)
    .fetch_all(db)
    .await
}

pub async fn get_file(db: &SqlitePool, id: &str) -> sqlx::Result<Option<FileView>> {
    sqlx::query_as(AssertSqlSafe(format!(
        "SELECT {FILE_COLS} FROM files WHERE id = ?"
    )))
    .bind(id)
    .fetch_optional(db)
    .await
}

pub async fn delete_package(db: &SqlitePool, id: &str) -> sqlx::Result<bool> {
    let res = sqlx::query("DELETE FROM packages WHERE id = ?")
        .bind(id)
        .execute(db)
        .await?;
    Ok(res.rows_affected() > 0)
}

/// Puts a package back to its just-added state: every file queued from zero, no archives,
/// not finished. The caller deletes the files on disk. Returns false if the package is unknown.
/// Back to square one; files get `status` (queued, or paused to wait for a start).
pub async fn reset_package(db: &SqlitePool, id: &str, status: FileStatus) -> sqlx::Result<bool> {
    let mut tx = db.begin().await?;
    let res = sqlx::query(
        "UPDATE packages SET finished_at = NULL, organize_status = NULL, organize_note = NULL,
             download_path = NULL, extract_path = NULL, folder_removed = 0
         WHERE id = ?",
    )
    .bind(id)
    .execute(&mut *tx)
    .await?;
    if res.rows_affected() == 0 {
        return Ok(false);
    }
    sqlx::query("DELETE FROM chunks WHERE file_id IN (SELECT id FROM files WHERE package_id = ?)")
        .bind(id)
        .execute(&mut *tx)
        .await?;
    sqlx::query(
        "UPDATE files SET status = ?, bytes_done = 0, retries = 0, retry_at = NULL,
             error = NULL, route = NULL
         WHERE package_id = ?",
    )
    .bind(status)
    .bind(id)
    .execute(&mut *tx)
    .await?;
    sqlx::query("DELETE FROM package_moves WHERE package_id = ?")
        .bind(id)
        .execute(&mut *tx)
        .await?;
    sqlx::query("DELETE FROM archive_sets WHERE package_id = ?")
        .bind(id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(true)
}

/// Marks the package finished; false if it already is, or if something of it was queued again or
/// is being extracted by now.
pub async fn set_package_finished(
    db: &SqlitePool,
    id: &str,
    dir_name: &str,
    path: &str,
) -> sqlx::Result<bool> {
    let res = sqlx::query(
        "UPDATE packages SET finished_at = ?, dir_name = ?, download_path = ?
         WHERE id = ? AND finished_at IS NULL
           AND NOT EXISTS (SELECT 1 FROM files f WHERE f.package_id = packages.id
                           AND f.status NOT IN ('done', 'offline', 'failed'))
           AND NOT EXISTS (SELECT 1 FROM archive_sets a WHERE a.package_id = packages.id
                           AND a.status IN ('pending', 'extracting', 'organizing'))",
    )
    .bind(now())
    .bind(dir_name)
    .bind(path)
    .bind(id)
    .execute(db)
    .await?;
    Ok(res.rows_affected() > 0)
}

pub async fn package_password(db: &SqlitePool, id: &str) -> sqlx::Result<Option<String>> {
    Ok(
        sqlx::query_scalar::<_, Option<String>>("SELECT password FROM packages WHERE id = ?")
            .bind(id)
            .fetch_optional(db)
            .await?
            .flatten(),
    )
}

/// Moves a staged package into the queue, with `start` false paused. One step, so the scheduler
/// never sees files that should be paused queued. Returns false if it wasn't staged.
pub async fn confirm_package(db: &SqlitePool, id: &str, start: bool) -> sqlx::Result<bool> {
    let mut tx = db.begin().await?;
    let res = sqlx::query("UPDATE packages SET staged = 0 WHERE id = ? AND staged = 1")
        .bind(id)
        .execute(&mut *tx)
        .await?;
    if res.rows_affected() == 0 {
        return Ok(false);
    }
    if !start {
        sqlx::query(
            "UPDATE files SET status = 'paused' WHERE package_id = ? AND status = 'queued'",
        )
        .bind(id)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    Ok(true)
}

pub async fn rename_package(db: &SqlitePool, id: &str, name: &str) -> sqlx::Result<bool> {
    let res = sqlx::query("UPDATE packages SET name = ? WHERE id = ?")
        .bind(name)
        .bind(id)
        .execute(db)
        .await?;
    Ok(res.rows_affected() > 0)
}

pub async fn set_package_password(
    db: &SqlitePool,
    id: &str,
    password: Option<&str>,
) -> sqlx::Result<bool> {
    let res = sqlx::query("UPDATE packages SET password = ? WHERE id = ?")
        .bind(password)
        .bind(id)
        .execute(db)
        .await?;
    Ok(res.rows_affected() > 0)
}

/// Stores a link check (only fields that were found): offline links that wait stop waiting,
/// ones online again queue again. Name and size stay once the download started, since the
/// partial file on disk carries them. False if there was nothing to store it for: the link was
/// replaced or removed, or the package finished, since the check started.
pub async fn set_file_check(
    db: &SqlitePool,
    id: &str,
    url: &str,
    name: Option<&str>,
    size: Option<i64>,
    online: Option<bool>,
) -> sqlx::Result<bool> {
    let res = sqlx::query(
        "UPDATE files SET
            name = CASE WHEN bytes_done = 0 AND status IN ('queued', 'offline', 'paused') THEN COALESCE(?, name) ELSE name END,
            size = CASE WHEN bytes_done = 0 AND status IN ('queued', 'offline', 'paused') THEN COALESCE(?, size) ELSE size END,
            online = COALESCE(?, online),
            status = CASE WHEN ? = 0 AND status = 'queued' THEN 'offline'
                          WHEN ? = 1 AND status = 'offline' THEN 'queued'
                          ELSE status END,
            error = CASE WHEN ? = 1 AND status = 'offline' THEN NULL ELSE error END
         WHERE id = ? AND url = ?
           AND package_id IN (SELECT id FROM packages WHERE finished_at IS NULL)",
    )
    .bind(name)
    .bind(size)
    .bind(online)
    .bind(online)
    .bind(online)
    .bind(online)
    .bind(id)
    .bind(url)
    .execute(db)
    .await?;
    Ok(res.rows_affected() > 0)
}

pub async fn set_route(db: &SqlitePool, id: &str, route: &str) -> sqlx::Result<()> {
    sqlx::query("UPDATE files SET route = ? WHERE id = ?")
        .bind(route)
        .bind(id)
        .execute(db)
        .await?;
    Ok(())
}

/// The package of each file id that exists: (file id, package id).
pub async fn file_packages(db: &SqlitePool, ids: &[String]) -> sqlx::Result<Vec<(String, String)>> {
    let mut out = Vec::new();
    for id in ids {
        if let Some(pkg) = sqlx::query_scalar("SELECT package_id FROM files WHERE id = ?")
            .bind(id)
            .fetch_optional(db)
            .await?
        {
            out.push((id.clone(), pkg));
        }
    }
    Ok(out)
}

/// Moves files between staged packages, keeping their order behind the target's existing files.
/// All or nothing: false if one of the packages started meanwhile.
pub async fn move_files(db: &SqlitePool, ids: &[String], to: &str) -> sqlx::Result<bool> {
    let mut tx = db.begin().await?;
    for id in ids {
        let res = sqlx::query(
            "UPDATE files SET package_id = ?1
             WHERE id = ?2 AND package_id IN (SELECT id FROM packages WHERE staged = 1)
               AND EXISTS (SELECT 1 FROM packages WHERE id = ?1 AND staged = 1)",
        )
        .bind(to)
        .bind(id)
        .execute(&mut *tx)
        .await?;
        if res.rows_affected() == 0 {
            return Ok(false);
        }
    }
    tx.commit().await?;
    Ok(true)
}

/// Deletes files of staged packages. All or nothing: false if a package started meanwhile.
pub async fn delete_staged_files(db: &SqlitePool, ids: &[String]) -> sqlx::Result<bool> {
    let mut tx = db.begin().await?;
    for id in ids {
        let res = sqlx::query(
            "DELETE FROM files
             WHERE id = ? AND package_id IN (SELECT id FROM packages WHERE staged = 1)",
        )
        .bind(id)
        .execute(&mut *tx)
        .await?;
        if res.rows_affected() == 0 {
            return Ok(false);
        }
    }
    tx.commit().await?;
    Ok(true)
}

/// Deletes the package if it has no files; links may have been moved into it meanwhile.
pub async fn delete_empty_package(db: &SqlitePool, id: &str) -> sqlx::Result<bool> {
    let res = sqlx::query(
        "DELETE FROM packages
         WHERE id = ? AND NOT EXISTS (SELECT 1 FROM files WHERE package_id = packages.id)",
    )
    .bind(id)
    .execute(db)
    .await?;
    Ok(res.rows_affected() > 0)
}

pub async fn delete_files(db: &SqlitePool, ids: &[String]) -> sqlx::Result<()> {
    let mut tx = db.begin().await?;
    for id in ids {
        sqlx::query("DELETE FROM files WHERE id = ?")
            .bind(id)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await
}

/// Records the extraction folder claimed for the package (the first one sticks).
pub async fn set_extract_path(db: &SqlitePool, id: &str, path: &str) -> sqlx::Result<()> {
    sqlx::query("UPDATE packages SET extract_path = ? WHERE id = ? AND extract_path IS NULL")
        .bind(path)
        .bind(id)
        .execute(db)
        .await?;
    Ok(())
}

/// Only while staged: once started, files are in the folder. Returns whether it was set.
pub async fn set_dir_name(db: &SqlitePool, id: &str, dir_name: &str) -> sqlx::Result<bool> {
    let res = sqlx::query("UPDATE packages SET dir_name = ? WHERE id = ? AND staged = 1")
        .bind(dir_name)
        .bind(id)
        .execute(db)
        .await?;
    Ok(res.rows_affected() > 0)
}

pub async fn set_package_extract(
    db: &SqlitePool,
    id: &str,
    extract: Option<bool>,
) -> sqlx::Result<bool> {
    let res = sqlx::query("UPDATE packages SET extract = ? WHERE id = ?")
        .bind(extract)
        .bind(id)
        .execute(db)
        .await?;
    Ok(res.rows_affected() > 0)
}

pub async fn set_package_organize(
    db: &SqlitePool,
    id: &str,
    organize: Option<bool>,
) -> sqlx::Result<bool> {
    let res = sqlx::query("UPDATE packages SET organize = ? WHERE id = ?")
        .bind(organize)
        .bind(id)
        .execute(db)
        .await?;
    Ok(res.rows_affected() > 0)
}

/// Queues a finished package for organizing. `again` also requeues one organized before;
/// a pending or running one is never touched.
pub async fn queue_organize(db: &SqlitePool, id: &str, again: bool) -> sqlx::Result<bool> {
    let sql = if again {
        "UPDATE packages SET organize_status = 'pending', organize_note = NULL
         WHERE id = ? AND finished_at IS NOT NULL
           AND (organize_status IS NULL OR organize_status IN ('done', 'partial', 'failed'))"
    } else {
        "UPDATE packages SET organize_status = 'pending', organize_note = NULL
         WHERE id = ? AND finished_at IS NOT NULL AND organize_status IS NULL"
    };
    let res = sqlx::query(sql).bind(id).execute(db).await?;
    Ok(res.rows_affected() > 0)
}

/// Pending packages, oldest first.
pub async fn organize_pending(db: &SqlitePool) -> sqlx::Result<Vec<String>> {
    sqlx::query_scalar("SELECT id FROM packages WHERE organize_status = 'pending' ORDER BY rowid")
        .fetch_all(db)
        .await
}

/// Takes a pending package; false if it's no longer pending, or an archive of it is (being)
/// extracted: organizing deletes the folder. It stays pending then.
pub async fn claim_organize(db: &SqlitePool, id: &str) -> sqlx::Result<bool> {
    let res = sqlx::query(
        "UPDATE packages SET organize_status = 'running'
         WHERE id = ? AND organize_status = 'pending'
           AND NOT EXISTS (SELECT 1 FROM archive_sets a WHERE a.package_id = packages.id
                           AND a.status IN ('pending', 'extracting', 'organizing'))",
    )
    .bind(id)
    .execute(db)
    .await?;
    Ok(res.rows_affected() > 0)
}

/// Ends a run. A package that was reset meanwhile (redownload) isn't running anymore and is left
/// alone.
pub async fn set_organize_status(
    db: &SqlitePool,
    id: &str,
    status: OrganizeStatus,
    note: Option<&str>,
) -> sqlx::Result<()> {
    sqlx::query("UPDATE packages SET organize_status = ?, organize_note = ? WHERE id = ? AND organize_status = 'running'")
        .bind(status)
        .bind(note)
        .bind(id)
        .execute(db)
        .await?;
    Ok(())
}

pub async fn add_move(
    db: &SqlitePool,
    package_id: &str,
    source: &str,
    target: &str,
    size: Option<i64>,
    unsorted: bool,
) -> sqlx::Result<()> {
    sqlx::query(
        "INSERT INTO package_moves (package_id, source, target, size, unsorted, created_at)
         VALUES (?, ?, ?, ?, ?, ?)",
    )
    .bind(package_id)
    .bind(source)
    .bind(target)
    .bind(size)
    .bind(unsorted)
    .bind(now())
    .execute(db)
    .await?;
    Ok(())
}

pub async fn set_folder_removed(db: &SqlitePool, id: &str) -> sqlx::Result<()> {
    sqlx::query("UPDATE packages SET folder_removed = 1 WHERE id = ?")
        .bind(id)
        .execute(db)
        .await?;
    Ok(())
}

/// Forgets an organize run that moved nothing, so it runs again (e.g. after extracting).
pub async fn clear_empty_organize(db: &SqlitePool, id: &str) -> sqlx::Result<()> {
    sqlx::query(
        "UPDATE packages SET organize_status = NULL, organize_note = NULL
         WHERE id = ? AND organize_status IN ('done', 'failed')
           AND NOT EXISTS (SELECT 1 FROM package_moves WHERE package_id = packages.id)",
    )
    .bind(id)
    .execute(db)
    .await?;
    Ok(())
}

/// After a restart, interrupted runs start over.
pub async fn reset_organizing(db: &SqlitePool) -> sqlx::Result<()> {
    sqlx::query(
        "UPDATE packages SET organize_status = 'pending' WHERE organize_status = 'running'",
    )
    .execute(db)
    .await?;
    Ok(())
}

pub async fn set_package_priority(db: &SqlitePool, id: &str, priority: i64) -> sqlx::Result<bool> {
    let res = sqlx::query("UPDATE packages SET priority = ? WHERE id = ?")
        .bind(priority)
        .bind(id)
        .execute(db)
        .await?;
    Ok(res.rows_affected() > 0)
}

/// Files that may start now, in queue order: package priority, then add order.
pub async fn runnable_files(db: &SqlitePool) -> sqlx::Result<Vec<FileView>> {
    sqlx::query_as(
        "SELECT f.* FROM files f JOIN packages p ON p.id = f.package_id
         WHERE p.staged = 0 AND (f.status = 'queued' OR (f.status = 'waiting' AND f.retry_at <= ?))
         ORDER BY p.priority DESC, p.rowid, lower(f.name) LIKE '%.sfv' DESC, f.rowid",
    )
    .bind(now())
    .fetch_all(db)
    .await
}

/// Earliest time a waiting file becomes runnable.
pub async fn next_retry_at(db: &SqlitePool) -> sqlx::Result<Option<i64>> {
    sqlx::query_scalar("SELECT MIN(retry_at) FROM files WHERE status = 'waiting'")
        .fetch_one(db)
        .await
}

/// Files that gave up or wait for a retry, in confirmed packages that aren't finished.
pub async fn failed_or_waiting_files(db: &SqlitePool) -> sqlx::Result<Vec<FileView>> {
    sqlx::query_as(
        "SELECT f.* FROM files f JOIN packages p ON p.id = f.package_id
         WHERE p.staged = 0 AND p.finished_at IS NULL AND f.status IN ('failed', 'waiting')",
    )
    .fetch_all(db)
    .await
}

/// Queues a failed or waiting file again with a fresh retry budget. A file that changed since
/// it was read (paused, started) is left alone; returns whether it was queued.
pub async fn requeue_file(db: &SqlitePool, id: &str) -> sqlx::Result<bool> {
    let res = sqlx::query(
        "UPDATE files SET status = 'queued', retry_at = NULL, error = NULL, retries = 0
         WHERE id = ? AND status IN ('failed', 'waiting')
           AND package_id IN (SELECT id FROM packages WHERE finished_at IS NULL)",
    )
    .bind(id)
    .execute(db)
    .await?;
    Ok(res.rows_affected() > 0)
}

/// After a crash or restart nothing is running.
pub async fn reset_running(db: &SqlitePool) -> sqlx::Result<()> {
    sqlx::query("UPDATE files SET status = 'queued' WHERE status = 'downloading'")
        .execute(db)
        .await?;
    Ok(())
}

/// Marks a file downloading if it's still runnable; false if it changed meanwhile (link
/// check found it offline, paused, removed).
pub async fn claim_file(db: &SqlitePool, id: &str) -> sqlx::Result<bool> {
    let res = sqlx::query(
        "UPDATE files SET status = 'downloading', retry_at = NULL
         WHERE id = ? AND status IN ('queued', 'waiting')",
    )
    .bind(id)
    .execute(db)
    .await?;
    Ok(res.rows_affected() > 0)
}

pub async fn set_status(db: &SqlitePool, id: &str, status: FileStatus) -> sqlx::Result<()> {
    sqlx::query("UPDATE files SET status = ?, retry_at = NULL WHERE id = ?")
        .bind(status)
        .bind(id)
        .execute(db)
        .await?;
    Ok(())
}

/// Sets one file's status with a fresh retry budget.
pub async fn reset_file_status(db: &SqlitePool, id: &str, status: FileStatus) -> sqlx::Result<()> {
    sqlx::query(
        "UPDATE files SET status = ?, retry_at = NULL, error = NULL, retries = 0 WHERE id = ?",
    )
    .bind(status)
    .bind(id)
    .execute(db)
    .await?;
    Ok(())
}

/// Forgets a file's progress (its file on disk is gone); status stays.
pub async fn clear_progress(db: &SqlitePool, id: &str) -> sqlx::Result<()> {
    let mut tx = db.begin().await?;
    sqlx::query("DELETE FROM chunks WHERE file_id = ?")
        .bind(id)
        .execute(&mut *tx)
        .await?;
    sqlx::query("UPDATE files SET bytes_done = 0 WHERE id = ?")
        .bind(id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await
}

/// `reset_file` for a downloaded file, only if it is still done and no archive set needs it:
/// something may have changed while it was being checked. Returns whether it was reset.
pub async fn reset_done_file(db: &SqlitePool, id: &str) -> sqlx::Result<bool> {
    let mut tx = db.begin().await?;
    let res = sqlx::query(
        "UPDATE files SET status = 'queued', bytes_done = 0, retries = 0, retry_at = NULL,
             error = NULL, route = NULL
         WHERE id = ? AND status = 'done'
           AND NOT EXISTS (SELECT 1 FROM archive_sets a, json_each(a.parts) part
                           WHERE a.package_id = files.package_id AND part.value = files.name)",
    )
    .bind(id)
    .execute(&mut *tx)
    .await?;
    if res.rows_affected() == 0 {
        return Ok(false);
    }
    sqlx::query("DELETE FROM chunks WHERE file_id = ?")
        .bind(id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(true)
}

/// Puts one file back to zero bytes; the caller deletes it on disk.
pub async fn reset_file(db: &SqlitePool, id: &str, status: FileStatus) -> sqlx::Result<()> {
    let mut tx = db.begin().await?;
    sqlx::query("DELETE FROM chunks WHERE file_id = ?")
        .bind(id)
        .execute(&mut *tx)
        .await?;
    sqlx::query(
        "UPDATE files SET status = ?, bytes_done = 0, retries = 0, retry_at = NULL,
             error = NULL, route = NULL
         WHERE id = ?",
    )
    .bind(status)
    .bind(id)
    .execute(&mut *tx)
    .await?;
    tx.commit().await
}

/// Points a file at another URL and queues it from zero bytes. The name stays until the new
/// server gives one: it may belong to an archive set.
pub async fn replace_link(db: &SqlitePool, id: &str, hoster: &str, url: &str) -> sqlx::Result<()> {
    sqlx::query("UPDATE files SET url = ?, hoster = ?, size = NULL, online = NULL WHERE id = ?")
        .bind(url)
        .bind(hoster)
        .bind(id)
        .execute(db)
        .await?;
    reset_file(db, id, FileStatus::Queued).await
}

/// Moves the package's files from one of `from` to `to`. Returns affected file ids.
pub async fn transition_package_files(
    db: &SqlitePool,
    package_id: &str,
    from: &[FileStatus],
    to: FileStatus,
) -> sqlx::Result<Vec<String>> {
    if from.is_empty() {
        return Ok(Vec::new());
    }
    let placeholders = vec!["?"; from.len()].join(", ");
    let sql = format!(
        "UPDATE files SET status = ?, retry_at = NULL, error = NULL, retries = 0
         WHERE package_id = ? AND status IN ({placeholders})
         RETURNING id"
    );
    let query = sqlx::query_scalar(AssertSqlSafe(sql))
        .bind(to)
        .bind(package_id);
    from.iter()
        .fold(query, |q, status| q.bind(*status))
        .fetch_all(db)
        .await
}

pub async fn set_file_meta(
    db: &SqlitePool,
    id: &str,
    name: &str,
    size: Option<i64>,
    resumable: bool,
) -> sqlx::Result<()> {
    sqlx::query("UPDATE files SET name = ?, size = ?, resumable = ? WHERE id = ?")
        .bind(name)
        .bind(size)
        .bind(resumable)
        .bind(id)
        .execute(db)
        .await?;
    Ok(())
}

pub async fn set_waiting(
    db: &SqlitePool,
    id: &str,
    retries: i64,
    retry_at: i64,
    error: &str,
) -> sqlx::Result<()> {
    sqlx::query(
        "UPDATE files SET status = 'waiting', retries = ?, retry_at = ?, error = ? WHERE id = ?",
    )
    .bind(retries)
    .bind(retry_at)
    .bind(error)
    .bind(id)
    .execute(db)
    .await?;
    Ok(())
}

/// Shows a queued file the wait its hoster's free limit puts on it. Only while still queued:
/// it may have been paused or removed since the scheduler listed it.
pub async fn park_queued(
    db: &SqlitePool,
    id: &str,
    retry_at: i64,
    error: &str,
) -> sqlx::Result<bool> {
    let res = sqlx::query(
        "UPDATE files SET status = 'waiting', retry_at = ?, error = ? WHERE id = ? AND status = 'queued'",
    )
    .bind(retry_at)
    .bind(error)
    .bind(id)
    .execute(db)
    .await?;
    Ok(res.rows_affected() > 0)
}

pub async fn set_failed(
    db: &SqlitePool,
    id: &str,
    status: FileStatus,
    error: &str,
) -> sqlx::Result<()> {
    // Offline: the check may have said online, before the file was deleted there.
    sqlx::query(
        "UPDATE files SET status = ?1, error = ?2, retry_at = NULL,
             online = CASE WHEN ?1 = 'offline' THEN 0 ELSE online END
         WHERE id = ?3",
    )
    .bind(status)
    .bind(error)
    .bind(id)
    .execute(db)
    .await?;
    Ok(())
}

pub async fn set_done(db: &SqlitePool, id: &str, name: &str, size: i64) -> sqlx::Result<()> {
    sqlx::query(
        "UPDATE files SET status = 'done', name = ?, size = ?, bytes_done = ?, error = NULL, retry_at = NULL,
             online = 1
         WHERE id = ?",
    )
    .bind(name)
    .bind(size)
    .bind(size)
    .bind(id)
    .execute(db)
    .await?;
    sqlx::query("DELETE FROM chunks WHERE file_id = ?")
        .bind(id)
        .execute(db)
        .await?;
    Ok(())
}

/// Chunk ranges `(start, pos, end)` of a partially downloaded file.
pub async fn load_chunks(db: &SqlitePool, file_id: &str) -> sqlx::Result<Vec<(i64, i64, i64)>> {
    sqlx::query_as(r#"SELECT start, pos, "end" FROM chunks WHERE file_id = ? ORDER BY start"#)
        .bind(file_id)
        .fetch_all(db)
        .await
}

/// Replaces the chunk map and the file's byte count in one transaction.
pub async fn save_progress(
    db: &SqlitePool,
    file_id: &str,
    bytes_done: i64,
    chunks: &[(i64, i64, i64)],
) -> sqlx::Result<()> {
    let mut tx = db.begin().await?;
    sqlx::query("UPDATE files SET bytes_done = ? WHERE id = ?")
        .bind(bytes_done)
        .bind(file_id)
        .execute(&mut *tx)
        .await?;
    sqlx::query("DELETE FROM chunks WHERE file_id = ?")
        .bind(file_id)
        .execute(&mut *tx)
        .await?;
    for &(start, pos, end) in chunks {
        sqlx::query(r#"INSERT INTO chunks (file_id, start, pos, "end") VALUES (?, ?, ?, ?)"#)
            .bind(file_id)
            .bind(start)
            .bind(pos)
            .bind(end)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn link_checks_move_files_between_queued_and_offline() {
        let db = crate::db::connect_memory().await;
        let id = create_package(&db, "a", "a", None, true, &[file("http://x/a")])
            .await
            .unwrap();
        let f = package_files(&db, &id).await.unwrap()[0].id.clone();
        set_file_check(&db, &f, "http://x/a", None, None, Some(false))
            .await
            .unwrap();
        assert_eq!(
            package_files(&db, &id).await.unwrap()[0].status,
            FileStatus::Offline
        );
        set_file_check(&db, &f, "http://x/a", None, None, Some(true))
            .await
            .unwrap();
        assert_eq!(
            package_files(&db, &id).await.unwrap()[0].status,
            FileStatus::Queued,
            "online again"
        );

        // Gone between the check and the download, then back.
        set_failed(&db, &f, FileStatus::Offline, "HTTP 404")
            .await
            .unwrap();
        assert_eq!(
            package_files(&db, &id).await.unwrap()[0].online,
            Some(false)
        );
        set_done(&db, &f, "a", 1).await.unwrap();
        assert_eq!(package_files(&db, &id).await.unwrap()[0].online, Some(true));
    }

    /// Clicking Start right after renaming sends both at once, and a link check may still run.
    #[tokio::test]
    async fn started_packages_keep_folder_and_links() {
        let db = crate::db::connect_memory().await;
        let files = [file("http://x/a")];
        let a = create_package(&db, "a", "a", None, true, &files)
            .await
            .unwrap();
        let b = create_package(&db, "b", "b", None, true, &[])
            .await
            .unwrap();
        let ids = [files[0].id.clone()];
        assert!(set_dir_name(&db, &a, "a2").await.unwrap());
        assert!(!delete_empty_package(&db, &a).await.unwrap());
        assert!(confirm_package(&db, &a, false).await.unwrap());
        let f = &package_files(&db, &a).await.unwrap()[0];
        assert_eq!(f.status, FileStatus::Paused);

        assert!(!set_dir_name(&db, &a, "a3").await.unwrap());
        assert!(!move_files(&db, &ids, &b).await.unwrap());
        assert!(!delete_staged_files(&db, &ids).await.unwrap());
        let stored = set_file_check(&db, &ids[0], "http://x/old", None, None, Some(false));
        assert!(!stored.await.unwrap(), "result for a replaced link");
        let p = get_package(&db, &a).await.unwrap().unwrap();
        assert_eq!((p.dir_name.as_str(), p.files.len()), ("a2", 1));
        assert_eq!(p.files[0].online, None);
    }

    /// Updates made from what was read a while ago only apply if the file is still in that
    /// state: a pause or start in between wins.
    #[tokio::test]
    async fn late_updates_leave_changed_files_alone() {
        let db = crate::db::connect_memory().await;
        let id = create_package(&db, "a", "a", None, false, &[file("http://x/a")])
            .await
            .unwrap();
        let f = package_files(&db, &id).await.unwrap()[0].id.clone();
        let status = || async { package_files(&db, &id).await.unwrap()[0].status };

        for s in [
            FileStatus::Paused,
            FileStatus::Downloading,
            FileStatus::Done,
            FileStatus::Queued,
        ] {
            set_status(&db, &f, s).await.unwrap();
            assert!(!requeue_file(&db, &f).await.unwrap(), "{s:?}");
            assert_eq!(status().await, s);
        }
        for s in [FileStatus::Failed, FileStatus::Waiting] {
            set_status(&db, &f, s).await.unwrap();
            assert!(requeue_file(&db, &f).await.unwrap(), "{s:?}");
            assert_eq!(status().await, FileStatus::Queued);
        }

        for s in [
            FileStatus::Queued,
            FileStatus::Downloading,
            FileStatus::Paused,
        ] {
            set_status(&db, &f, s).await.unwrap();
            assert!(!reset_done_file(&db, &f).await.unwrap(), "{s:?}");
            assert_eq!(status().await, s);
        }
        set_done(&db, &f, "a", 10).await.unwrap();
        save_progress(&db, &f, 10, &[(0, 10, 10)]).await.unwrap();
        assert!(reset_done_file(&db, &f).await.unwrap());
        assert_eq!(status().await, FileStatus::Queued);
        assert!(load_chunks(&db, &f).await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn empty_organize_runs_are_forgotten() {
        let db = crate::db::connect_memory().await;
        let empty = create_package(&db, "a", "a", None, false, &[file("http://x/a")])
            .await
            .unwrap();
        let moved = create_package(&db, "b", "b", None, false, &[file("http://x/b")])
            .await
            .unwrap();
        add_move(&db, &moved, "/dl/b.mkv", "/media/b.mkv", Some(1), false)
            .await
            .unwrap();
        for id in [&empty, &moved] {
            sqlx::query("UPDATE packages SET organize_status = 'running' WHERE id = ?")
                .bind(id)
                .execute(&db)
                .await
                .unwrap();
            set_organize_status(&db, id, OrganizeStatus::Done, Some("n"))
                .await
                .unwrap();
            clear_empty_organize(&db, id).await.unwrap();
        }
        let empty = get_package(&db, &empty).await.unwrap().unwrap();
        let moved = get_package(&db, &moved).await.unwrap().unwrap();
        assert_eq!(empty.organize_status, None, "nothing moved: may run again");
        assert_eq!(
            moved.organize_status,
            Some(OrganizeStatus::Done),
            "files moved: kept"
        );
    }

    fn file(url: &str) -> NewFile {
        NewFile {
            id: new_id(),
            url: url.into(),
            hoster: "example.com".into(),
            name: "f".into(),
            size: None,
            online: None,
        }
    }

    #[tokio::test]
    async fn queue_order_and_retry() {
        let db = crate::db::connect_memory().await;
        let a = create_package(&db, "a", "a", None, false, &[file("u1"), file("u2")])
            .await
            .unwrap();
        let a = a.as_str();
        let b = create_package(&db, "b", "b", None, false, &[file("u3")])
            .await
            .unwrap();
        let b = b.as_str();
        set_package_priority(&db, b, 5).await.unwrap();

        let urls: Vec<_> = runnable_files(&db)
            .await
            .unwrap()
            .into_iter()
            .map(|f| f.url)
            .collect();
        assert_eq!(urls, ["u3", "u1", "u2"]);

        // Staged packages don't run until confirmed.
        let staged = create_package(&db, "c", "c", None, true, &[file("u4")])
            .await
            .unwrap();
        let staged = staged.as_str();
        assert_eq!(runnable_files(&db).await.unwrap().len(), 3);
        assert!(confirm_package(&db, staged, true).await.unwrap());
        assert!(!confirm_package(&db, staged, true).await.unwrap());
        assert_eq!(runnable_files(&db).await.unwrap().len(), 4);
        delete_package(&db, staged).await.unwrap();

        let p = get_package(&db, a).await.unwrap().unwrap();
        set_waiting(&db, &p.files[0].id, 1, now() + 60, "timeout")
            .await
            .unwrap();
        let urls: Vec<_> = runnable_files(&db)
            .await
            .unwrap()
            .into_iter()
            .map(|f| f.url)
            .collect();
        assert_eq!(urls, ["u3", "u2"]);
        assert!(next_retry_at(&db).await.unwrap().unwrap() > now());

        let ids = transition_package_files(
            &db,
            a,
            &[FileStatus::Queued, FileStatus::Waiting],
            FileStatus::Paused,
        )
        .await
        .unwrap();
        assert_eq!(ids.len(), 2);
        assert_eq!(runnable_files(&db).await.unwrap().len(), 1);
    }

    #[tokio::test]
    async fn chunks_roundtrip_and_cascade() {
        let db = crate::db::connect_memory().await;
        let p = create_package(&db, "a", "a", None, false, &[file("u")])
            .await
            .unwrap();
        let p = p.as_str();
        let f = get_package(&db, p).await.unwrap().unwrap().files[0]
            .id
            .clone();
        let f = f.as_str();
        save_progress(&db, f, 30, &[(0, 10, 50), (50, 70, 100)])
            .await
            .unwrap();
        assert_eq!(
            load_chunks(&db, f).await.unwrap(),
            [(0, 10, 50), (50, 70, 100)]
        );
        assert_eq!(get_file(&db, f).await.unwrap().unwrap().bytes_done, 30);
        delete_package(&db, p).await.unwrap();
        assert!(load_chunks(&db, f).await.unwrap().is_empty());
    }
}
