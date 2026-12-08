//! Hoster accounts. Secrets are stored encrypted (see `vault`).

use serde::{Deserialize, Serialize};
use sqlx::{AssertSqlSafe, SqlitePool};
use utoipa::ToSchema;

use crate::db::now;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema, sqlx::Type)]
#[serde(rename_all = "snake_case")]
#[sqlx(rename_all = "snake_case")]
pub enum AccountStatus {
    Unchecked,
    Ok,
    /// Wrong credentials; not used until edited.
    Invalid,
    /// Premium ran out.
    Expired,
    /// Temporarily unusable (quota, flood lock...) until `unavailable_until`.
    Unavailable,
}

/// An account as the API shows it: never includes the secret.
#[derive(Debug, Clone, Serialize, ToSchema, sqlx::FromRow)]
pub struct Account {
    #[schema(format = Uuid)]
    pub id: String,
    pub service: String,
    pub login: String,
    pub enabled: bool,
    /// Higher is tried first.
    pub priority: i64,
    pub status: AccountStatus,
    pub status_message: Option<String>,
    pub premium: bool,
    pub expires_at: Option<i64>,
    /// Bytes; null = unlimited or unknown.
    pub traffic_left: Option<i64>,
    pub checked_at: Option<i64>,
    pub unavailable_until: Option<i64>,
}

impl Account {
    /// Usable for downloads right now.
    pub fn usable(&self) -> bool {
        self.enabled
            && match self.status {
                AccountStatus::Ok | AccountStatus::Unchecked => true,
                AccountStatus::Unavailable => self.unavailable_until.is_none_or(|t| t <= now()),
                AccountStatus::Invalid | AccountStatus::Expired => false,
            }
    }
}

const COLS: &str = "id, service, login, enabled, priority, status, status_message, premium, expires_at, \
                    traffic_left, checked_at, unavailable_until";

pub async fn list(db: &SqlitePool) -> sqlx::Result<Vec<Account>> {
    sqlx::query_as(AssertSqlSafe(format!(
        "SELECT {COLS} FROM accounts ORDER BY service, priority DESC, rowid"
    )))
    .fetch_all(db)
    .await
}

pub async fn get(db: &SqlitePool, id: &str) -> sqlx::Result<Option<Account>> {
    sqlx::query_as(AssertSqlSafe(format!(
        "SELECT {COLS} FROM accounts WHERE id = ?"
    )))
    .bind(id)
    .fetch_optional(db)
    .await
}

/// The login details an attempt used. What it finds out is stored only while they are still the
/// account's: a slow login with the old password says nothing about the new one.
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct Login {
    pub login: String,
    pub secret_enc: Vec<u8>,
}

pub async fn login(db: &SqlitePool, id: &str) -> sqlx::Result<Option<Login>> {
    sqlx::query_as("SELECT login, secret_enc FROM accounts WHERE id = ?")
        .bind(id)
        .fetch_optional(db)
        .await
}

pub async fn create(
    db: &SqlitePool,
    service: &str,
    login: &str,
    secret_enc: &[u8],
    priority: i64,
) -> sqlx::Result<String> {
    sqlx::query_scalar(
        "INSERT INTO accounts (id, service, login, secret_enc, priority, created_at)
         VALUES (?, ?, ?, ?, ?, ?) RETURNING id",
    )
    .bind(crate::new_id())
    .bind(service)
    .bind(login)
    .bind(secret_enc)
    .bind(priority)
    .bind(now())
    .fetch_one(db)
    .await
}

pub struct AccountUpdate<'a> {
    pub login: Option<&'a str>,
    pub secret_enc: Option<&'a [u8]>,
    pub enabled: Option<bool>,
    pub priority: Option<i64>,
}

pub async fn update(db: &SqlitePool, id: &str, u: AccountUpdate<'_>) -> sqlx::Result<bool> {
    // New credentials invalidate the previous check.
    let creds_changed = u.login.is_some() || u.secret_enc.is_some();
    let res = sqlx::query(
        "UPDATE accounts SET
            login = COALESCE(?, login),
            secret_enc = COALESCE(?, secret_enc),
            enabled = COALESCE(?, enabled),
            priority = COALESCE(?, priority),
            status = CASE WHEN ? THEN 'unchecked' ELSE status END,
            plugin_state_enc = CASE WHEN ? THEN NULL ELSE plugin_state_enc END
         WHERE id = ?",
    )
    .bind(u.login)
    .bind(u.secret_enc)
    .bind(u.enabled)
    .bind(u.priority)
    .bind(creds_changed)
    .bind(creds_changed)
    .bind(id)
    .execute(db)
    .await?;
    Ok(res.rows_affected() > 0)
}

pub async fn delete(db: &SqlitePool, id: &str) -> sqlx::Result<bool> {
    let res = sqlx::query("DELETE FROM accounts WHERE id = ?")
        .bind(id)
        .execute(db)
        .await?;
    Ok(res.rows_affected() > 0)
}

/// The plugin's saved state for the account (encrypted), if any.
pub async fn plugin_state(db: &SqlitePool, id: &str) -> sqlx::Result<Option<Vec<u8>>> {
    Ok(
        sqlx::query_scalar("SELECT plugin_state_enc FROM accounts WHERE id = ?")
            .bind(id)
            .fetch_optional(db)
            .await?
            .flatten(),
    )
}

