//! Archive sets and the password list.

use crate::model::{ArchiveStatus, ArchiveView};
use crate::new_id;
use sqlx::{AssertSqlSafe, SqlitePool};

use crate::db::now;

const COLS: &str = "id, package_id, first_part, depth, status, error, created_at, finished_at, \
                    extracted_to, extracted_bytes, extracted_files";

/// Registers a set unless it is already known. Returns the new id. Checked as part of the insert,
/// since the caller's view of the package may be old: a downloaded set needs all its parts
/// downloaded, a nested one the set it came out of (`parent`, gone after a redownload), and
/// organizing must not be running, which deletes the folder.
pub async fn create(
    db: &SqlitePool,
    package_id: &str,
    first_part: &str,
    parts: &[String],
    depth: i64,
    parent: Option<&str>,
) -> sqlx::Result<Option<String>> {
    let id = new_id();
    let parts = serde_json::to_string(parts).unwrap_or_else(|_| "[]".into());
    let res = sqlx::query(
        "INSERT OR IGNORE INTO archive_sets (id, package_id, first_part, parts, depth, created_at)
         SELECT ?1, ?2, ?3, ?4, ?5, ?6
         WHERE CASE WHEN ?7 IS NULL
             THEN NOT EXISTS (
                 SELECT 1 FROM json_each(?4) part WHERE NOT EXISTS (
                     SELECT 1 FROM files f
                     WHERE f.package_id = ?2 AND f.name = part.value AND f.status = 'done'))
             ELSE EXISTS (SELECT 1 FROM archive_sets WHERE id = ?7) END
           AND NOT EXISTS (SELECT 1 FROM packages WHERE id = ?2 AND organize_status = 'running')",
    )
    .bind(&id)
    .bind(package_id)
    .bind(first_part)
    .bind(parts)
    .bind(depth)
    .bind(now())
    .bind(parent)
    .execute(db)
    .await?;
    Ok((res.rows_affected() > 0).then_some(id))
}

pub async fn get(db: &SqlitePool, id: &str) -> sqlx::Result<Option<ArchiveView>> {
    sqlx::query_as(AssertSqlSafe(format!(
        "SELECT {COLS} FROM archive_sets WHERE id = ?"
    )))
    .bind(id)
    .fetch_optional(db)
    .await
}

/// All parts of a set (relative paths).
pub async fn parts(db: &SqlitePool, id: &str) -> sqlx::Result<Vec<String>> {
    let json: Option<String> = sqlx::query_scalar("SELECT parts FROM archive_sets WHERE id = ?")
        .bind(id)
        .fetch_optional(db)
        .await?;
    Ok(json
        .and_then(|j| serde_json::from_str(&j).ok())
        .unwrap_or_default())
}

pub async fn for_package(db: &SqlitePool, package_id: &str) -> sqlx::Result<Vec<ArchiveView>> {
    sqlx::query_as(AssertSqlSafe(format!(
        "SELECT {COLS} FROM archive_sets WHERE package_id = ? ORDER BY rowid"
    )))
    .bind(package_id)
    .fetch_all(db)
    .await
}

pub async fn all(db: &SqlitePool) -> sqlx::Result<Vec<ArchiveView>> {
    sqlx::query_as(AssertSqlSafe(format!(
        "SELECT {COLS} FROM archive_sets ORDER BY rowid"
    )))
    .fetch_all(db)
    .await
}

/// Sets waiting for extraction, oldest first.
pub async fn pending(db: &SqlitePool) -> sqlx::Result<Vec<ArchiveView>> {
    sqlx::query_as(AssertSqlSafe(format!(
        "SELECT {COLS} FROM archive_sets WHERE status = 'pending' ORDER BY depth, rowid"
    )))
    .fetch_all(db)
    .await
}

/// Forgets a set that isn't extracting or extracted. One statement, so the extraction worker
/// can't claim it in between. Returns whether it was forgotten.
pub async fn forget(db: &SqlitePool, id: &str) -> sqlx::Result<bool> {
    let res = sqlx::query(
        "DELETE FROM archive_sets WHERE id = ? AND status IN ('pending', 'failed', 'needs_password')",
    )
    .bind(id)
    .execute(db)
    .await?;
    Ok(res.rows_affected() > 0)
}

