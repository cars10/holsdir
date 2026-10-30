//! The download engine: a single scheduler task decides what runs, per-file tasks move bytes.
//!
//! Every state change is written to SQLite first and then announced on the event bus.

mod bucket;
mod error;
pub mod http;
mod scheduler;
mod transfer;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, RwLock};

use holsdir_core::Settings;
use holsdir_core::events::{Bus, Event};
use holsdir_core::model::{FileStatus, PackageView};
use holsdir_db::packages as db;
use sqlx::SqlitePool;
use tokio::sync::{mpsc, oneshot};

pub use bucket::Bucket;
pub use error::DlError;

#[derive(Debug, thiserror::Error)]
pub enum EngineError {
    #[error("{0}")]
    Invalid(String),
    #[error("not found")]
    NotFound,
    #[error(transparent)]
    Db(#[from] sqlx::Error),
    #[error("engine stopped")]
    Stopped,
}

pub struct NewPackage {
    pub name: Option<String>,
    pub urls: Vec<String>,
    pub password: Option<String>,
}

enum Cmd {
    Wake,
    SettingsChanged,
    Pause(i64, oneshot::Sender<()>),
    Remove {
        id: i64,
        delete_files: bool,
        reply: oneshot::Sender<bool>,
    },
    Shutdown(oneshot::Sender<()>),
}

struct Inner {
    db: SqlitePool,
    bus: Bus,
    client: reqwest::Client,
    download_dir: PathBuf,
    settings: RwLock<Settings>,
    cmd: mpsc::UnboundedSender<Cmd>,
    global_bucket: Arc<Bucket>,
    hoster_buckets: Mutex<HashMap<String, Arc<Bucket>>>,
}

impl Inner {
    fn incomplete_dir(&self) -> PathBuf {
        self.download_dir.join(".incomplete")
    }

    fn settings(&self) -> Settings {
        self.settings.read().unwrap().clone()
    }

    fn hoster_bucket(&self, hoster: &str) -> Arc<Bucket> {
        let rate = self.settings().hoster(hoster).speed_limit_kib.unwrap_or(0) * 1024;
        self.hoster_buckets
            .lock()
            .unwrap()
            .entry(hoster.to_string())
            .or_insert_with(|| Arc::new(Bucket::new(rate)))
            .clone()
    }

    fn apply_rates(&self) {
        let s = self.settings();
        self.global_bucket.set_rate(s.speed_limit_kib * 1024);
        for (hoster, bucket) in self.hoster_buckets.lock().unwrap().iter() {
            bucket.set_rate(s.hoster(hoster).speed_limit_kib.unwrap_or(0) * 1024);
        }
    }

    async fn emit_file(&self, id: i64) {
        if let Ok(Some(file)) = db::get_file(&self.db, id).await {
            self.bus.send(Event::File { file });
        }
    }

    async fn emit_package(&self, id: i64) {
        if let Ok(Some(package)) = db::get_package(&self.db, id).await {
            self.bus.send(Event::Package { package });
        }
    }
}

#[derive(Clone)]
pub struct Engine {
    inner: Arc<Inner>,
}

impl Engine {
    /// Recovers state from the database and starts the scheduler.
    pub async fn start(
        db: SqlitePool,
        bus: Bus,
        download_dir: PathBuf,
    ) -> Result<Self, EngineError> {
        db::reset_running(&db).await?;
        let settings = holsdir_db::settings::load(&db).await?;
        tokio::fs::create_dir_all(download_dir.join(".incomplete"))
            .await
            .map_err(|e| {
                EngineError::Invalid(format!("download dir {}: {e}", download_dir.display()))
            })?;
        let (tx, rx) = mpsc::unbounded_channel();
        let inner = Arc::new(Inner {
            db,
            bus,
            client: http::client(),
            download_dir,
            global_bucket: Arc::new(Bucket::new(settings.speed_limit_kib * 1024)),
            settings: RwLock::new(settings),
            cmd: tx,
            hoster_buckets: Mutex::default(),
        });
        tokio::spawn(scheduler::Scheduler::new(inner.clone()).run(rx));
        let engine = Self { inner };
        engine.wake();
        Ok(engine)
    }

    pub fn bus(&self) -> &Bus {
        &self.inner.bus
    }

    fn wake(&self) {
        let _ = self.inner.cmd.send(Cmd::Wake);
    }

    pub fn settings(&self) -> Settings {
        self.inner.settings()
    }

    pub async fn update_settings(&self, settings: Settings) -> Result<Settings, EngineError> {
        settings.validate().map_err(EngineError::Invalid)?;
        holsdir_db::settings::save(&self.inner.db, &settings).await?;
        *self.inner.settings.write().unwrap() = settings.clone();
        self.inner
            .cmd
            .send(Cmd::SettingsChanged)
            .map_err(|_| EngineError::Stopped)?;
        Ok(settings)
    }

    pub async fn packages(&self) -> Result<Vec<PackageView>, EngineError> {
        Ok(db::list_packages(&self.inner.db).await?)
    }

    pub async fn package(&self, id: i64) -> Result<PackageView, EngineError> {
        db::get_package(&self.inner.db, id)
            .await?
            .ok_or(EngineError::NotFound)
    }

    pub async fn snapshot(&self) -> Result<Event, EngineError> {
        Ok(Event::Snapshot {
            packages: self.packages().await?,
            paused: self.settings().paused,
        })
    }

