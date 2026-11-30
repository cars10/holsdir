//! Runtime settings, one row per top-level field: new fields get their defaults, and a stored
//! value that no longer fits its field falls back to the default alone, never the whole set.

use crate::Settings;
use serde_json::Value;
use sqlx::SqlitePool;

pub async fn load(db: &SqlitePool) -> sqlx::Result<Settings> {
    let rows: Vec<(String, String)> = sqlx::query_as("SELECT key, value_json FROM settings")
        .fetch_all(db)
        .await?;
    let mut settings = Settings::default();
    let Ok(Value::Object(mut merged)) = serde_json::to_value(&settings) else {
        return Ok(settings);
    };
    for (key, json) in rows {
        let Some(default) = merged.get(&key).cloned() else {
            tracing::warn!(key, "ignoring unknown stored setting");
            continue;
        };
        // Each value is decoded with all accepted ones so far, so a value of the wrong type
        // costs only its own field.
        let decoded = serde_json::from_str(&json).ok().and_then(|v| {
            merged.insert(key.clone(), v);
            serde_json::from_value::<Settings>(Value::Object(merged.clone())).ok()
        });
        match decoded {
            Some(s) => settings = s,
            None => {
                tracing::warn!(
                    key,
                    value = json,
                    "stored setting does not fit, using the default"
                );
                merged.insert(key, default);
            }
        }
    }
    Ok(settings)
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
        let db = crate::db::connect_memory().await;
        assert_eq!(load(&db).await.unwrap(), Settings::default());
        let s = Settings {
            max_parallel_downloads: 7,
            speed_limit_kib: 512,
            ..Settings::default()
        };
        save(&db, &s).await.unwrap();
        assert_eq!(load(&db).await.unwrap(), s);
    }

    #[tokio::test]
    async fn bad_value_resets_only_its_field() {
        let db = crate::db::connect_memory().await;
        let s = Settings {
            max_parallel_downloads: 7,
            movies_dir: Some("/media".into()),
            ..Settings::default()
        };
        save(&db, &s).await.unwrap();
        for (key, value) in [
            ("extract_cleanup", r#""shred""#),
            ("max_retries", r#""many""#),
            ("gone", "1"),
            ("hooks", "{"),
        ] {
            sqlx::query("INSERT OR REPLACE INTO settings (key, value_json) VALUES (?, ?)")
                .bind(key)
                .bind(value)
                .execute(&db)
                .await
                .unwrap();
        }
        let loaded = load(&db).await.unwrap();
        assert_eq!(loaded.max_parallel_downloads, 7);
        assert_eq!(loaded.movies_dir.as_deref(), Some("/media"));
        assert_eq!(loaded.extract_cleanup, Settings::default().extract_cleanup);
        assert_eq!(loaded.max_retries, Settings::default().max_retries);
        assert_eq!(loaded.hooks, Settings::default().hooks);
    }
}