/// Forgets sets that were tried before all their parts were known: a link that was offline has no
/// name until it's back. `parts` are those known now. Returns whether there were any.
pub async fn forget_incomplete(
    db: &SqlitePool,
    package_id: &str,
    parts: &[String],
) -> sqlx::Result<bool> {
    let parts = serde_json::to_string(parts).unwrap_or_else(|_| "[]".into());
    let res = sqlx::query(
        "DELETE FROM archive_sets
         WHERE package_id = ?1 AND depth = 0 AND status IN ('pending', 'failed', 'needs_password')
           AND json_array_length(parts) < json_array_length(?2)
           AND NOT EXISTS (SELECT 1 FROM json_each(archive_sets.parts) old
                           WHERE old.value NOT IN (SELECT value FROM json_each(?2)))",
    )
    .bind(package_id)
    .bind(parts)
    .execute(db)
    .await?;
    Ok(res.rows_affected() > 0)
}

/// Takes a pending set for extraction; false if it changed since it was listed (forgotten,
/// taken already).
pub async fn claim(db: &SqlitePool, id: &str) -> sqlx::Result<bool> {
    let res = sqlx::query(
        "UPDATE archive_sets SET status = 'extracting', error = NULL, finished_at = NULL
         WHERE id = ? AND status = 'pending'",
    )
    .bind(id)
    .execute(db)
    .await?;
    Ok(res.rows_affected() > 0)
}

/// Notes the files the extraction is about to create, for `unpacking` after a crash.
pub async fn set_unpacking(db: &SqlitePool, id: &str, files: &[String]) -> sqlx::Result<()> {
    let files = serde_json::to_string(files).unwrap_or_else(|_| "[]".into());
    sqlx::query("UPDATE archive_sets SET unpacking = ? WHERE id = ?")
        .bind(files)
        .bind(id)
        .execute(db)
        .await?;
    Ok(())
}

/// What an extraction that never ended was creating.
pub async fn unpacking(db: &SqlitePool, id: &str) -> sqlx::Result<Vec<String>> {
    let json: Option<Option<String>> =
        sqlx::query_scalar("SELECT unpacking FROM archive_sets WHERE id = ?")
            .bind(id)
            .fetch_optional(db)
            .await?;
    Ok(json
        .flatten()
        .and_then(|j| serde_json::from_str(&j).ok())
        .unwrap_or_default())
}

/// The extraction ended with this: what it created is no longer half-written.
pub async fn set_status(
    db: &SqlitePool,
    id: &str,
    status: ArchiveStatus,
    error: Option<&str>,
) -> sqlx::Result<()> {
    let finished = (!status.is_active()).then(now);
    sqlx::query(
        "UPDATE archive_sets SET status = ?, error = ?, finished_at = ?, unpacking = NULL
         WHERE id = ?",
    )
    .bind(status)
    .bind(error)
    .bind(finished)
    .bind(id)
    .execute(db)
    .await?;
    Ok(())
}

pub async fn set_extracted(
    db: &SqlitePool,
    id: &str,
    to: &str,
    bytes: i64,
    files: i64,
) -> sqlx::Result<()> {
    sqlx::query(
        "UPDATE archive_sets SET extracted_to = ?, extracted_bytes = ?, extracted_files = ? WHERE id = ?",
    )
    .bind(to)
    .bind(bytes)
    .bind(files)
    .bind(id)
    .execute(db)
    .await?;
    Ok(())
}

/// After a restart nothing is extracting. An interrupted organizing step was extracted already:
/// extracting it again would put renamed copies next to the files, and the package's own
/// organize run moves what is left.
pub async fn reset_running(db: &SqlitePool) -> sqlx::Result<()> {
    sqlx::query("UPDATE archive_sets SET status = 'pending' WHERE status = 'extracting'")
        .execute(db)
        .await?;
    sqlx::query(
        "UPDATE archive_sets SET status = 'done', finished_at = ? WHERE status = 'organizing'",
    )
    .bind(now())
    .execute(db)
    .await?;
    Ok(())
}

/// Puts failed/password-blocked sets of a package back into the queue, unless the package is
/// being organized, which deletes the folder.
pub async fn retry_package(db: &SqlitePool, package_id: &str) -> sqlx::Result<u64> {
    let res = sqlx::query(
        "UPDATE archive_sets SET status = 'pending', error = NULL, finished_at = NULL
         WHERE package_id = ? AND status IN ('failed', 'needs_password')
           AND NOT EXISTS (SELECT 1 FROM packages p
                           WHERE p.id = package_id AND p.organize_status = 'running')",
    )
    .bind(package_id)
    .execute(db)
    .await?;
    Ok(res.rows_affected())
}

