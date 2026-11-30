//! Admin password, web sessions and API tokens. Callers pass hashes, never secrets.

use serde::Serialize;
use sqlx::SqlitePool;
use utoipa::ToSchema;

use crate::db::now;

pub async fn admin_password_hash(db: &SqlitePool) -> sqlx::Result<Option<String>> {
    sqlx::query_scalar("SELECT password_hash FROM admin WHERE id = 1")
        .fetch_optional(db)
        .await
}

pub async fn set_admin_password_hash(db: &SqlitePool, hash: &str) -> sqlx::Result<()> {
    sqlx::query(
        "INSERT INTO admin (id, password_hash, updated_at) VALUES (1, ?1, ?2)
         ON CONFLICT (id) DO UPDATE SET password_hash = ?1, updated_at = ?2",
    )
    .bind(hash)
    .bind(now())
    .execute(db)
    .await?;
    Ok(())
}

/// The setup wizard step to resume, None once it is finished or skipped.
pub async fn onboarding(db: &SqlitePool) -> sqlx::Result<Option<String>> {
    Ok(
        sqlx::query_scalar::<_, Option<String>>("SELECT onboarding FROM admin WHERE id = 1")
            .fetch_optional(db)
            .await?
            .flatten(),
    )
}

pub async fn set_onboarding(db: &SqlitePool, step: Option<&str>) -> sqlx::Result<()> {
    sqlx::query("UPDATE admin SET onboarding = ? WHERE id = 1")
        .bind(step)
        .execute(db)
        .await?;
    Ok(())
}

pub async fn create_session(db: &SqlitePool, token_hash: &str, ttl_secs: i64) -> sqlx::Result<()> {
    let now = now();
    sqlx::query("INSERT INTO sessions (token_hash, created_at, expires_at) VALUES (?, ?, ?)")
        .bind(token_hash)
        .bind(now)
        .bind(now + ttl_secs)
        .execute(db)
        .await?;
    Ok(())
}

pub async fn session_valid(db: &SqlitePool, token_hash: &str) -> sqlx::Result<bool> {
    let row: Option<i64> =
        sqlx::query_scalar("SELECT 1 FROM sessions WHERE token_hash = ? AND expires_at > ?")
            .bind(token_hash)
            .bind(now())
            .fetch_optional(db)
            .await?;
    Ok(row.is_some())
}

pub async fn delete_session(db: &SqlitePool, token_hash: &str) -> sqlx::Result<()> {
    sqlx::query("DELETE FROM sessions WHERE token_hash = ?")
        .bind(token_hash)
        .execute(db)
        .await?;
    Ok(())
}

/// Drops expired sessions and, when the admin password changes, all of them.
pub async fn delete_sessions(db: &SqlitePool, only_expired: bool) -> sqlx::Result<()> {
    let cutoff = if only_expired { now() } else { i64::MAX };
    sqlx::query("DELETE FROM sessions WHERE expires_at <= ?")
        .bind(cutoff)
        .execute(db)
        .await?;
    Ok(())
}

#[derive(Debug, Serialize, ToSchema, sqlx::FromRow)]
pub struct ApiToken {
    #[schema(format = Uuid)]
    pub id: String,
    pub name: String,
    pub created_at: i64,
    pub last_used_at: Option<i64>,
}

pub async fn create_token(db: &SqlitePool, name: &str, token_hash: &str) -> sqlx::Result<ApiToken> {
    sqlx::query_as(
        "INSERT INTO api_tokens (id, name, token_hash, created_at) VALUES (?, ?, ?, ?)
         RETURNING id, name, created_at, last_used_at",
    )
    .bind(crate::new_id())
    .bind(name)
    .bind(token_hash)
    .bind(now())
    .fetch_one(db)
    .await
}

pub async fn list_tokens(db: &SqlitePool) -> sqlx::Result<Vec<ApiToken>> {
    sqlx::query_as("SELECT id, name, created_at, last_used_at FROM api_tokens ORDER BY rowid")
        .fetch_all(db)
        .await
}

/// Returns whether a token was deleted.
pub async fn delete_token(db: &SqlitePool, id: &str) -> sqlx::Result<bool> {
    let res = sqlx::query("DELETE FROM api_tokens WHERE id = ?")
        .bind(id)
        .execute(db)
        .await?;
    Ok(res.rows_affected() > 0)
}

/// Looks up a token by hash and records the use. Returns whether it exists.
pub async fn use_token(db: &SqlitePool, token_hash: &str) -> sqlx::Result<bool> {
    let res = sqlx::query("UPDATE api_tokens SET last_used_at = ? WHERE token_hash = ?")
        .bind(now())
        .bind(token_hash)
        .execute(db)
        .await?;
    Ok(res.rows_affected() > 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn token_lifecycle() {
        let db = crate::db::connect_memory().await;
        let t = create_token(&db, "script", "h1").await.unwrap();
        assert!(use_token(&db, "h1").await.unwrap());
        assert!(!use_token(&db, "nope").await.unwrap());
        assert!(list_tokens(&db).await.unwrap()[0].last_used_at.is_some());
        assert!(delete_token(&db, &t.id).await.unwrap());
        assert!(!use_token(&db, "h1").await.unwrap());
    }

    #[tokio::test]
    async fn sessions_expire() {
        let db = crate::db::connect_memory().await;
        create_session(&db, "live", 60).await.unwrap();
        create_session(&db, "dead", -1).await.unwrap();
        assert!(session_valid(&db, "live").await.unwrap());
        assert!(!session_valid(&db, "dead").await.unwrap());
        delete_sessions(&db, false).await.unwrap();
        assert!(!session_valid(&db, "live").await.unwrap());
    }
}
