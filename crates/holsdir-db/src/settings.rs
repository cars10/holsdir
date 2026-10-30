//! Runtime settings, one row per top-level field so new fields get their defaults.

use holsdir_core::Settings;
use serde_json::{Map, Value};
use sqlx::SqlitePool;

pub async fn load(db: &SqlitePool) -> sqlx::Result<Settings> {
    let rows: Vec<(String, String)> = sqlx::query_as("SELECT key, value_json FROM settings")
        .fetch_all(db)
        .await?;
    let mut merged = match serde_json::to_value(Settings::default()) {
        Ok(Value::Object(m)) => m,
        _ => Map::new(),
    };
    for (key, json) in rows {
        // Unknown keys and unparsable values are skipped: the default stays.
        if merged.contains_key(&key)
            && let Ok(v) = serde_json::from_str(&json)
        {
            merged.insert(key, v);
        }
    }
    Ok(serde_json::from_value(Value::Object(merged)).unwrap_or_default())
}

pub async fn save(db: &SqlitePool, settings: &Settings) -> sqlx::Result<()> {
    let Ok(Value::Object(map)) = serde_json::to_value(settings) else {
        return Ok(());
    };
    let mut tx = db.begin().await?;
    for (key, value) in map {
        sqlx::query(
            "INSERT INTO settings (key, value_json) VALUES (?, ?)
             ON CONFLICT (key) DO UPDATE SET value_json = excluded.value_json",
        )
        .bind(key)
        .bind(value.to_string())
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn defaults_then_roundtrip() {
        let db = crate::connect_memory().await;
        assert_eq!(load(&db).await.unwrap(), Settings::default());
        let s = Settings {
            max_parallel_downloads: 7,
            speed_limit_kib: 512,
            ..Settings::default()
        };
        save(&db, &s).await.unwrap();
        assert_eq!(load(&db).await.unwrap(), s);
    }
}