/// The global password list: recently successful first, then by hits, then in the order added.
pub async fn passwords(db: &SqlitePool) -> sqlx::Result<Vec<String>> {
    sqlx::query_scalar(
        "SELECT value FROM passwords
         ORDER BY last_success_at IS NULL, last_success_at DESC, hits DESC, rowid",
    )
    .fetch_all(db)
    .await
}

/// Replaces the list, keeping statistics of passwords that stay.
pub async fn set_passwords(db: &SqlitePool, values: &[String]) -> sqlx::Result<()> {
    let mut tx = db.begin().await?;
    sqlx::query("CREATE TEMP TABLE IF NOT EXISTS keep_pw (value TEXT PRIMARY KEY)")
        .execute(&mut *tx)
        .await?;
    sqlx::query("DELETE FROM keep_pw").execute(&mut *tx).await?;
    for v in values {
        sqlx::query("INSERT OR IGNORE INTO keep_pw (value) VALUES (?)")
            .bind(v)
            .execute(&mut *tx)
            .await?;
        sqlx::query("INSERT OR IGNORE INTO passwords (value, created_at) VALUES (?, ?)")
            .bind(v)
            .bind(now())
            .execute(&mut *tx)
            .await?;
    }
    sqlx::query("DELETE FROM passwords WHERE value NOT IN (SELECT value FROM keep_pw)")
        .execute(&mut *tx)
        .await?;
    tx.commit().await
}