pub async fn set_plugin_state(
    db: &SqlitePool,
    id: &str,
    used: &Login,
    state_enc: Option<&[u8]>,
) -> sqlx::Result<()> {
    sqlx::query(
        "UPDATE accounts SET plugin_state_enc = ? WHERE id = ? AND login = ? AND secret_enc = ?",
    )
    .bind(state_enc)
    .bind(id)
    .bind(&used.login)
    .bind(&used.secret_enc)
    .execute(db)
    .await?;
    Ok(())
}

pub struct CheckResult<'a> {
    pub status: AccountStatus,
    pub message: Option<&'a str>,
    pub premium: bool,
    pub expires_at: Option<i64>,
    pub traffic_left: Option<i64>,
    pub unavailable_until: Option<i64>,
}

/// Stores the outcome of an account check; false if the login details changed meanwhile.
pub async fn set_state(
    db: &SqlitePool,
    id: &str,
    used: &Login,
    r: CheckResult<'_>,
) -> sqlx::Result<bool> {
    let res = sqlx::query(
        "UPDATE accounts SET status = ?, status_message = ?, premium = ?, expires_at = ?, traffic_left = ?,
            unavailable_until = ?, checked_at = ? WHERE id = ? AND login = ? AND secret_enc = ?",
    )
    .bind(r.status)
    .bind(r.message)
    .bind(r.premium)
    .bind(r.expires_at)
    .bind(r.traffic_left)
    .bind(r.unavailable_until)
    .bind(now())
    .bind(id)
    .bind(&used.login)
    .bind(&used.secret_enc)
    .execute(db)
    .await?;
    Ok(res.rows_affected() > 0)
}

/// The check itself failed (network trouble etc.): only notes that. The status stays what it is
/// now, which a download may have changed since the check started.
pub async fn set_check_failed(
    db: &SqlitePool,
    id: &str,
    used: &Login,
    message: &str,
) -> sqlx::Result<()> {
    sqlx::query(
        "UPDATE accounts SET status_message = ?, checked_at = ?
         WHERE id = ? AND login = ? AND secret_enc = ?",
    )
    .bind(message)
    .bind(now())
    .bind(id)
    .bind(&used.login)
    .bind(&used.secret_enc)
    .execute(db)
    .await?;
    Ok(())
}

/// Marks an account temporarily unusable, keeping its other details.
pub async fn set_unavailable(
    db: &SqlitePool,
    id: &str,
    used: &Login,
    until: i64,
    message: &str,
) -> sqlx::Result<()> {
    sqlx::query(
        "UPDATE accounts SET status = 'unavailable', unavailable_until = ?, status_message = ?
         WHERE id = ? AND login = ? AND secret_enc = ?",
    )
    .bind(until)
    .bind(message)
    .bind(id)
    .bind(&used.login)
    .bind(&used.secret_enc)
    .execute(db)
    .await?;
    Ok(())
}

pub async fn set_invalid(
    db: &SqlitePool,
    id: &str,
    used: &Login,
    message: &str,
) -> sqlx::Result<()> {
    sqlx::query(
        "UPDATE accounts SET status = 'invalid', status_message = ?
         WHERE id = ? AND login = ? AND secret_enc = ?",
    )
    .bind(message)
    .bind(id)
    .bind(&used.login)
    .bind(&used.secret_enc)
    .execute(db)
    .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn crud_and_usability() {
        let db = crate::db::connect_memory().await;
        let id = create(&db, "rapidgator", "me@x.y", b"enc", 0)
            .await
            .unwrap();
        let id = id.as_str();
        let a = get(&db, id).await.unwrap().unwrap();
        assert_eq!(a.status, AccountStatus::Unchecked);
        assert!(a.usable());
        let old = login(&db, id).await.unwrap().unwrap();

        set_unavailable(&db, id, &old, now() + 60, "quota")
            .await
            .unwrap();
        assert!(!get(&db, id).await.unwrap().unwrap().usable());
        set_unavailable(&db, id, &old, now() - 1, "quota")
            .await
            .unwrap();
        assert!(get(&db, id).await.unwrap().unwrap().usable());

        set_plugin_state(&db, id, &old, Some(b"token"))
            .await
            .unwrap();
        assert_eq!(plugin_state(&db, id).await.unwrap().unwrap(), b"token");
        set_invalid(&db, id, &old, "wrong password").await.unwrap();
        assert!(!get(&db, id).await.unwrap().unwrap().usable());
        // New credentials reset the status.
        update(
            &db,
            id,
            AccountUpdate {
                login: None,
                secret_enc: Some(b"new"),
                enabled: None,
                priority: Some(5),
            },
        )
        .await
        .unwrap();
        let a = get(&db, id).await.unwrap().unwrap();
        assert_eq!((a.status, a.priority), (AccountStatus::Unchecked, 5));
        let new = login(&db, id).await.unwrap().unwrap();
        assert_eq!(new.secret_enc, b"new");
        // A login that was still running with the old ones says nothing about the new ones.
        set_invalid(&db, id, &old, "wrong password").await.unwrap();
        assert!(get(&db, id).await.unwrap().unwrap().usable());
        // ...and drop what the plugin saved for the old ones.
        assert_eq!(plugin_state(&db, id).await.unwrap(), None);
        assert!(delete(&db, id).await.unwrap());
    }
}
