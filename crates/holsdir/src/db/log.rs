//! The log shown in the UI: engine events, user actions and hook output, per package or global.

use crate::model::{LogEntry, LogLevel};
use sqlx::{QueryBuilder, Sqlite, SqlitePool};

use crate::db::now;

/// Entries kept per package; older ones are dropped.
const KEEP_PER_PACKAGE: i64 = 500;
/// Entries kept in all; the oldest go first.
const KEEP: i64 = 20_000;

/// Adds an entry and returns the package's name, for the server log. A package that is gone
/// keeps the name its earlier entries had.
pub async fn add(
    db: &SqlitePool,
    package_id: Option<&str>,
    level: LogLevel,
    message: &str,
) -> sqlx::Result<Option<String>> {
    let name: Option<String> = sqlx::query_scalar(
        "INSERT INTO log (ts, level, package_id, package_name, message)
         VALUES (?1, ?2, ?3, COALESCE(
             (SELECT name FROM packages WHERE id = ?3),
             (SELECT package_name FROM log WHERE package_id = ?3 ORDER BY id DESC LIMIT 1)), ?4)
         RETURNING package_name",
    )
    .bind(now())
    .bind(level)
    .bind(package_id)
    .bind(message)
    .fetch_one(db)
    .await?;
    if let Some(p) = package_id {
        sqlx::query(
            "DELETE FROM log WHERE package_id = ?1 AND id <=
             (SELECT id FROM log WHERE package_id = ?1 ORDER BY id DESC LIMIT 1 OFFSET ?2)",
        )
        .bind(p)
        .bind(KEEP_PER_PACKAGE)
        .execute(db)
        .await?;
    }
    sqlx::query("DELETE FROM log WHERE id <= (SELECT MAX(id) FROM log) - ?")
        .bind(KEEP)
        .execute(db)
        .await?;
    Ok(name)
}

/// Earlier entries show the package under its new name too, so one search finds them all.
pub async fn rename_package(db: &SqlitePool, package_id: &str, name: &str) -> sqlx::Result<()> {
    sqlx::query("UPDATE log SET package_name = ? WHERE package_id = ?")
        .bind(name)
        .bind(package_id)
        .execute(db)
        .await?;
    Ok(())
}

#[derive(Debug, Default)]
pub struct Filter {
    pub package_id: Option<String>,
    /// Any of these; empty = all.
    pub levels: Vec<LogLevel>,
    /// In the message or the package name, case ignored.
    pub text: Option<String>,
    /// Only entries older than this id (the next page).
    pub before: Option<i64>,
    /// Only entries newer than this id (polling for new ones).
    pub after: Option<i64>,
    pub limit: i64,
}

/// Newest first.
pub async fn list(db: &SqlitePool, f: &Filter) -> sqlx::Result<Vec<LogEntry>> {
    let mut q: QueryBuilder<Sqlite> = QueryBuilder::new(
        "SELECT id, ts, level, package_id, package_name, message FROM log WHERE 1",
    );
    if let Some(p) = &f.package_id {
        q.push(" AND package_id = ").push_bind(p);
    }
    if !f.levels.is_empty() {
        q.push(" AND level IN (");
        let mut sep = q.separated(", ");
        for l in &f.levels {
            sep.push_bind(*l);
        }
        q.push(")");
    }
    if let Some(t) = f.text.as_deref().map(str::trim).filter(|t| !t.is_empty()) {
        // instr, not LIKE: paths and release names are full of `_`.
        q.push(" AND instr(lower(message || ' ' || coalesce(package_name, '')), lower(")
            .push_bind(t)
            .push(")) > 0");
    }
    if let Some(b) = f.before {
        q.push(" AND id < ").push_bind(b);
    }
    if let Some(a) = f.after {
        q.push(" AND id > ").push_bind(a);
    }
    q.push(" ORDER BY id DESC LIMIT ").push_bind(f.limit);
    q.build_query_as().fetch_all(db).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::{connect_memory, packages};

    fn all() -> Filter {
        Filter {
            limit: 100,
            ..Default::default()
        }
    }

    #[tokio::test]
    async fn outlives_its_package_and_filters() {
        let db = connect_memory().await;
        let id = packages::create_package(&db, "Some.Movie.2026", "dir", None, false, &[])
            .await
            .unwrap();
        let name = add(&db, Some(&id), LogLevel::Info, "downloaded a_b.rar")
            .await
            .unwrap();
        assert_eq!(name.as_deref(), Some("Some.Movie.2026"));
        add(&db, None, LogLevel::Warn, "failed login attempt")
            .await
            .unwrap();
        packages::delete_package(&db, &id).await.unwrap();
        // Gone, but later entries still carry its name.
        let name = add(&db, Some(&id), LogLevel::Error, "deleting failed")
            .await
            .unwrap();
        assert_eq!(name.as_deref(), Some("Some.Movie.2026"));

        let entries = list(&db, &all()).await.unwrap();
        assert_eq!(entries.len(), 3);
        assert_eq!(entries[0].message, "deleting failed");

        let by_package = Filter {
            package_id: Some(id.clone()),
            ..all()
        };
        assert_eq!(list(&db, &by_package).await.unwrap().len(), 2);
        let by_level = Filter {
            levels: vec![LogLevel::Warn, LogLevel::Error],
            ..all()
        };
        assert_eq!(list(&db, &by_level).await.unwrap().len(), 2);
        // `_` is no wildcard, case is ignored, the package name counts.
        let text = |t: &str| Filter {
            text: Some(t.into()),
            ..all()
        };
        assert_eq!(list(&db, &text("A_B")).await.unwrap().len(), 1);
        assert_eq!(list(&db, &text("a%b")).await.unwrap().len(), 0);
        assert_eq!(list(&db, &text("some.movie")).await.unwrap().len(), 2);

        let newest = entries[0].id;
        let older = Filter {
            before: Some(newest),
            ..all()
        };
        assert_eq!(list(&db, &older).await.unwrap().len(), 2);
        let newer = Filter {
            after: Some(entries[1].id),
            ..all()
        };
        assert_eq!(list(&db, &newer).await.unwrap()[0].id, newest);
    }

    #[tokio::test]
    async fn keeps_the_newest_entries_per_package() {
        let db = connect_memory().await;
        let id = packages::create_package(&db, "a", "a", None, true, &[])
            .await
            .unwrap();
        add(&db, None, LogLevel::Info, "global").await.unwrap();
        for i in 0..KEEP_PER_PACKAGE + 3 {
            add(&db, Some(&id), LogLevel::Info, &i.to_string())
                .await
                .unwrap();
        }
        let everything = Filter {
            limit: 1000,
            ..Default::default()
        };
        let entries = list(&db, &everything).await.unwrap();
        assert_eq!(entries.len() as i64, KEEP_PER_PACKAGE + 1);
        assert_eq!(entries[entries.len() - 1].message, "global");
        assert_eq!(entries[entries.len() - 2].message, "3", "oldest go first");
    }

    #[tokio::test]
    async fn renaming_renames_earlier_entries() {
        let db = connect_memory().await;
        let id = packages::create_package(&db, "old", "dir", None, true, &[])
            .await
            .unwrap();
        add(&db, Some(&id), LogLevel::Info, "added").await.unwrap();
        rename_package(&db, &id, "new").await.unwrap();
        let entries = list(&db, &all()).await.unwrap();
        assert_eq!(entries[0].package_name.as_deref(), Some("new"));
    }
}