/// Counts a successful use; unknown passwords (e.g. a package password) are added. Only here:
/// any web page can send a package password through Click'n'Load.
pub async fn password_used(db: &SqlitePool, value: &str) -> sqlx::Result<()> {
    sqlx::query(
        "INSERT INTO passwords (value, hits, last_success_at, created_at) VALUES (?, 1, ?, ?)
         ON CONFLICT (value) DO UPDATE SET hits = hits + 1, last_success_at = excluded.last_success_at",
    )
    .bind(value)
    .bind(now())
    .bind(now())
    .execute(db)
    .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::packages;

    /// A package whose files are all downloaded.
    async fn downloaded(db: &SqlitePool, names: &[&str]) -> String {
        let files: Vec<packages::NewFile> = names
            .iter()
            .map(|n| packages::NewFile {
                id: new_id(),
                url: format!("http://x/{n}"),
                hoster: "direct".into(),
                name: n.to_string(),
                size: None,
                online: None,
            })
            .collect();
        let pkg = packages::create_package(db, "p", "p", None, false, &files)
            .await
            .unwrap();
        for f in &files {
            packages::set_done(db, &f.id, &f.name, 1).await.unwrap();
        }
        pkg
    }

    /// Finishing, organizing and extracting each check the others in their own statement, so
    /// none can start on an old view of the package.
    #[tokio::test]
    async fn extracting_and_organizing_exclude_each_other() {
        let db = crate::db::connect_memory().await;
        let pkg = downloaded(&db, &["a.rar", "b.rar"]).await;
        let (a, b) = (["a.rar".to_string()], ["b.rar".to_string()]);
        let set = create(&db, &pkg, "a.rar", &a, 0, None).await.unwrap();
        let set = set.unwrap();
        let finish = || packages::set_package_finished(&db, &pkg, "p", "/p");
        assert!(!finish().await.unwrap(), "still extracting");
        set_status(&db, &set, ArchiveStatus::Failed, None)
            .await
            .unwrap();
        assert!(finish().await.unwrap());
        assert!(!finish().await.unwrap(), "only once");

        assert!(packages::queue_organize(&db, &pkg, false).await.unwrap());
        assert_eq!(retry_package(&db, &pkg).await.unwrap(), 1);
        assert!(!packages::claim_organize(&db, &pkg).await.unwrap());
        set_status(&db, &set, ArchiveStatus::Failed, None)
            .await
            .unwrap();
        assert!(packages::claim_organize(&db, &pkg).await.unwrap());
        assert_eq!(retry_package(&db, &pkg).await.unwrap(), 0);
        let new = create(&db, &pkg, "b.rar", &b, 0, None).await.unwrap();
        assert!(new.is_none(), "being organized");
    }

    #[tokio::test]
    async fn sets_need_their_parts_or_their_parent() {
        let db = crate::db::connect_memory().await;
        let pkg = downloaded(&db, &["a.rar"]).await;
        let parts = ["a.rar".to_string(), "a.r00".to_string()];
        let set = create(&db, &pkg, "a.rar", &parts, 0, None).await.unwrap();
        assert!(set.is_none(), "a.r00 isn't downloaded");
        let set = create(&db, &pkg, "a.rar", &parts[..1], 0, None).await;
        let set = set.unwrap().unwrap();
        // A file an archive needs isn't reset under it.
        let file = &packages::package_files(&db, &pkg).await.unwrap()[0];
        assert!(!packages::reset_done_file(&db, &file.id).await.unwrap());

        let nested = ["in.zip".to_string()];
        let id = create(&db, &pkg, "in.zip", &nested, 1, Some(&set)).await;
        assert!(id.unwrap().is_some());
        packages::reset_package(&db, &pkg, crate::model::FileStatus::Queued)
            .await
            .unwrap();
        let id = create(&db, &pkg, "in.zip", &nested, 1, Some(&set)).await;
        assert!(id.unwrap().is_none(), "redownloaded: its parent is gone");
    }

    #[tokio::test]
    async fn sets_and_passwords() {
        let db = crate::db::connect_memory().await;
        let pkg = downloaded(&db, &["a.part1.rar", "a.part2.rar"]).await;
        let parts = vec!["a.part1.rar".to_string(), "a.part2.rar".to_string()];
        let id = create(&db, &pkg, "a.part1.rar", &parts, 0, None)
            .await
            .unwrap()
            .unwrap();
        assert!(
            create(&db, &pkg, "a.part1.rar", &parts, 0, None)
                .await
                .unwrap()
                .is_none()
        );
        assert_eq!(super::parts(&db, &id).await.unwrap(), parts);
        assert_eq!(pending(&db).await.unwrap().len(), 1);

        set_status(&db, &id, ArchiveStatus::NeedsPassword, Some("wrong"))
            .await
            .unwrap();
        assert!(pending(&db).await.unwrap().is_empty());
        assert_eq!(retry_package(&db, &pkg).await.unwrap(), 1);
        assert_eq!(pending(&db).await.unwrap().len(), 1);

        set_passwords(&db, &["one".into(), "two".into(), "three".into()])
            .await
            .unwrap();
        password_used(&db, "two").await.unwrap();
        assert_eq!(passwords(&db).await.unwrap()[0], "two");
        set_passwords(&db, &["two".into(), "four".into()])
            .await
            .unwrap();
        let list = passwords(&db).await.unwrap();
        assert_eq!(list[0], "two", "stats survive a list edit");
        assert_eq!(list.len(), 2);
    }

    /// The extraction worker claims a set, a link redownload forgets it: whichever comes first
    /// wins, the other sees it and backs off.
    #[tokio::test]
    async fn claim_and_forget_exclude_each_other() {
        let db = crate::db::connect_memory().await;
        let pkg = downloaded(&db, &["a.part1.rar", "a.part2.rar"]).await;
        let parts = ["a.part1.rar".to_string(), "a.part2.rar".to_string()];
        let id = create(&db, &pkg, &parts[0], &parts, 0, None)
            .await
            .unwrap()
            .unwrap();

        assert!(claim(&db, &id).await.unwrap());
        assert!(!claim(&db, &id).await.unwrap(), "taken already");
        assert!(!forget(&db, &id).await.unwrap(), "extracting: kept");
        assert!(get(&db, &id).await.unwrap().is_some());

        set_status(&db, &id, ArchiveStatus::Failed, Some("x"))
            .await
            .unwrap();
        assert!(
            !claim(&db, &id).await.unwrap(),
            "only pending sets are claimed"
        );
        assert!(forget(&db, &id).await.unwrap());
        assert!(get(&db, &id).await.unwrap().is_none());

        let id = create(&db, &pkg, &parts[0], &parts, 0, None)
            .await
            .unwrap()
            .unwrap();
        assert!(forget(&db, &id).await.unwrap(), "pending: forgotten");
        assert!(
            !claim(&db, &id).await.unwrap(),
            "forgotten: nothing to claim"
        );

        let id = create(&db, &pkg, &parts[0], &parts, 0, None)
            .await
            .unwrap()
            .unwrap();
        set_status(&db, &id, ArchiveStatus::Done, None)
            .await
            .unwrap();
        assert!(!forget(&db, &id).await.unwrap(), "done: kept");
    }
}