    /// Queues a package of direct links. Hoster resolution and the staging step come later.
    pub async fn add_package(&self, new: NewPackage) -> Result<PackageView, EngineError> {
        let urls: Vec<String> = new
            .urls
            .iter()
            .map(|u| u.trim().to_string())
            .filter(|u| !u.is_empty())
            .collect();
        if urls.is_empty() {
            return Err(EngineError::Invalid("no links given".into()));
        }
        for u in &urls {
            match url::Url::parse(u) {
                Ok(p) if matches!(p.scheme(), "http" | "https") => {}
                _ => return Err(EngineError::Invalid(format!("not an http(s) link: {u}"))),
            }
        }
        let files: Vec<db::NewFile> = urls
            .iter()
            .enumerate()
            .map(|(i, u)| db::NewFile {
                url: u.clone(),
                hoster: http::host_of(u),
                name: http::sanitize(
                    &http::url_filename(u).unwrap_or_else(|| format!("file-{}", i + 1)),
                ),
            })
            .collect();
        let name = match new.name.as_deref().map(str::trim) {
            Some(n) if !n.is_empty() => n.to_string(),
            _ => package_name_from(&files[0].name),
        };
        let dir_name = self.unique_dir_name(&http::sanitize(&name)).await?;
        let id = db::create_package(
            &self.inner.db,
            &name,
            &dir_name,
            new.password.as_deref(),
            &files,
        )
        .await?;
        let package = self.package(id).await?;
        self.inner.bus.send(Event::Package {
            package: package.clone(),
        });
        self.wake();
        Ok(package)
    }

    async fn unique_dir_name(&self, base: &str) -> Result<String, EngineError> {
        for i in 1.. {
            let candidate = if i == 1 {
                base.to_string()
            } else {
                format!("{base} ({i})")
            };
            if !db::dir_name_taken(&self.inner.db, &candidate).await?
                && !exists(&self.inner.download_dir.join(&candidate)).await
                && !exists(&self.inner.incomplete_dir().join(&candidate)).await
            {
                return Ok(candidate);
            }
        }
        unreachable!()
    }

    /// Stops the package's downloads; they keep their progress.
    pub async fn pause_package(&self, id: i64) -> Result<(), EngineError> {
        self.package(id).await?;
        let (tx, rx) = oneshot::channel();
        self.inner
            .cmd
            .send(Cmd::Pause(id, tx))
            .map_err(|_| EngineError::Stopped)?;
        rx.await.map_err(|_| EngineError::Stopped)
    }

    /// Queues paused and failed files again (failed ones start with a fresh retry budget).
    pub async fn resume_package(&self, id: i64) -> Result<(), EngineError> {
        self.package(id).await?;
        let from = [FileStatus::Paused, FileStatus::Failed];
        for file in
            db::transition_package_files(&self.inner.db, id, &from, FileStatus::Queued).await?
        {
            self.inner.emit_file(file).await;
        }
        self.wake();
        Ok(())
    }

    pub async fn set_priority(&self, id: i64, priority: i64) -> Result<(), EngineError> {
        if !db::set_package_priority(&self.inner.db, id, priority).await? {
            return Err(EngineError::NotFound);
        }
        self.inner.emit_package(id).await;
        self.wake();
        Ok(())
    }

    /// Removes the package; with `delete_files` also its directory on disk.
    pub async fn remove_package(&self, id: i64, delete_files: bool) -> Result<(), EngineError> {
        let (tx, rx) = oneshot::channel();
        self.inner
            .cmd
            .send(Cmd::Remove {
                id,
                delete_files,
                reply: tx,
            })
            .map_err(|_| EngineError::Stopped)?;
        match rx.await.map_err(|_| EngineError::Stopped)? {
            true => Ok(()),
            false => Err(EngineError::NotFound),
        }
    }

    /// Stops all transfers, saving their progress, and ends the scheduler.
    pub async fn shutdown(&self) {
        let (tx, rx) = oneshot::channel();
        if self.inner.cmd.send(Cmd::Shutdown(tx)).is_ok() {
            let _ = rx.await;
        }
    }
}

async fn exists(p: &Path) -> bool {
    tokio::fs::try_exists(p).await.unwrap_or(false)
}

/// "Show.S01.part1.rar" -> "Show.S01", "backup.7z.001" -> "backup".
fn package_name_from(file: &str) -> String {
    let mut name = file;
    if let Some((stem, ext)) = name.rsplit_once('.')
        && !stem.is_empty()
        && ext.len() <= 4
    {
        name = stem;
    }
    loop {
        let lower = name.to_ascii_lowercase();
        let stripped = lower
            .rsplit_once('.')
            .filter(|(stem, ext)| {
                !stem.is_empty()
                    && (["7z", "rar", "zip", "tar"].contains(ext)
                        || ext.strip_prefix("part").is_some_and(|n| {
                            !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit())
                        }))
            })
            .map(|(stem, _)| stem.len());
        match stripped {
            Some(len) => name = &name[..len],
            None => break,
        }
    }
    name.to_string()
}

#[cfg(test)]
mod tests {
    use super::package_name_from;

    #[test]
    fn package_names() {
        assert_eq!(package_name_from("Show.S01.part1.rar"), "Show.S01");
        assert_eq!(package_name_from("backup.7z.001"), "backup");
        assert_eq!(package_name_from("movie.mkv"), "movie");
        assert_eq!(package_name_from("noext"), "noext");
        assert_eq!(package_name_from("Linux-ISO-2026.7z.002"), "Linux-ISO-2026");
    }
}
