//! Per-package log: engine events and hook output, shown in the UI.

use crate::model::{LogEntry, LogLevel};
use sqlx::SqlitePool;

use crate::db::now;

/// Entries kept per package; older ones are dropped.
const KEEP: i64 = 500;

pub async fn add(
    db: &SqlitePool,
    package_id: Option<&str>,
    level: LogLevel,
    message: &str,
) -> sqlx::Result<()> {
    sqlx::query("INSERT INTO package_log (package_id, ts, level, message) VALUES (?, ?, ?, ?)")
        .bind(package_id)
        .bind(now())
        .bind(level)
        .bind(message)
        .execute(db)
        .await?;
    if let Some(p) = package_id {
        sqlx::query(
            "DELETE FROM package_log WHERE package_id = ? AND rowid NOT IN
             (SELECT rowid FROM package_log WHERE package_id = ? ORDER BY rowid DESC LIMIT ?)",
        )
        .bind(p)
        .bind(p)
        .bind(KEEP)
        .execute(db)
        .await?;
    }
    Ok(())
}

/// Newest first.
pub async fn list(
    db: &SqlitePool,
    package_id: Option<&str>,
    limit: i64,
) -> sqlx::Result<Vec<LogEntry>> {
    let sql = "SELECT package_id, ts, level, message FROM package_log
               WHERE ?1 IS NULL OR package_id = ?1 ORDER BY rowid DESC LIMIT ?2";
    sqlx::query_as(sql)
        .bind(package_id)
        .bind(limit)
        .fetch_all(db)
        .await
}
